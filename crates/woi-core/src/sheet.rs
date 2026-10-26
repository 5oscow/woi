//! Spreadsheets: XLSX/XLS/ODS read with calamine, CSV/TSV parsed here;
//! written as CSV/TSV (one file per sheet), a minimal XLSX workbook, or
//! HTML tables (PDF typesets that HTML like any other document).

use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;

use calamine::{Data, Reader};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::backend::{Backend, Control, Error};
use crate::format::Format;

pub(crate) struct SheetBackend;

impl Backend for SheetBackend {
    fn name(&self) -> &'static str {
        "sheet"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        use Format::*;
        from != to
            && matches!(from, Xlsx | Xls | Ods | Csv | Tsv)
            && (matches!(to, Csv | Tsv | Xlsx | Html)
                || (to == Pdf && Path::new("/usr/bin/textutil").is_file()))
    }

    fn convert(
        &self,
        input: &Path,
        from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        let sheets = match from {
            Format::Csv | Format::Tsv => vec![Sheet {
                name: "Sheet1".into(),
                rows: parse_delimited(&read_text(input)?, delimiter(from)),
            }],
            _ => read_workbook(input, from)?,
        };
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        ctl.report(0.5);
        match to {
            Format::Xlsx => write_xlsx(&sheets, output),
            Format::Html => std::fs::write(output, sheets_html(&sheets)?).map_err(Error::Io),
            Format::Pdf => {
                let html = output.with_extension("html");
                let rtf = output.with_extension("rtf");
                let result = std::fs::write(&html, sheets_html(&sheets)?)
                    .map_err(Error::Io)
                    .and_then(|()| crate::document::run_textutil(&html, Format::Rtf, &rtf, ctl))
                    .and_then(|()| {
                        ctl.report(0.7);
                        crate::typeset::typeset(&rtf, output, ctl)
                    });
                std::fs::remove_file(&html).ok();
                std::fs::remove_file(&rtf).ok();
                result
            }
            _ => {
                let sheets: Vec<&Sheet> = sheets.iter().filter(|s| !s.rows.is_empty()).collect();
                match sheets.as_slice() {
                    [] => Err(Error::Decode("the workbook has no data".into())),
                    [sheet] => write_delimited(sheet, delimiter(to), output),
                    // one file per sheet; the engine names the folder
                    many => {
                        std::fs::create_dir(output).map_err(Error::Io)?;
                        let mut used = Vec::new();
                        for sheet in many {
                            let name = unique(file_safe(&sheet.name), &mut used);
                            let path = output.join(format!("{name}.{}", to.extension()));
                            write_delimited(sheet, delimiter(to), &path)?;
                        }
                        Ok(())
                    }
                }
            }
        }
    }
}

/// Every non-empty sheet as an HTML table, titled when there are several.
fn sheets_html(sheets: &[Sheet]) -> Result<String, Error> {
    let sheets: Vec<&Sheet> = sheets.iter().filter(|s| !s.rows.is_empty()).collect();
    if sheets.is_empty() {
        return Err(Error::Decode("the workbook has no data".into()));
    }
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut html = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><style>\
         body{font:10pt Helvetica,Arial,sans-serif}\
         table{border-collapse:collapse;width:100%}\
         td{border:1px solid #c8c8c8;padding:2px 5px;vertical-align:top}\
         td.n{text-align:right}</style></head><body>\n",
    );
    for (index, sheet) in sheets.iter().enumerate() {
        if index > 0 {
            html.push_str("<div style=\"page-break-before:always\"></div>\n");
        }
        if sheets.len() > 1 {
            let _ = writeln!(html, "<h3>{}</h3>", escape(&sheet.name));
        }
        let width = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
        html.push_str("<table>\n");
        for row in &sheet.rows {
            html.push_str("<tr>");
            for column in 0..width {
                match row.get(column).unwrap_or(&Cell::Empty) {
                    Cell::Empty => html.push_str("<td></td>"),
                    Cell::Text(text) => {
                        let _ = write!(html, "<td>{}</td>", escape(text));
                    }
                    Cell::Number(value) => {
                        let _ = write!(html, "<td class=\"n\">{}</td>", number_text(*value));
                    }
                    Cell::Bool(value) => {
                        let _ = write!(html, "<td>{}</td>", if *value { "TRUE" } else { "FALSE" });
                    }
                }
            }
            html.push_str("</tr>\n");
        }
        html.push_str("</table>\n");
    }
    html.push_str("</body></html>\n");
    Ok(html)
}

