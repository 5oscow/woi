//! AppKit-drawn PDFs and PDFKit text export:
//! - Word/ODT/RTF (read natively) and HTML/Markdown/plain text (via an RTF
//!   intermediate from textutil) are paginated with TextKit and drawn into a
//!   PDF context, honouring the document's paper size and margins.
//! - SVG is drawn as vector PDF.
//! - PDF text, with fonts and styles, is exported to Word/RTF/ODT.

use std::path::Path;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, Message};
use objc2_app_kit::{
    NSAttributedStringDocumentFormats, NSBottomMarginDocumentAttribute,
    NSDocumentTypeDocumentAttribute, NSGraphicsContext, NSImage, NSLayoutManager,
    NSLeftMarginDocumentAttribute, NSOfficeOpenXMLTextDocumentType, NSOpenDocumentTextDocumentType,
    NSPaperSizeDocumentAttribute, NSRTFTextDocumentType, NSRightMarginDocumentAttribute,
    NSTextContainer, NSTextKit1ListMarkerFormatDocumentOption, NSTextStorage,
    NSTopMarginDocumentAttribute,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGContext, CGPDFContextBeginPage, CGPDFContextClose, CGPDFContextCreateWithURL,
    CGPDFContextEndPage,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSLocale, NSMutableAttributedString, NSNumber, NSPoint,
    NSRange, NSRect, NSSize, NSString, NSURL, NSValue,
};
use objc2_pdf_kit::PDFDocument;

use crate::backend::{Backend, Control, Error};
use crate::document::{markdown_via_textutil, run_textutil};
use crate::format::Format;
use crate::image::cf_url;

pub(crate) struct TypesetBackend {
    textutil: bool,
}

impl TypesetBackend {
    pub(crate) fn new() -> Self {
        TypesetBackend {
            textutil: Path::new("/usr/bin/textutil").is_file(),
        }
    }
}

impl Backend for TypesetBackend {
    fn name(&self) -> &'static str {
        "typeset"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        use Format::*;
        match (from, to) {
            (Docx | Doc | Odt | Rtf | Svg, Pdf) => true,
            (Txt | Html | Md, Pdf) => self.textutil,
            (Pdf, Docx | Rtf | Odt) => true,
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
        match (from, to) {
            (Format::Svg, Format::Pdf) => svg_to_pdf(input, output),
            (Format::Pdf, _) => pdf_to_rich_text(input, to, output),
            (Format::Txt | Format::Html | Format::Md, Format::Pdf) => {
                // the text system's HTML importer needs the main thread; an
                // RTF made by textutil (out of process) sidesteps it
                let rtf = output.with_extension("rtf");
                let staged = if from == Format::Md {
                    markdown_via_textutil(input, Format::Rtf, &rtf, ctl)
                } else {
                    run_textutil(input, Format::Rtf, &rtf, ctl)
                };
                let result = staged.and_then(|()| typeset(&rtf, output, ctl));
                std::fs::remove_file(&rtf).ok();
                result
            }
            (_, Format::Pdf) => typeset(input, output, ctl),
            _ => Err(Error::Unsupported),
        }
    }
}

fn file_url(path: &Path) -> Result<Retained<NSURL>, Error> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::Backend("non-UTF-8 path".into()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}

/// Page size and margins in points.
struct Page {
    size: CGSize,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

impl Page {
    /// A4 where the metric system is used, US Letter elsewhere; 1" margins.
    fn default_for_locale() -> Page {
        let size = if NSLocale::currentLocale().usesMetricSystem() {
            CGSize::new(595.0, 842.0)
        } else {
            CGSize::new(612.0, 792.0)
        };
        Page {
            size,
            left: 72.0,
            right: 72.0,
            top: 72.0,
            bottom: 72.0,
        }
    }

