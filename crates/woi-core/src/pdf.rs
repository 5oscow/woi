//! PDF backend: rasterize pages via CoreGraphics, text via PDFKit, and
//! image -> PDF via CGPDFContext.

use std::path::Path;

use objc2_core_foundation::CFRetained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGContext, CGImage, CGImageAlphaInfo,
    CGPDFBox, CGPDFContextClose, CGPDFContextCreateWithURL, CGPDFDocument, CGPDFPage,
};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
use objc2_pdf_kit::{PDFDocument, PDFPage};

use crate::backend::{Backend, Control, Error};
use crate::format::Format;
use crate::image::{cf_url, encode_with_destination, oriented_image, srgb, validated_source};

const MAX_SIDE: f64 = 12_000.0;

/// Pdf -> Png/Jpeg/Txt; images -> Pdf.
pub struct PdfBackend;

impl Backend for PdfBackend {
    fn name(&self) -> &'static str {
        "pdf"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        match from {
            Format::Pdf => matches!(to, Format::Png | Format::Jpeg | Format::Txt),
            Format::Jpeg
            | Format::Png
            | Format::Heic
            | Format::Tiff
            | Format::Bmp
            | Format::Webp
            | Format::Avif
            | Format::Gif
            | Format::Ico
            | Format::Raw
            | Format::Psd
            | Format::Jxl => to == Format::Pdf,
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
            (Format::Pdf, Format::Png | Format::Jpeg) => pdf_to_images(input, to, output, ctl),
            (Format::Pdf, Format::Txt) => pdf_to_text(input, output),
            (from, Format::Pdf) => image_to_pdf(input, from, output, ctl),
            _ => Err(Error::Unsupported),
        }
    }
}

fn open_document(input: &Path) -> Result<CFRetained<CGPDFDocument>, Error> {
    let url = cf_url(input)?;
    let document = {
        CGPDFDocument::with_url(Some(&url))
            .ok_or_else(|| Error::Decode("not a readable PDF".into()))?
    };
    if CGPDFDocument::is_encrypted(Some(&document)) && !CGPDFDocument::is_unlocked(Some(&document))
    {
        return Err(Error::Decode("PDF is encrypted".into()));
    }
    let pages = CGPDFDocument::number_of_pages(Some(&document));
    if pages == 0 {
        return Err(Error::Decode("PDF has no pages".into()));
    }
    Ok(document)
}

/// Page size in points as displayed: the crop box, swapped for 90°/270°
/// rotated pages.
fn displayed_size(page: &CGPDFPage) -> CGSize {
    let crop = CGPDFPage::box_rect(Some(page), CGPDFBox::CropBox);
    if CGPDFPage::rotation_angle(Some(page)).rem_euclid(180) == 90 {
        CGSize::new(crop.size.height, crop.size.width)
    } else {
        crop.size
    }
}

fn render_page(page: &CGPDFPage, scale: f64) -> Result<CFRetained<CGImage>, Error> {
    let size = displayed_size(page);
    let width = (size.width * scale).ceil() as usize;
    let height = (size.height * scale).ceil() as usize;
    let space = srgb().ok_or_else(|| Error::Backend("no sRGB colorspace".into()))?;
    let context = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or_else(|| Error::Backend("CGBitmapContextCreate failed".into()))?;
    // opaque white background (PDFs have no alpha)
    CGContext::set_gray_fill_color(Some(&context), 1.0, 1.0);
    CGContext::fill_rect(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width as f64, height as f64),
        ),
    );
    // the drawing transform only ever scales down, so map the page at 1x
    // (it handles crop origin and rotation) and scale the CTM ourselves
    CGContext::scale_ctm(Some(&context), scale, scale);
    let target = CGRect::new(CGPoint::new(0.0, 0.0), size);
    let transform = CGPDFPage::drawing_transform(Some(page), CGPDFBox::CropBox, target, 0, true);
    CGContext::concat_ctm(Some(&context), transform);
    CGContext::draw_pdf_page(Some(&context), Some(page));
    CGBitmapContextCreateImage(Some(&context))
        .ok_or_else(|| Error::Encode("CGBitmapContextCreateImage failed".into()))
}