#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Empty,
    Text(String),
    Number(f64),
    Bool(bool),
}

struct Sheet {
    name: String,
    rows: Vec<Vec<Cell>>,
}

fn delimiter(format: Format) -> char {
    if format == Format::Tsv { '\t' } else { ',' }
}

/// UTF-8 (BOM stripped), falling back to Windows-1252 for legacy exports.
fn read_text(input: &Path) -> Result<String, Error> {
    let bytes = std::fs::read(input).map_err(Error::Io)?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    Ok(match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    })
}

fn read_workbook(input: &Path, from: Format) -> Result<Vec<Sheet>, Error> {
    use calamine::{Sheets, open_workbook};
    fn decode(error: impl std::fmt::Display) -> Error {
        Error::Decode(error.to_string())
    }
    // by detected format: calamine's own extension sniffing is case-sensitive
    let mut workbook = match from {
        Format::Xls => Sheets::Xls(open_workbook(input).map_err(decode)?),
        Format::Ods => Sheets::Ods(open_workbook(input).map_err(decode)?),
        _ => Sheets::Xlsx(open_workbook(input).map_err(decode)?),
    };
    let mut sheets = Vec::new();
    for name in workbook.sheet_names() {
        let range = workbook
            .worksheet_range(&name)
            .map_err(|e| Error::Decode(e.to_string()))?;
        // keep the sheet's offset from A1 so columns don't shift
        let (top, left) = range.start().unwrap_or((0, 0));
        let mut rows: Vec<Vec<Cell>> = (0..top).map(|_| Vec::new()).collect();
        for row in range.rows() {
            let mut cells = vec![Cell::Empty; left as usize];
            cells.extend(row.iter().map(cell));
            while cells.last() == Some(&Cell::Empty) {
                cells.pop();
            }
            rows.push(cells);
        }
        while rows.last().is_some_and(Vec::is_empty) {
            rows.pop();
        }
        sheets.push(Sheet { name, rows });
    }
    Ok(sheets)
}

fn cell(data: &Data) -> Cell {
    match data {
        Data::Empty => Cell::Empty,
        Data::Int(value) => Cell::Number(*value as f64),
        Data::Float(value) => Cell::Number(*value),
        Data::Bool(value) => Cell::Bool(*value),
        Data::String(text) | Data::DateTimeIso(text) | Data::DurationIso(text) => {
            Cell::Text(text.clone())
        }
        Data::DateTime(datetime) if datetime.is_datetime() => {
            let (y, mo, d, h, mi, s, _) = datetime.to_ymd_hms_milli();
            Cell::Text(if datetime.as_f64().fract() == 0.0 {
                format!("{y:04}-{mo:02}-{d:02}")
            } else if datetime.as_f64() < 1.0 {
                format!("{h:02}:{mi:02}:{s:02}")
            } else {
                format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
            })
        }
        Data::DateTime(duration) => Cell::Number(duration.as_f64()),
        Data::Error(error) => Cell::Text(format!("#{error:?}")),
    }
}

/// RFC 4180: quoted fields may contain delimiters, `""` and line breaks.
/// Unquoted fields that look like plain decimal numbers become numbers;
/// anything with leading zeros or other formatting stays text.
fn parse_delimited(text: &str, delimiter: char) -> Vec<Vec<Cell>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    let mut chars = text.chars().peekable();
    let finish = |field: &mut String, was_quoted: &mut bool, row: &mut Vec<Cell>| {
        let value = std::mem::take(field);
        row.push(if *was_quoted {
            Cell::Text(value)
        } else {
            typed(value)
        });
        *was_quoted = false;
    };
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
            was_quoted = true;
        } else if c == delimiter {
            finish(&mut field, &mut was_quoted, &mut row);
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            finish(&mut field, &mut was_quoted, &mut row);
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(c);
        }
    }
    if !field.is_empty() || was_quoted || !row.is_empty() {
        finish(&mut field, &mut was_quoted, &mut row);
        rows.push(row);
    }
    for row in &mut rows {
        while row.last() == Some(&Cell::Empty) {
            row.pop();
        }
    }
    rows
}

