//! Document conversions: `textutil` for office formats, `pulldown-cmark` for
//! Markdown (chained through `textutil` for office targets).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::backend::{Backend, Control, Error};
use crate::format::Format;

const TEXTUTIL: &str = "/usr/bin/textutil";

fn textutil_format(format: Format) -> Option<&'static str> {
    Some(match format {
        Format::Docx => "docx",
        Format::Doc => "doc",
        Format::Odt => "odt",
        Format::Rtf => "rtf",
        Format::Txt => "txt",
        Format::Html => "html",
        _ => return None,
    })
}

/// Run textutil `input -> output` where output's extension selects the target
/// format. `to` must be a format textutil supports. Kills the child on cancel.
fn run_textutil(input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    let format = textutil_format(to).ok_or(Error::Unsupported)?;
    let mut args = vec!["-convert".to_string(), format.to_string()];
    if to == Format::Txt || to == Format::Html {
        args.push("-encoding".into());
        args.push("UTF-8".into());
    }
    if input
        .extension()
        .is_some_and(|ext| ext == "txt" || ext == "md")
    {
        args.push("-inputencoding".into());
        args.push("UTF-8".into());
    }
    args.push("-output".into());
    args.push(output.to_string_lossy().into_owned());
    args.push(input.to_string_lossy().into_owned());
    let mut child = Command::new(TEXTUTIL)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::Io)?;
    // Poll the child on a timer; mpsc lets us take stderr without deadlocking
    // on the child's output pipe (read after wait would also work for the small
    // amount textutil writes, but keep it non-blocking anyway).
    let (done_tx, done_rx) = mpsc::channel();
    let stderr = child.stderr.take();
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr {
            use std::io::Read;
            pipe.read_to_end(&mut buf).ok();
        }
        if done_tx.send(buf).is_err() {
            log::debug!("textutil stderr receiver dropped");
        }
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stderr = done_rx.try_recv().unwrap_or_default();
                // textutil exits 0 even when the input can't be read — the
                // output's existence is the real success signal.
                if status.success() && output.is_file() {
                    return Ok(());
                }
                let first = String::from_utf8_lossy(&stderr)
                    .lines()
                    .next()
                    .unwrap_or("textutil produced no output")
                    .to_string();
                return Err(Error::Backend(first));
            }
            Ok(None) => {
                if ctl.is_cancelled() {
                    if let Err(error) = child.kill() {
                        log::debug!("textutil kill: {error}");
                    }
                    if let Err(error) = child.wait() {
                        log::debug!("textutil wait: {error}");
                    }
                    return Err(Error::Cancelled);
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(error) => return Err(Error::Io(error)),
        }
    }
}

/// `/usr/bin/textutil` backend: Docx/Doc/Odt/Rtf/Txt/Html between each other.
pub struct TextutilBackend {
    available: bool,
}

impl Default for TextutilBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl TextutilBackend {
    pub fn new() -> Self {
        Self {
            available: Path::new(TEXTUTIL).is_file(),
        }
    }
}

impl Backend for TextutilBackend {
    fn name(&self) -> &'static str {
        "textutil"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        self.available
            && textutil_format(from).is_some()
            && textutil_format(to).is_some()
            && from != to
    }

    fn convert(
        &self,
        input: &Path,
        _from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        run_textutil(input, to, output, ctl)
    }
}

/// `pulldown-cmark` backend: Markdown -> Html/Txt directly, Md -> office
/// formats via rendered-HTML + textutil, and Txt -> Md verbatim.
pub struct MarkdownBackend {
    textutil: bool,
}

impl Default for MarkdownBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MarkdownBackend {
    pub fn new() -> Self {
        Self {
            textutil: Path::new(TEXTUTIL).is_file(),
        }
    }
}

