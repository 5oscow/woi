//! EPUB input: unpack the book, join its chapters in reading (spine) order
//! into one HTML file beside them (so relative image and style references
//! still resolve), then hand that to the textutil / typeset document paths.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::archive::ensure_safe;
use crate::backend::{Backend, Control, Error};
use crate::document::run_textutil;
use crate::format::Format;

pub(crate) struct EpubBackend {
    textutil: bool,
}

impl EpubBackend {
    pub(crate) fn new() -> Self {
        EpubBackend {
            textutil: Path::new("/usr/bin/textutil").is_file(),
        }
    }
}

impl Backend for EpubBackend {
    fn name(&self) -> &'static str {
        "epub"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        self.textutil
            && from == Format::Epub
            && matches!(to, Format::Pdf | Format::Docx | Format::Txt | Format::Rtf)
    }

    fn convert(
        &self,
        input: &Path,
        _from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        let scratch = Scratch::new()?;
        let html = unpack(input, &scratch.0, ctl)?;
        ctl.report(0.4);
        if to == Format::Pdf {
            // same route as HTML -> PDF: textutil's RTF, then TextKit pages
            let rtf = scratch.0.join("book.rtf");
            run_textutil(&html, Format::Rtf, &rtf, ctl)?;
            ctl.report(0.7);
            crate::typeset::typeset(&rtf, output, ctl)
        } else {
            run_textutil(&html, to, output, ctl)
        }
    }
}

/// Private temp directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, Error> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "woi-epub-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).map_err(Error::Io)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// Extract `input` into `dir` and write the joined book; returns its path.
fn unpack(input: &Path, dir: &Path, ctl: &Control) -> Result<PathBuf, Error> {
    let file = std::fs::File::open(input).map_err(Error::Io)?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|_| Error::Decode("not a readable EPUB".into()))?;
    for index in 0..archive.len() {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let mut entry = archive
            .by_index(index)
            .map_err(|error| Error::Decode(error.to_string()))?;
        let name = entry
            .name()
            .map_err(|error| Error::Decode(error.to_string()))?
            .into_owned();
        let name = ensure_safe(Path::new(&name))?;
        let target = dir.join(&name);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(Error::Io)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(Error::Io)?;
        }
        let mut out = std::fs::File::create(&target).map_err(Error::Io)?;
        std::io::copy(&mut entry, &mut out).map_err(Error::Io)?;
    }
    let container = read_text(&dir.join("META-INF/container.xml"))?;
    let opf_path = tags(&container, "rootfile")
        .find_map(|tag| attribute(tag, "full-path"))
        .ok_or_else(|| Error::Decode("EPUB has no package file".into()))?;
    let opf_path = dir.join(ensure_safe(Path::new(&percent_decode(&opf_path)))?);
    let opf = read_text(&opf_path)?;
    let base = opf_path.parent().unwrap_or(dir).to_path_buf();
    let manifest: Vec<(String, String, String)> = tags(&opf, "item")
        .filter_map(|tag| {
            Some((
                attribute(tag, "id")?,
                attribute(tag, "href")?,
                attribute(tag, "media-type").unwrap_or_default(),
            ))
        })
        .collect();
    let chapters: Vec<PathBuf> = tags(&opf, "itemref")
        .filter_map(|tag| attribute(tag, "idref"))
        .filter_map(|idref| manifest.iter().find(|(id, _, _)| *id == idref))
        .filter(|(_, _, media)| media.contains("html"))
        .filter_map(|(_, href, _)| {
            let href = percent_decode(href.split('#').next().unwrap_or(href));
            ensure_safe(Path::new(&href))
                .ok()
                .map(|safe| base.join(safe))
        })
        .filter(|path| path.starts_with(dir) && path.is_file())
        .collect();
    let first = chapters
        .first()
        .ok_or_else(|| Error::Decode("EPUB has no readable chapters".into()))?;
    // chapters usually share one folder; refs are relative to it
    let home = first.parent().unwrap_or(&base).to_path_buf();
    let mut book =
        String::from("<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body>\n");
    for (index, chapter) in chapters.iter().enumerate() {
        let text = read_text(chapter)?;
        if index > 0 {
            book.push_str("<div style=\"page-break-before: always\"></div>\n");
        }
        let body = body_of(&text);
        if chapter.parent() == Some(home.as_path()) {
            book.push_str(body);
        } else {
            // other folders: rebase relative src/href onto the chapter's folder
            let parent = chapter.parent().unwrap_or(dir);
            let prefix = match parent.strip_prefix(&home) {
                Ok(below) => format!("{}/", below.to_string_lossy()),
                Err(_) => {
                    let depth = home.strip_prefix(dir).map_or(0, |p| p.components().count());
                    let from_root = parent.strip_prefix(dir).unwrap_or(Path::new(""));
                    format!("{}{}/", "../".repeat(depth), from_root.to_string_lossy())
                }
            };
            book.push_str(&rebase(body, &prefix));
        }
        book.push('\n');
    }
    book.push_str("</body></html>\n");
    let joined = home.join(".woi-book.html");
    std::fs::write(&joined, book).map_err(Error::Io)?;
    Ok(joined)
}