fn typed(value: String) -> Cell {
    let digits = value.strip_prefix('-').unwrap_or(&value);
    let plain_number = !digits.is_empty()
        && digits.len() <= 15
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && digits.bytes().filter(|&b| b == b'.').count() <= 1
        && !digits.starts_with('.')
        && !digits.ends_with('.')
        && !(digits.len() > 1 && digits.starts_with('0') && !digits.starts_with("0."));
    match value.parse::<f64>() {
        Ok(number) if plain_number => Cell::Number(number),
        _ if value.is_empty() => Cell::Empty,
        _ => Cell::Text(value),
    }
}

fn number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn write_delimited(sheet: &Sheet, delimiter: char, output: &Path) -> Result<(), Error> {
    let mut text = String::new();
    for row in &sheet.rows {
        for (index, cell) in row.iter().enumerate() {
            if index > 0 {
                text.push(delimiter);
            }
            let value = match cell {
                Cell::Empty => String::new(),
                Cell::Text(text) => text.clone(),
                Cell::Number(number) => number_text(*number),
                Cell::Bool(true) => "TRUE".into(),
                Cell::Bool(false) => "FALSE".into(),
            };
            if value.contains([delimiter, '"', '\n', '\r']) {
                text.push('"');
                text.push_str(&value.replace('"', "\"\""));
                text.push('"');
            } else {
                text.push_str(&value);
            }
        }
        text.push_str("\r\n");
    }
    // Excel only reads non-ASCII CSV correctly with a BOM
    let bom = if text.is_ascii() { "" } else { "\u{feff}" };
    std::fs::write(output, format!("{bom}{text}")).map_err(Error::Io)
}

fn file_safe(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | ':' | '\0') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.');
    if trimmed.is_empty() {
        "Sheet".into()
    } else {
        trimmed.into()
    }
}

fn unique(name: String, used: &mut Vec<String>) -> String {
    let mut candidate = name.clone();
    let mut index = 2;
    while used.iter().any(|u| u.eq_ignore_ascii_case(&candidate)) {
        candidate = format!("{name} {index}");
        index += 1;
    }
    used.push(candidate.clone());
    candidate
}

/// Excel sheet names: at most 31 chars, none of `[]:*?/\`, unique.
fn sheet_name(name: &str, used: &mut Vec<String>) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if "[]:*?/\\".contains(c) { '_' } else { c })
        .take(28)
        .collect();
    let cleaned = cleaned.trim_matches('\'').trim();
    unique(
        if cleaned.is_empty() {
            "Sheet".into()
        } else {
            cleaned.into()
        },
        used,
    )
}

fn xml_escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML 1.0 forbids most control characters
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
}

fn column_name(mut index: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.push(b'A' + (index % 26) as u8);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    name.reverse();
    String::from_utf8(name).unwrap_or_default()
}

