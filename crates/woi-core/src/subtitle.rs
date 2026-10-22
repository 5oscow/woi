use std::path::Path;

use crate::backend::{Backend, Control, Error};
use crate::format::Format;

pub(crate) struct SubtitleBackend;

impl Backend for SubtitleBackend {
    fn name(&self) -> &'static str {
        "subtitle"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        matches!(from, Format::Srt | Format::Vtt)
            && matches!(to, Format::Srt | Format::Vtt | Format::Txt)
    }

    fn convert(
        &self,
        input: &Path,
        from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        let bytes = std::fs::read(input).map_err(Error::Io)?;
        let text = decode_text(&bytes);
        ctl.report(0.4);
        let cues = match from {
            Format::Srt => parse_srt(&text),
            Format::Vtt => parse_vtt(&text),
            _ => return Err(Error::Unsupported),
        };
        ctl.report(0.7);
        let rendered = match to {
            Format::Srt => render_srt(&cues),
            Format::Vtt => render_vtt(&cues),
            Format::Txt => render_txt(&cues),
            _ => return Err(Error::Unsupported),
        };
        std::fs::write(output, rendered).map_err(Error::Io)
    }
}

struct Cue {
    start_ms: u64,
    end_ms: u64,
    text: Vec<String>,
}

fn decode_text(bytes: &[u8]) -> String {
    let body = if bytes.starts_with(&[0xFE, 0xFF]) {
        decode_utf16(&bytes[2..], u16::from_be_bytes)
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        decode_utf16(&bytes[2..], u16::from_le_bytes)
    } else {
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        String::from_utf8_lossy(bytes).into_owned()
    };
    body.replace("\r\n", "\n").replace('\r', "\n")
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| unit(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

fn blocks(text: &str) -> impl Iterator<Item = &str> {
    text.split("\n\n")
        .map(str::trim)
        .filter(|block| !block.is_empty())
}

/// Parse one timestamp: `HH:MM:SS,mmm`, `HH:MM:SS.mmm`, or VTT's `MM:SS.mmm`.
fn parse_time(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    let (hms, millis) = raw.split_once([',', '.'])?;
    let fields: Vec<u64> = hms
        .split(':')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let (hours, minutes, seconds) = match fields.as_slice() {
        [minutes, seconds] => (0, *minutes, *seconds),
        [hours, minutes, seconds] => (*hours, *minutes, *seconds),
        _ => return None,
    };
    let millis: u64 = millis.trim().parse().ok()?;
    Some(hours * 3_600_000 + minutes * 60_000 + seconds * 1_000 + millis)
}

fn parse_cue_line(line: &str) -> Option<(u64, u64)> {
    let (start, rest) = line.split_once("-->")?;
    let end = rest.split_whitespace().next()?;
    Some((parse_time(start)?, parse_time(end)?))
}

fn parse_srt(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    for block in blocks(text) {
        let mut lines = block.lines();
        let Some(times) = lines.find_map(parse_cue_line) else {
            continue;
        };
        let text: Vec<String> = lines.map(str::to_string).collect();
        cues.push(Cue {
            start_ms: times.0,
            end_ms: times.1,
            text,
        });
    }
    cues
}

fn parse_vtt(text: &str) -> Vec<Cue> {
    let text = text.strip_prefix("WEBVTT").unwrap_or(text);
    let mut cues = Vec::new();
    for block in blocks(text) {
        let mut lines = block.lines();
        let first = match lines.next() {
            Some(line) => line,
            None => continue,
        };
        // Drop header regions and cue identifiers before the timestamp line.
        if first.starts_with("NOTE") || first == "STYLE" || first == "REGION" {
            continue;
        }
        let times = parse_cue_line(first).or_else(|| lines.next().and_then(parse_cue_line));
        let Some(times) = times else { continue };
        cues.push(Cue {
            start_ms: times.0,
            end_ms: times.1,
            text: lines.map(str::to_string).collect(),
        });
    }
    cues
}

fn format_time(ms: u64, millis_sep: char) -> String {
    let millis = ms % 1000;
    let seconds = ms / 1000 % 60;
    let minutes = ms / 60_000 % 60;
    let hours = ms / 3_600_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}{millis_sep}{millis:03}")
}

/// Strip inline markup: `<i>`-style tags and `{...}` karaoke overrides.
fn strip_tags(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut depth_angle = 0u32;
    let mut depth_brace = 0u32;
    for ch in line.chars() {
        match ch {
            '<' => depth_angle += 1,
            '>' => depth_angle = depth_angle.saturating_sub(1),
            '{' => depth_brace += 1,
            '}' => depth_brace = depth_brace.saturating_sub(1),
            _ if depth_angle == 0 && depth_brace == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn render_srt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for (i, cue) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n",
            i + 1,
            format_time(cue.start_ms, ','),
            format_time(cue.end_ms, ',')
        ));
        for line in &cue.text {
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }
    out
}

fn render_vtt(cues: &[Cue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (i, cue) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n",
            i + 1,
            format_time(cue.start_ms, '.'),
            format_time(cue.end_ms, '.')
        ));
        for line in &cue.text {
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }
    out
}