fn read_text(path: &Path) -> Result<String, Error> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .map_err(|_| Error::Decode("EPUB is missing a file it lists".into()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Opening tags named `name` (`<name ...>`, any namespace prefix), as the
/// text between `<` and `>`.
fn tags<'a>(xml: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    xml.split('<').filter_map(move |chunk| {
        let tag = chunk.split('>').next()?;
        let element = tag.split_whitespace().next()?;
        let local = element.rsplit(':').next()?;
        (local == name).then_some(tag)
    })
}

/// Value of `name="..."` (or single-quoted) in a tag's text.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before_ok = at == 0
            || rest[..at]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        let after = rest[at + name.len()..].trim_start();
        if before_ok && let Some(value) = after.strip_prefix('=') {
            let value = value.trim_start();
            let quote = value.chars().next()?;
            if quote == '"' || quote == '\'' {
                let inner = &value[1..];
                return inner.find(quote).map(|end| inner[..end].to_string());
            }
        }
        rest = &rest[at + name.len()..];
    }
    None
}

/// Inner HTML of `<body>`, or the whole text when there is none.
fn body_of(html: &str) -> &str {
    let lower = html.to_ascii_lowercase();
    let start = lower
        .find("<body")
        .and_then(|at| lower[at..].find('>').map(|end| at + end + 1));
    let end = lower.rfind("</body>");
    match (start, end) {
        (Some(start), Some(end)) if start <= end => &html[start..end],
        _ => html,
    }
}

/// Prefix relative `src="…"` / `href="…"` values with `prefix`.
fn rebase(html: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = ["src=\"", "href=\""]
        .iter()
        .filter_map(|needle| rest.find(needle).map(|at| at + needle.len()))
        .min()
    {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let absolute = rest.starts_with('#')
            || rest.starts_with('/')
            || rest
                .split('"')
                .next()
                .is_some_and(|value| value.contains(':'));
        if !absolute {
            out.push_str(prefix);
        }
    }
    out.push_str(rest);
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = text.get(index + 1..index + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Minimal two-chapter EPUB; chapter 2 lives in a subfolder.
    pub(crate) fn make_epub(path: &Path) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/epub+zip").unwrap();
        let files = [
            (
                "META-INF/container.xml",
                r#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            ),
            (
                "OEBPS/content.opf",
                r#"<package><manifest>
                <item id="c2" href="more/two%20b.xhtml" media-type="application/xhtml+xml"/>
                <item id="c1" href='one.xhtml' media-type="application/xhtml+xml"/>
                <item id="css" href="style.css" media-type="text/css"/>
                </manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#,
            ),
            (
                "OEBPS/one.xhtml",
                "<html><head><title>x</title></head><body><h1>Chapter One</h1><p>First words.</p></body></html>",
            ),
            (
                "OEBPS/more/two b.xhtml",
                "<html><body><h1>Chapter Two</h1><p>Second words.</p><img src=\"pic.png\"/></body></html>",
            ),
            ("OEBPS/style.css", "p { color: red }"),
        ];
        for (name, text) in files {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn joins_chapters_in_spine_order() {
        let dir = tempfile::tempdir().unwrap();
        let epub = dir.path().join("book.epub");
        make_epub(&epub);
        let scratch = Scratch::new().unwrap();
        let html = unpack(&epub, &scratch.0, &crate::image::tests::ctl()).unwrap();
        let text = std::fs::read_to_string(&html).unwrap();
        let one = text.find("Chapter One").unwrap();
        let two = text.find("Chapter Two").unwrap();
        assert!(one < two);
        assert!(!text.contains("<title>"));
        assert!(text.contains("src=\"more/pic.png\""), "{text}");
    }

    #[test]
    fn epub_to_text_and_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let epub = dir.path().join("book.epub");
        make_epub(&epub);
        let backend = EpubBackend::new();
        let ctl = crate::image::tests::ctl();
        let txt = dir.path().join("book.txt");
        backend
            .convert(&epub, Format::Epub, Format::Txt, &txt, &ctl)
            .unwrap();
        let text = std::fs::read_to_string(&txt).unwrap();
        assert!(text.contains("First words.") && text.contains("Second words."));
        let pdf = dir.path().join("book.pdf");
        backend
            .convert(&epub, Format::Epub, Format::Pdf, &pdf, &ctl)
            .unwrap();
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
    }

    #[test]
    fn attribute_parsing() {
        assert_eq!(
            attribute(r#"item id="a" href='b c.xhtml'"#, "href").as_deref(),
            Some("b c.xhtml")
        );
        assert_eq!(attribute(r#"itemref idref="x""#, "id"), None);
        assert_eq!(percent_decode("two%20b.xhtml"), "two b.xhtml");
    }
}