impl Backend for MarkdownBackend {
    fn name(&self) -> &'static str {
        "markdown"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        match from {
            Format::Md => {
                matches!(to, Format::Html | Format::Txt)
                    || (self.textutil
                        && matches!(to, Format::Docx | Format::Rtf | Format::Doc | Format::Odt))
            }
            Format::Txt => to == Format::Md,
            _ => false,
        }
    }

    fn convert(
        &self,
        input: &Path,
        from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        match (from, to) {
            (Format::Md, Format::Html) => {
                let html = markdown_to_html(&std::fs::read_to_string(input).map_err(Error::Io)?);
                std::fs::write(output, html).map_err(Error::Io)
            }
            (Format::Md, Format::Txt) => {
                let text = markdown_to_text(&std::fs::read_to_string(input).map_err(Error::Io)?);
                std::fs::write(output, text).map_err(Error::Io)
            }
            (Format::Md, Format::Docx | Format::Rtf | Format::Doc | Format::Odt) => {
                let dir = output.parent().unwrap_or_else(|| Path::new("."));
                let html_path = unique_html_temp(dir);
                let html = markdown_to_html(&std::fs::read_to_string(input).map_err(Error::Io)?);
                std::fs::write(&html_path, html).map_err(Error::Io)?;
                let result = run_textutil(&html_path, to, output, ctl);
                if let Err(error) = std::fs::remove_file(&html_path) {
                    log::debug!("temp html cleanup: {error}");
                }
                result
            }
            (Format::Txt, Format::Md) => {
                let text = std::fs::read(input).map_err(Error::Io)?;
                std::fs::write(output, text).map_err(Error::Io)
            }
            _ => Err(Error::Unsupported),
        }
    }
}