fn render_txt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for cue in cues {
        for line in &cue.text {
            let line = strip_tags(line);
            let line = line.trim();
            if !line.is_empty() {
                out.push_str(line);
                out.push('\n');
            }
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_parsing() {
        assert_eq!(parse_time("01:02:03,500"), Some(3_723_500));
        assert_eq!(parse_time("01:02:03.500"), Some(3_723_500));
        assert_eq!(parse_time("01:02.500"), Some(62_500));
        assert_eq!(parse_time(" garbage "), None);
        assert_eq!(parse_time("99:59,999"), Some(5_999_999));
    }

    const SRT: &str = "1\n00:00:01,000 --> 00:00:02,500\n<i>Hello</i> world\nsecond line\n\n2\n00:00:03,000 --> 00:00:04,000\nBye\n";

    const VTT: &str = "WEBVTT - header\n\nNOTE comment block\nspans lines\n\nSTYLE\n::cue { color: red }\n\ncue-id-1\n00:01.500 --> 00:02.000 align:start position:10%\nHi <b>there</b>\n\n3\n00:00:03.000 --> 00:00:04.000\n{\\an8}Styled\n";

    #[test]
    fn srt_to_vtt() {
        let vtt = render_vtt(&parse_srt(SRT));
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.000 --> 00:00:02.500"));
        assert!(vtt.contains("<i>Hello</i> world"));
        assert!(vtt.contains("00:00:03.000 --> 00:00:04.000"));
    }

    #[test]
    fn vtt_to_srt_drops_vtt_extras() {
        let srt = render_srt(&parse_vtt(VTT));
        assert!(!srt.contains("NOTE"));
        assert!(!srt.contains("::cue"));
        assert!(!srt.contains("cue-id-1"));
        assert!(!srt.contains("align:start"));
        assert!(srt.contains("00:00:01,500 --> 00:00:02,000"));
        assert!(srt.contains("Hi <b>there</b>"));
        assert!(srt.starts_with('1'));
    }

    #[test]
    fn txt_strips_tags() {
        let txt = render_txt(&parse_srt(SRT));
        assert_eq!(txt, "Hello world\nsecond line\n\nBye\n\n");
    }

    #[test]
    fn txt_strips_brace_overrides() {
        let cues = parse_vtt(VTT);
        let txt = render_txt(&cues);
        assert!(txt.contains("Styled"));
        assert!(txt.contains("Hi there"));
    }

    #[test]
    fn malformed_blocks_are_skipped() {
        let srt = "1\nbroken, no arrow\ntext\n\n2\n00:00:01,000 --> 00:00:02,000\nfine\n";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, vec!["fine".to_string()]);
    }

    #[test]
    fn decodes_bom_and_crlf() {
        let mut utf16le: Vec<u8> = vec![0xFF, 0xFE];
        utf16le.extend(
            "1\r\n00:00:01,000 --> 00:00:02,000\r\nhi\r\n"
                .encode_utf16()
                .flat_map(|u| u.to_le_bytes()),
        );
        let text = decode_text(&utf16le);
        assert!(text.contains("hi"));
        let mut utf16be: Vec<u8> = vec![0xFE, 0xFF];
        utf16be.extend("x".encode_utf16().flat_map(|u| u.to_be_bytes()));
        assert!(decode_text(&utf16be).contains('x'));
        let utf8bom = b"\xEF\xBB\xBF1\n00:00:01,000 --> 00:00:02,000\nhi\n";
        assert!(decode_text(utf8bom).starts_with('1'));
    }

    #[test]
    fn txt_output_is_utf8_no_bom() {
        let txt = render_txt(&parse_vtt(VTT));
        assert!(!txt.as_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
    }

    #[test]
    fn srt_indices_renumber() {
        let srt = "7\n00:00:01,000 --> 00:00:02,000\na\n\n42\n00:00:03,000 --> 00:00:04,000\nb\n";
        let out = render_srt(&parse_srt(srt));
        assert!(out.starts_with("1\n"));
        assert!(out.contains("\n2\n00:00:03,000"));
    }
}