    /// The document's own paper size and margins where it declares them.
    fn from_attributes(attributes: Option<&NSDictionary<NSString, AnyObject>>) -> Page {
        let mut page = Page::default_for_locale();
        let Some(attributes) = attributes else {
            return page;
        };
        unsafe {
            if let Some(size) = attributes
                .objectForKey(NSPaperSizeDocumentAttribute)
                .and_then(|value| value.downcast::<NSValue>().ok())
            {
                let size = size.sizeValue();
                if size.width >= 144.0 && size.height >= 144.0 {
                    page.size = CGSize::new(size.width, size.height);
                }
            }
            for (key, slot) in [
                (NSLeftMarginDocumentAttribute, &mut page.left),
                (NSRightMarginDocumentAttribute, &mut page.right),
                (NSTopMarginDocumentAttribute, &mut page.top),
                (NSBottomMarginDocumentAttribute, &mut page.bottom),
            ] {
                if let Some(number) = attributes
                    .objectForKey(key)
                    .and_then(|value| value.downcast::<NSNumber>().ok())
                {
                    *slot = number.doubleValue().clamp(0.0, 216.0);
                }
            }
        }
        page
    }
}

/// Lay `input` (any format the text system reads natively) out on pages
/// and draw them into a new PDF at `output`.
pub(crate) fn typeset(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    let url = file_url(input)?;
    let mut attributes = None;
    // list bullets/numbers are only part of the text when asked for (TextKit 1)
    let markers = NSNumber::new_bool(true);
    let options = NSDictionary::from_slices(
        &[unsafe { NSTextKit1ListMarkerFormatDocumentOption }],
        &[markers.as_ref() as &AnyObject],
    );
    let text = unsafe {
        NSAttributedString::initWithURL_options_documentAttributes_error(
            NSAttributedString::alloc(),
            &url,
            &options,
            Some(&mut attributes),
        )
    }
    .map_err(|error| Error::Decode(error.localizedDescription().to_string()))?;
    ctl.report(0.2);
    let page = Page::from_attributes(attributes.as_deref());
    let body = CGSize::new(
        (page.size.width - page.left - page.right).max(72.0),
        (page.size.height - page.top - page.bottom).max(72.0),
    );

    let storage = NSTextStorage::new();
    storage.setAttributedString(&text);
    let layout = NSLayoutManager::new();
    layout.setBackgroundLayoutEnabled(false);
    storage.addLayoutManager(&layout);
    let total = layout.numberOfGlyphs();
    let mut pages = Vec::new();
    loop {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let container = NSTextContainer::initWithSize(NSTextContainer::alloc(), body);
        container.setLineFragmentPadding(0.0);
        layout.addTextContainer(&container);
        let range = layout.glyphRangeForTextContainer(&container);
        let end = range.location + range.length;
        pages.push(range);
        // a zero-length page means something taller than a page; stop
        // rather than loop forever
        if end >= total || range.length == 0 {
            break;
        }
    }
    ctl.report(0.5);

    let media_box = CGRect::new(CGPoint::new(0.0, 0.0), page.size);
    let pdf = unsafe { CGPDFContextCreateWithURL(Some(&*cf_url(output)?), &media_box, None) }
        .ok_or_else(|| Error::Encode("CGPDFContextCreate failed".into()))?;
    let origin = NSPoint::new(page.left, page.top);
    for (index, range) in pages.iter().enumerate() {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        unsafe { CGPDFContextBeginPage(Some(&pdf), None) };
        CGContext::save_g_state(Some(&pdf));
        // TextKit draws top-down
        CGContext::translate_ctm(Some(&pdf), 0.0, page.size.height);
        CGContext::scale_ctm(Some(&pdf), 1.0, -1.0);
        let context = NSGraphicsContext::graphicsContextWithCGContext_flipped(&pdf, true);
        NSGraphicsContext::setCurrentContext(Some(&context));
        layout.drawBackgroundForGlyphRange_atPoint(*range, origin);
        layout.drawGlyphsForGlyphRange_atPoint(*range, origin);
        NSGraphicsContext::setCurrentContext(None);
        CGContext::restore_g_state(Some(&pdf));
        CGPDFContextEndPage(Some(&pdf));
        ctl.report(0.5 + 0.5 * (index + 1) as f32 / pages.len() as f32);
    }
    CGPDFContextClose(Some(&pdf));
    Ok(())
}

/// Vector PDF of an SVG at its intrinsic size.
fn svg_to_pdf(input: &Path, output: &Path) -> Result<(), Error> {
    let path = input
        .to_str()
        .ok_or_else(|| Error::Backend("non-UTF-8 path".into()))?;
    let image = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path))
        .ok_or_else(|| Error::Decode("not a readable SVG".into()))?;
    let size = image.size();
    if !(size.width > 0.0 && size.height > 0.0) {
        return Err(Error::Decode("empty SVG".into()));
    }
    let media_box = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(size.width, size.height));
    let pdf = unsafe { CGPDFContextCreateWithURL(Some(&*cf_url(output)?), &media_box, None) }
        .ok_or_else(|| Error::Encode("CGPDFContextCreate failed".into()))?;
    unsafe { CGPDFContextBeginPage(Some(&pdf), None) };
    let context = NSGraphicsContext::graphicsContextWithCGContext_flipped(&pdf, false);
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(size.width, size.height),
    ));
    NSGraphicsContext::setCurrentContext(None);
    CGPDFContextEndPage(Some(&pdf));
    CGPDFContextClose(Some(&pdf));
    Ok(())
}