fn pdf_to_images(input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    let document = open_document(input)?;
    let pages = CGPDFDocument::number_of_pages(Some(&document));
    if ctl.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let stem = input
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("page")
        .to_string();
    let digits = pages.to_string().len().max(1);
    let single = pages == 1;
    if !single {
        std::fs::create_dir_all(output).map_err(Error::Io)?;
    }
    for number in 1..=pages {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let page = {
            CGPDFDocument::page(Some(&document), number)
                .ok_or_else(|| Error::Decode(format!("could not read page {number}")))?
        };
        // 300 dpi, capped at MAX_SIDE per dimension
        let size = displayed_size(&page);
        let longest = size.width.max(size.height).max(1.0);
        let scale = (300.0 / 72.0f64).min(MAX_SIDE / longest);
        let image = render_page(&page, scale)?;
        let page_output = if single {
            output.to_path_buf()
        } else {
            output.join(format!("{stem} {number:0>digits$}.{}", to.extension()))
        };
        encode_with_destination(None, Some(&image), None, to, &page_output)?;
        ctl.report(number as f32 / pages as f32);
    }
    Ok(())
}

fn pdf_to_text(input: &Path, output: &Path) -> Result<(), Error> {
    use objc2::{ClassType, msg_send};
    use objc2_foundation::{NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&input.to_string_lossy()));
    let document = unsafe {
        let alloc: *mut objc2::runtime::AnyObject =
            msg_send![objc2_pdf_kit::PDFDocument::class(), alloc];
        let raw: *mut objc2::runtime::AnyObject = msg_send![alloc, initWithURL: &*url];
        objc2::rc::Retained::from_raw(raw as *mut objc2_pdf_kit::PDFDocument)
            .ok_or_else(|| Error::Decode("PDFKit could not open the document".into()))?
    };
    let text = unsafe { document.string() }
        .map(|string| string.to_string())
        .unwrap_or_default();
    if text.trim().is_empty() {
        return Err(Error::Backend("this PDF has no selectable text".into()));
    }
    std::fs::write(output, text).map_err(Error::Io)
}

fn image_to_pdf(input: &Path, _from: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    images_to_pdf(&[input.to_path_buf()], output, ctl)
}

/// One page per image, each sized to its image at the image's DPI.
pub(crate) fn images_to_pdf(
    inputs: &[std::path::PathBuf],
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    let url = cf_url(output)?;
    let context = unsafe {
        CGPDFContextCreateWithURL(Some(&url), std::ptr::null(), None)
            .ok_or_else(|| Error::Encode("CGPDFContextCreate failed".into()))?
    };
    for (index, input) in inputs.iter().enumerate() {
        if ctl.is_cancelled() {
            CGPDFContextClose(Some(&context));
            return Err(Error::Cancelled);
        }
        let page = validated_source(input).and_then(|(source, image)| {
            let image = oriented_image(&source, &image)?;
            Ok((image_dpi(&source), image))
        });
        let (dpi, image) = match page {
            Ok(page) => page,
            Err(error) => {
                CGPDFContextClose(Some(&context));
                return Err(error);
            }
        };
        let dpi = dpi.unwrap_or(72.0).max(1.0);
        let point_w = CGImage::width(Some(&image)) as f64 * 72.0 / dpi;
        let point_h = CGImage::height(Some(&image)) as f64 * 72.0 / dpi;
        let media_box = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(point_w, point_h));
        unsafe { CGContext::begin_page(Some(&context), &media_box) };
        CGContext::draw_image(Some(&context), media_box, Some(&image));
        CGContext::end_page(Some(&context));
        ctl.report((index + 1) as f32 / inputs.len() as f32);
    }
    CGPDFContextClose(Some(&context));
    Ok(())
}