fn worksheet_xml(sheet: &Sheet) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for (r, row) in sheet.rows.iter().enumerate() {
        if row.is_empty() {
            continue;
        }
        let _ = write!(xml, r#"<row r="{}">"#, r + 1);
        for (c, cell) in row.iter().enumerate() {
            let at = format!("{}{}", column_name(c), r + 1);
            match cell {
                Cell::Empty => {}
                Cell::Number(number) if number.is_finite() => {
                    let _ = write!(xml, r#"<c r="{at}"><v>{number}</v></c>"#);
                }
                Cell::Bool(value) => {
                    let _ = write!(xml, r#"<c r="{at}" t="b"><v>{}</v></c>"#, *value as u8);
                }
                Cell::Text(_) | Cell::Number(_) => {
                    let text = match cell {
                        Cell::Text(text) => text.clone(),
                        Cell::Number(number) => number.to_string(),
                        _ => unreachable!(),
                    };
                    let _ = write!(
                        xml,
                        r#"<c r="{at}" t="inlineStr"><is><t xml:space="preserve">"#
                    );
                    xml_escape(&text, &mut xml);
                    xml.push_str("</t></is></c>");
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

fn write_xlsx(sheets: &[Sheet], output: &Path) -> Result<(), Error> {
    let file = std::fs::File::create(output).map_err(Error::Io)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut put = |name: &str, body: &str| -> Result<(), Error> {
        zip.start_file(name, options)
            .map_err(|e| Error::Encode(e.to_string()))?;
        zip.write_all(body.as_bytes()).map_err(Error::Io)
    };
    let mut overrides = String::new();
    let mut workbook_sheets = String::new();
    let mut relationships = String::new();
    let mut used = Vec::new();
    for (index, sheet) in sheets.iter().enumerate() {
        let n = index + 1;
        let _ = write!(
            overrides,
            r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        );
        let mut name = String::new();
        xml_escape(&sheet_name(&sheet.name, &mut used), &mut name);
        let _ = write!(
            workbook_sheets,
            r#"<sheet name="{name}" sheetId="{n}" r:id="rId{n}"/>"#
        );
        let _ = write!(
            relationships,
            r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        );
        put(
            &format!("xl/worksheets/sheet{n}.xml"),
            &worksheet_xml(sheet),
        )?;
    }
    let styles_id = sheets.len() + 1;
    put(
        "[Content_Types].xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>{overrides}</Types>"#
        ),
    )?;
    put(
        "_rels/.rels",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
    )?;
    put(
        "xl/workbook.xml",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{workbook_sheets}</sheets></workbook>"#
        ),
    )?;
    put(
        "xl/_rels/workbook.xml.rels",
        &format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relationships}<Relationship Id="rId{styles_id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#
        ),
    )?;
    put(
        "xl/styles.xml",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"#,
    )?;
    zip.finish().map_err(|e| Error::Encode(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctl() -> Control {
        let (tx, _rx) = async_channel::unbounded();
        Control::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tx,
        )
    }

    #[test]
    fn csv_parsing_and_typing() {
        let rows = parse_delimited("a,\"b,\"\"c\"\"\",3\r\n007,1.5,\"multi\nline\"\n-2,,x", ',');
        assert_eq!(
            rows,
            vec![
                vec![
                    Cell::Text("a".into()),
                    Cell::Text("b,\"c\"".into()),
                    Cell::Number(3.0)
                ],
                vec![
                    Cell::Text("007".into()),
                    Cell::Number(1.5),
                    Cell::Text("multi\nline".into())
                ],
                vec![Cell::Number(-2.0), Cell::Empty, Cell::Text("x".into())],
            ]
        );
        assert_eq!(column_name(0), "A");
        assert_eq!(column_name(25), "Z");
        assert_eq!(column_name(26), "AA");
        assert_eq!(column_name(702), "AAA");
    }

    #[test]
    fn csv_to_html_and_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("t.csv");
        std::fs::write(&csv, "item,price\nTea <green>,4.5\nCake,12\n").unwrap();
        let html = dir.path().join("t.html");
        SheetBackend
            .convert(&csv, Format::Csv, Format::Html, &html, &ctl())
            .unwrap();
        let text = std::fs::read_to_string(&html).unwrap();
        assert!(text.contains("<td>Tea &lt;green&gt;</td><td class=\"n\">4.5</td>"));
        let pdf = dir.path().join("u.pdf");
        SheetBackend
            .convert(&csv, Format::Csv, Format::Pdf, &pdf, &ctl())
            .unwrap();
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
        // temp HTML/RTF cleaned up
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn csv_to_xlsx_to_csv_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("in.csv");
        std::fs::write(&csv, "name,qty,note\nApple,3,\"crisp, red\"\nCafé,10,007\n").unwrap();
        let xlsx = dir.path().join("out.xlsx");
        SheetBackend
            .convert(&csv, Format::Csv, Format::Xlsx, &xlsx, &ctl())
            .unwrap();
        let back = dir.path().join("back.tsv");
        SheetBackend
            .convert(&xlsx, Format::Xlsx, Format::Tsv, &back, &ctl())
            .unwrap();
        let text = std::fs::read_to_string(&back).unwrap();
        assert_eq!(
            text.trim_start_matches('\u{feff}'),
            "name\tqty\tnote\r\nApple\t3\tcrisp, red\r\nCafé\t10\t007\r\n"
        );
    }
}