/// Styled text of every page, joined with page breaks, written as `to`.
fn pdf_to_rich_text(input: &Path, to: Format, output: &Path) -> Result<(), Error> {
    let document = unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &*file_url(input)?) }
        .ok_or_else(|| Error::Decode("PDFKit could not open the document".into()))?;
    let text = NSMutableAttributedString::new();
    let page_break = NSAttributedString::from_nsstring(&NSString::from_str("\u{000C}"));
    let pages = unsafe { document.pageCount() };
    for index in 0..pages {
        let Some(page) = (unsafe { document.pageAtIndex(index) }) else {
            continue;
        };
        if let Some(content) = unsafe { page.attributedString() } {
            if index > 0 {
                text.appendAttributedString(&page_break);
            }
            text.appendAttributedString(&content);
        }
    }
    if text.string().to_string().trim().is_empty() {
        return Err(Error::Backend("this PDF has no selectable text".into()));
    }
    let kind = unsafe {
        match to {
            Format::Docx => NSOfficeOpenXMLTextDocumentType,
            Format::Odt => NSOpenDocumentTextDocumentType,
            Format::Rtf => NSRTFTextDocumentType,
            _ => return Err(Error::Unsupported),
        }
    };
    let options = NSDictionary::from_slices(
        &[unsafe { NSDocumentTypeDocumentAttribute }],
        &[kind.retain().as_ref() as &AnyObject],
    );
    let data = unsafe {
        text.dataFromRange_documentAttributes_error(NSRange::new(0, text.length()), &options)
    }
    .map_err(|error| Error::Encode(error.localizedDescription().to_string()))?;
    std::fs::write(output, data.to_vec()).map_err(Error::Io)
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

    fn page_count(pdf: &Path) -> usize {
        let document =
            unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &file_url(pdf).unwrap()) }
                .expect("readable PDF");
        unsafe { document.pageCount() }
    }

    #[test]
    fn text_paginates_and_round_trips_through_word() {
        let dir = tempfile::tempdir().unwrap();
        let txt = dir.path().join("long.txt");
        let body: String = (1..=400)
            .map(|line| format!("Line {line} of a document that should span pages.\n"))
            .collect();
        std::fs::write(&txt, body).unwrap();
        let backend = TypesetBackend::new();
        let pdf = dir.path().join("long.pdf");
        backend
            .convert(&txt, Format::Txt, Format::Pdf, &pdf, &ctl())
            .unwrap();
        let pages = page_count(&pdf);
        assert!(pages >= 5, "expected several pages, got {pages}");
        assert!(!dir.path().join("long.rtf").exists());

        let docx = dir.path().join("back.docx");
        backend
            .convert(&pdf, Format::Pdf, Format::Docx, &docx, &ctl())
            .unwrap();
        assert!(std::fs::read(&docx).unwrap().starts_with(b"PK"));
        let docx_pdf = dir.path().join("again.pdf");
        backend
            .convert(&docx, Format::Docx, Format::Pdf, &docx_pdf, &ctl())
            .unwrap();
        assert!(page_count(&docx_pdf) >= 1);
    }

    #[test]
    fn markdown_and_svg_to_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let md = dir.path().join("notes.md");
        std::fs::write(&md, "# Title\n\nSome *styled* text.\n\n- a\n- b\n").unwrap();
        let pdf = dir.path().join("notes.pdf");
        TypesetBackend::new()
            .convert(&md, Format::Md, Format::Pdf, &pdf, &ctl())
            .unwrap();
        assert_eq!(page_count(&pdf), 1);

        let svg = dir.path().join("icon.svg");
        std::fs::write(
            &svg,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#336699"/></svg>"##,
        )
        .unwrap();
        let out = dir.path().join("icon.pdf");
        TypesetBackend::new()
            .convert(&svg, Format::Svg, Format::Pdf, &out, &ctl())
            .unwrap();
        assert_eq!(page_count(&out), 1);
    }
}
