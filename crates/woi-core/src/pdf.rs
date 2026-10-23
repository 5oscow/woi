//! PDF backend: rasterize pages via CoreGraphics, text via PDFKit, and
//! image -> PDF via CGPDFContext.

use std::path::Path;

use objc2_core_foundation::CFRetained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGContext, CGImage, CGImageAlphaInfo,
    CGPDFBox, CGPDFContextBeginPage, CGPDFContextClose, CGPDFContextCreateWithURL,
    CGPDFContextEndPage, CGPDFDocument, CGPDFPage,
};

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
            | Format::Gif => to == Format::Pdf,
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

fn render_page(page: &CGPDFPage, crop: &CGRect, scale: f64) -> Result<CFRetained<CGImage>, Error> {
    let width = (crop.size.width * scale).ceil() as usize;
    let height = (crop.size.height * scale).ceil() as usize;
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
    let full = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(width as f64, height as f64),
    );
    {
        // opaque white background (PDFs have no alpha)
        CGContext::set_gray_fill_color(Some(&context), 1.0, 1.0);
        CGContext::fill_rect(Some(&context), full);
        let target = CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(crop.size.width * scale, crop.size.height * scale),
        );
        let transform =
            CGPDFPage::drawing_transform(Some(page), CGPDFBox::CropBox, target, 0, true);
        CGContext::concat_ctm(Some(&context), transform);
        CGContext::draw_pdf_page(Some(&context), Some(page));
    }
    {
        CGBitmapContextCreateImage(Some(&context))
            .ok_or_else(|| Error::Encode("CGBitmapContextCreateImage failed".into()))
    }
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
        let crop = CGPDFPage::box_rect(Some(&page), CGPDFBox::CropBox);
        // 300 dpi, capped at MAX_SIDE per dimension
        let mut scale = 300.0 / 72.0;
        let longest = crop.size.width.max(crop.size.height);
        if longest * scale > MAX_SIDE {
            scale = MAX_SIDE / longest;
        }
        let image = render_page(&page, &crop, scale)?;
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
    if ctl.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let (source, image) = validated_source(input)?;
    let image = oriented_image(&source, &image)?;
    ctl.report(0.3);
    let pixel_w = CGImage::width(Some(&image)) as f64;
    let pixel_h = CGImage::height(Some(&image)) as f64;
    let dpi = image_dpi(&source).unwrap_or(72.0).max(1.0);
    let point_w = pixel_w * 72.0 / dpi;
    let point_h = pixel_h * 72.0 / dpi;
    let media_box = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(point_w, point_h));
    let url = cf_url(output)?;
    let context = unsafe {
        CGPDFContextCreateWithURL(Some(&url), &media_box, None)
            .ok_or_else(|| Error::Encode("CGPDFContextCreate failed".into()))?
    };
    unsafe {
        CGPDFContextBeginPage(Some(&context), None);
        CGContext::draw_image(Some(&context), media_box, Some(&image));
        CGPDFContextEndPage(Some(&context));
        CGPDFContextClose(Some(&context));
    }
    ctl.report(1.0);
    Ok(())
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
        let mut file = std::fs::File::create(path).unwrap();
        let encoder = png_encoder();
        encoder(&mut file);
    }

    fn png_encoder() -> impl Fn(&mut dyn std::io::Write) {
        |file: &mut dyn std::io::Write| {
            // 4x2 PNG via the image crate
            let mut image = image::RgbImage::new(4, 2);
            for pixel in image.pixels_mut() {
                *pixel = image::Rgb([200, 30, 30]);
            }
            use image::ImageEncoder;
            image::codecs::png::PngEncoder::new(&mut *file)
                .write_image(image.as_raw(), 4, 2, image::ExtendedColorType::Rgb8)
                .unwrap();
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