/// Open with PDFKit (page edits and rewriting); rejects locked documents.
fn open_pdfkit(input: &Path) -> Result<Retained<PDFDocument>, Error> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&input.to_string_lossy()));
    let document = unsafe { PDFDocument::initWithURL(PDFDocument::alloc(), &url) }
        .ok_or_else(|| Error::Decode("not a readable PDF".into()))?;
    if unsafe { document.isLocked() } {
        return Err(Error::Decode("PDF is password protected".into()));
    }
    if unsafe { document.pageCount() } == 0 {
        return Err(Error::Decode("PDF has no pages".into()));
    }
    Ok(document)
}

fn write_pdfkit(
    document: &PDFDocument,
    output: &Path,
    options: Option<&NSDictionary<NSString, AnyObject>>,
) -> Result<(), Error> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&output.to_string_lossy()));
    let written = unsafe {
        match options {
            Some(options) => document.writeToURL_withOptions(&url, Some(options)),
            None => document.writeToURL(&url),
        }
    };
    if written {
        Ok(())
    } else {
        Err(Error::Encode("could not write the PDF".into()))
    }
}

/// A standalone copy of a page, so inserting it elsewhere never moves it
/// out of its own document.
fn page_copy(page: &PDFPage) -> Retained<PDFPage> {
    unsafe { objc2::msg_send![page, copy] }
}

/// Re-save with images downsampled and recompressed as JPEG.
pub(crate) fn compress_pdf(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    use objc2_pdf_kit::{
        PDFDocumentOptimizeImagesForScreenOption, PDFDocumentSaveImagesAsJPEGOption,
    };
    let document = open_pdfkit(input)?;
    ctl.report(0.2);
    let yes = NSNumber::new_bool(true);
    let options = unsafe {
        NSDictionary::from_slices(
            &[
                PDFDocumentSaveImagesAsJPEGOption,
                PDFDocumentOptimizeImagesForScreenOption,
            ],
            &[yes.as_ref() as &AnyObject, yes.as_ref() as &AnyObject],
        )
    };
    write_pdfkit(&document, output, Some(&options))?;
    crate::edit::ensure_smaller(input, output)
}

/// Turn every page a quarter clockwise.
pub(crate) fn rotate_pdf(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    let document = open_pdfkit(input)?;
    let count = unsafe { document.pageCount() };
    for index in 0..count {
        if let Some(page) = unsafe { document.pageAtIndex(index) } {
            unsafe { page.setRotation((page.rotation() + 90).rem_euclid(360)) };
        }
    }
    ctl.report(0.5);
    write_pdfkit(&document, output, None)
}

/// One PDF per page in the directory `output`.
pub(crate) fn split_pdf(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    let document = open_pdfkit(input)?;
    let count = unsafe { document.pageCount() };
    if count < 2 {
        return Err(Error::Backend("this PDF has only one page".into()));
    }
    std::fs::create_dir_all(output).map_err(Error::Io)?;
    let stem = crate::engine::output_stem(input);
    let digits = count.to_string().len();
    for index in 0..count {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let page = unsafe { document.pageAtIndex(index) }
            .ok_or_else(|| Error::Decode(format!("could not read page {}", index + 1)))?;
        let single = unsafe { PDFDocument::init(PDFDocument::alloc()) };
        unsafe { single.insertPage_atIndex(&page_copy(&page), 0) };
        let name = format!("{stem} {:0>digits$}.pdf", index + 1);
        write_pdfkit(&single, &output.join(name), None)?;
        ctl.report((index + 1) as f32 / count as f32);
    }
    Ok(())
}