fn unique_html_temp(dir: &Path) -> PathBuf {
    for index in 0.. {
        let candidate = dir.join(format!(".woi-md-{index}.html"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

/// Render markdown to a standalone HTML5 document (UTF-8). The title is the
/// first heading's text when present.
fn markdown_to_html(markdown: &str) -> String {
    use pulldown_cmark::{Options, Parser, html};
    let parser = Parser::new_ext(markdown, Options::all());
    let title = markdown
        .lines()
        .find_map(|line| {
            let line = line.trim();
            if line.starts_with('#') {
                let title = line.trim_start_matches(['#', ' ']);
                (!title.is_empty()).then(|| title.to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| "document".to_string());
    let mut body = String::new();
    html::push_html(&mut body, parser);
    let mut document = String::with_capacity(body.len() + 128);
    document.push_str("<!doctype html>\n<html><head>\n<meta charset=\"utf-8\">\n<title>");
    for ch in title.chars() {
        match ch {
            '&' => document.push_str("&amp;"),
            '<' => document.push_str("&lt;"),
            '>' => document.push_str("&gt;"),
            '"' => document.push_str("&quot;"),
            _ => document.push(ch),
        }
    }
    document.push_str("</title>\n</head><body>\n");
    document.push_str(&body);
    document.push_str("\n</body></html>\n");
    document
}

/// Plain-text rendering: paragraphs blank-line separated, list items as "- ",
/// code blocks verbatim.
fn markdown_to_text(markdown: &str) -> String {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let mut out = String::new();
    let mut indent = 0usize;
    let mut pending_item = false;
    for event in Parser::new_ext(markdown, Options::all()) {
        match event {
            Event::Start(Tag::Paragraph) => {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    if out.ends_with('\n') {
                        out.push('\n');
                    } else {
                        out.push_str("\n\n");
                    }
                }
            }
            Event::Start(Tag::Item) => {
                out.push_str(&"  ".repeat(indent));
                out.push_str("- ");
                pending_item = false;
            }
            Event::End(TagEnd::Item) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::Start(Tag::List(_)) => {
                indent += 1;
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::End(TagEnd::List(_)) => {
                indent = indent.saturating_sub(1);
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::Start(Tag::CodeBlock(_)) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push('\n');
            }
            Event::Text(text) | Event::Code(text) => {
                let _ = pending_item;
                out.push_str(&text);
            }
            Event::SoftBreak => out.push(' '),
            Event::HardBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn ctl_for_test() -> Control {
        let (tx, _rx) = async_channel::unbounded();
        Control::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tx,
        )
    }

    fn write(dir: &TempDir, name: &str, contents: &str) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn txt_to_docx_to_txt_round_trip() {
        let backend = TextutilBackend::new();
        let dir = TempDir::new().unwrap();
        let input = write(&dir, "note.txt", "hello woi — café ☕ line two\n");
        let docx = dir.path().join("note.docx");
        backend
            .convert(&input, Format::Txt, Format::Docx, &docx, &ctl_for_test())
            .unwrap();
        assert!(docx.is_file());
        let back = dir.path().join("back.txt");
        backend
            .convert(&docx, Format::Docx, Format::Txt, &back, &ctl_for_test())
            .unwrap();
        let text = std::fs::read_to_string(&back).unwrap();
        assert!(text.contains("hello woi — café ☕ line two"), "{text}");
    }

    #[test]
    fn html_to_rtf_and_docx_to_html() {
        let backend = TextutilBackend::new();
        let dir = TempDir::new().unwrap();
        let html = write(
            &dir,
            "page.html",
            "<html><body><h1>Title</h1><p>para text</p></body></html>",
        );
        let rtf = dir.path().join("page.rtf");
        backend
            .convert(&html, Format::Html, Format::Rtf, &rtf, &ctl_for_test())
            .unwrap();
        let contents = std::fs::read(&rtf).unwrap();
        assert!(contents.starts_with(b"{\\rtf"), "{contents:?}");
        let docx = dir.path().join("page.docx");
        backend
            .convert(&html, Format::Html, Format::Docx, &docx, &ctl_for_test())
            .unwrap();
        let back = dir.path().join("back.html");
        backend
            .convert(&docx, Format::Docx, Format::Html, &back, &ctl_for_test())
            .unwrap();
        assert!(
            std::fs::read_to_string(&back)
                .unwrap()
                .contains("para text")
        );
    }

    #[test]
    fn missing_input_errors() {
        let backend = TextutilBackend::new();
        let dir = TempDir::new().unwrap();
        let result = backend.convert(
            &dir.path().join("nope.txt"),
            Format::Txt,
            Format::Docx,
            &dir.path().join("o.docx"),
            &ctl_for_test(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn md_to_html_and_txt() {
        let backend = MarkdownBackend::new();
        let dir = TempDir::new().unwrap();
        let input = write(
            &dir,
            "doc.md",
            "# Heading One\n\nsome *para*\n\n- item a\n- item b\n\n```\ncode x\n```\n",
        );
        let html = dir.path().join("doc.html");
        backend
            .convert(&input, Format::Md, Format::Html, &html, &ctl_for_test())
            .unwrap();
        let contents = std::fs::read_to_string(&html).unwrap();
        assert!(contents.contains("<h1>Heading One</h1>"), "{contents}");
        assert!(contents.contains("<em>para</em>"), "{contents}");
        assert!(
            contents.contains("<title>Heading One</title>"),
            "{contents}"
        );
        let txt = dir.path().join("doc.txt");
        backend
            .convert(&input, Format::Md, Format::Txt, &txt, &ctl_for_test())
            .unwrap();
        let text = std::fs::read_to_string(&txt).unwrap();
        assert!(text.contains("Heading One"), "{text}");
        assert!(text.contains("- item a"), "{text}");
        assert!(text.contains("code x"), "{text}");
    }

    #[test]
    fn md_to_docx_via_textutil_chain() {
        let backend = MarkdownBackend::new();
        let dir = TempDir::new().unwrap();
        let input = write(&dir, "doc.md", "# T\n\nmd body text\n");
        let docx = dir.path().join("doc.docx");
        backend
            .convert(&input, Format::Md, Format::Docx, &docx, &ctl_for_test())
            .unwrap();
        assert!(docx.is_file());
        let back = dir.path().join("back.txt");
        TextutilBackend::new()
            .convert(&docx, Format::Docx, Format::Txt, &back, &ctl_for_test())
            .unwrap();
        assert!(
            std::fs::read_to_string(&back)
                .unwrap()
                .contains("md body text")
        );
    }
}