/// Append every page of `inputs[1..]` to `inputs[0]`, in order.
pub(crate) fn merge_pdfs(
    inputs: &[std::path::PathBuf],
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    let (first, rest) = inputs
        .split_first()
        .ok_or_else(|| Error::Backend("nothing to merge".into()))?;
    let merged = open_pdfkit(first)?;
    for (done, input) in rest.iter().enumerate() {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let document = open_pdfkit(input)?;
        for index in 0..unsafe { document.pageCount() } {
            if let Some(page) = unsafe { document.pageAtIndex(index) } {
                unsafe { merged.insertPage_atIndex(&page_copy(&page), merged.pageCount()) };
            }
        }
        ctl.report((done + 1) as f32 / inputs.len() as f32);
    }
    write_pdfkit(&merged, output, None)
}

/// DPI from the source's top-level properties, falling back to 72.
fn image_dpi(source: &objc2_image_io::CGImageSource) -> Option<f64> {
    unsafe {
        let properties = objc2_image_io::CGImageSource::properties_at_index(source, 0, None)?;
        let key = objc2_core_foundation::CFString::from_str("DPIWidth");
        let value = properties
            .value(&*key as *const objc2_core_foundation::CFString as *const core::ffi::c_void);
        if value.is_null() {
            return None;
        }
        let number = &*(value as *const objc2_core_foundation::CFNumber);
        let dpi = number.as_f64()?;
        (dpi > 0.0).then_some(dpi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_graphics::{CGPDFContextBeginPage, CGPDFContextEndPage};
    use tempfile::TempDir;

    fn ctl() -> Control {
        let (tx, _rx) = async_channel::unbounded();
        Control::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tx,
        )
    }

    /// Minimal N-page PDF via CGPDFContext (blank pages, optional text).
    #[allow(deprecated)]
    fn make_pdf(path: &Path, page_count: usize, text: Option<&str>) {
        let media_box = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(72.0, 72.0));
        let url = cf_url(path).unwrap();
        let context = unsafe { CGPDFContextCreateWithURL(Some(&url), &media_box, None).unwrap() };
        for index in 0..page_count {
            unsafe {
                CGPDFContextBeginPage(Some(&context), None);
                if let Some(text) = text {
                    CGContext::set_rgb_fill_color(Some(&context), 0.0, 0.0, 0.0, 1.0);
                    let label = format!("{text} {index}");
                    CGContext::select_font(
                        Some(&context),
                        c"Helvetica".as_ptr(),
                        10.0,
                        objc2_core_graphics::CGTextEncoding::EncodingMacRoman,
                    );
                    CGContext::show_text_at_point(
                        Some(&context),
                        10.0,
                        36.0,
                        label.as_ptr().cast(),
                        label.len(),
                    );
                }
                CGPDFContextEndPage(Some(&context));
            }
        }
        CGPDFContextClose(Some(&context));
        drop(context);
    }

    fn tiny_png(path: &Path) {
        crate::image::tests::write_image(path.to_path_buf(), (4, 2), Format::Png, |_, _| {
            [200, 30, 30, 255]
        });
    }

    #[test]
    fn page_render_fills_the_canvas() {
        let dir = TempDir::new().unwrap();
        let pdf = dir.path().join("red.pdf");
        let media_box = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(144.0, 72.0));
        let context =
            unsafe { CGPDFContextCreateWithURL(Some(&cf_url(&pdf).unwrap()), &media_box, None) }
                .unwrap();
        unsafe { CGPDFContextBeginPage(Some(&context), None) };
        CGContext::set_rgb_fill_color(Some(&context), 1.0, 0.0, 0.0, 1.0);
        CGContext::fill_rect(Some(&context), media_box);
        CGPDFContextEndPage(Some(&context));
        CGPDFContextClose(Some(&context));
        drop(context);
        let png = dir.path().join("red.png");
        PdfBackend
            .convert(&pdf, Format::Pdf, Format::Png, &png, &ctl())
            .unwrap();
        let (rgba, w, h) = crate::image::tests::decode(&png);
        assert_eq!((w, h), (600, 300));
        // corners too: the old renderer centred the page at 1x
        for (x, y) in [(2, 2), (w - 3, h - 3), (w / 2, h / 2)] {
            let at = ((y * w + x) * 4) as usize;
            assert!(
                rgba[at] > 240 && rgba[at + 1] < 20,
                "pixel ({x},{y}) {:?}",
                &rgba[at..at + 4]
            );
        }
    }

    #[test]
    fn image_to_pdf_to_png_round_trip() {
        let backend = PdfBackend;
        let dir = TempDir::new().unwrap();
        let png = dir.path().join("tiny.png");
        tiny_png(&png);
        let pdf = dir.path().join("tiny.pdf");
        backend
            .convert(&png, Format::Png, Format::Pdf, &pdf, &ctl())
            .unwrap();
        assert!(pdf.is_file());
        assert!(std::fs::read(&pdf).unwrap().starts_with(b"%PDF"));
        let out = dir.path().join("rendered.png");
        backend
            .convert(&pdf, Format::Pdf, Format::Png, &out, &ctl())
            .unwrap();
        assert!(out.is_file());
        // 4x2px at default 72 dpi -> 4x2pt media box -> ~17x8 px at 300 dpi
        let (source, image) = validated_source(&out).unwrap();
        let _ = source;
        assert_eq!(
            CGImage::width(Some(&image)),
            (4.0f64 * 300.0 / 72.0).ceil() as usize
        );
        assert_eq!(
            CGImage::height(Some(&image)),
            (2.0f64 * 300.0 / 72.0).ceil() as usize
        );
    }

    #[test]
    fn multi_page_pdf_writes_directory() {
        let backend = PdfBackend;
        let dir = TempDir::new().unwrap();
        let pdf = dir.path().join("book.pdf");
        make_pdf(&pdf, 3, None);
        let output = dir.path().join("book-pages-tmp");
        backend
            .convert(&pdf, Format::Pdf, Format::Png, &output, &ctl())
            .unwrap();
        assert!(output.is_dir());
        let mut names: Vec<_> = std::fs::read_dir(&output)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["book 1.png", "book 2.png", "book 3.png"]);
        // 72pt at 300dpi -> 300px
        let (source, image) = validated_source(&output.join("book 1.png")).unwrap();
        let _ = source;
        assert_eq!(CGImage::width(Some(&image)), 300);
    }

    #[test]
    fn pdf_with_text_extracts() {
        let backend = PdfBackend;
        let dir = TempDir::new().unwrap();
        let pdf = dir.path().join("words.pdf");
        make_pdf(&pdf, 2, Some("hello-woi"));
        let out = dir.path().join("words.txt");
        backend
            .convert(&pdf, Format::Pdf, Format::Txt, &out, &ctl())
            .unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.contains("hello-woi"), "{text}");
    }

    #[test]
    fn textless_pdf_errors() {
        let backend = PdfBackend;
        let dir = TempDir::new().unwrap();
        let pdf = dir.path().join("blank.pdf");
        make_pdf(&pdf, 1, None);
        let result = backend.convert(
            &pdf,
            Format::Pdf,
            Format::Txt,
            &dir.path().join("blank.txt"),
            &ctl(),
        );
        assert!(matches!(result, Err(Error::Backend(_))));
    }

    #[test]
    fn corrupt_pdf_is_decode_error() {
        let backend = PdfBackend;
        let dir = TempDir::new().unwrap();
        let pdf = dir.path().join("junk.pdf");
        std::fs::write(&pdf, b"not a pdf at all").unwrap();
        let result = backend.convert(
            &pdf,
            Format::Pdf,
            Format::Png,
            &dir.path().join("junk.png"),
            &ctl(),
        );
        assert!(matches!(result, Err(Error::Decode(_))));
        assert!(!dir.path().join("junk.png").exists());
    }
}
