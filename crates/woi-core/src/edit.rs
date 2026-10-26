//! In-place style image edits for the Tools wheel: each reads one image and
//! writes the edited copy in the same format (background removal writes a
//! PNG with alpha). Orientation is always baked into the pixels first.

use std::path::Path;

use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGInterpolationQuality,
};

use crate::backend::{Control, Error};
use crate::format::Format;
use crate::image::{
    cgimage_from_rgba, encode_webp, encode_with_quality, image_properties, oriented_image,
    rgba_from_cgimage, srgb, validated_source,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum ImageEdit {
    Compress,
    HalfSize,
    RotateRight,
    FlipHorizontal,
    StripMetadata,
}

/// Lossy formats the Compress tool re-encodes.
pub(crate) fn compressible(format: Format) -> bool {
    matches!(
        format,
        Format::Jpeg | Format::Heic | Format::Webp | Format::Avif
    )
}

/// Quality used by Compress (0–1); the conversion default for JPEG is 0.9.
const COMPRESS_QUALITY: f32 = 0.6;

pub(crate) fn edit_image(
    input: &Path,
    format: Format,
    edit: ImageEdit,
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    let (source, image) = validated_source(input)?;
    let image = oriented_image(&source, &image)?;
    ctl.report(0.3);
    let (width, height) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
    let image = match edit {
        ImageEdit::HalfSize => {
            let (w, h) = ((width / 2).max(1), (height / 2).max(1));
            redraw(&image, (w, h), (w, h), |_| {})?
        }
        ImageEdit::RotateRight => redraw(&image, (height, width), (width, height), |context| {
            // quarter turn clockwise in a y-up context: rotate by -90° about
            // the origin, then shift the image back into the canvas
            CGContext::translate_ctm(Some(context), 0.0, width as f64);
            CGContext::rotate_ctm(Some(context), -std::f64::consts::FRAC_PI_2);
        })?,
        ImageEdit::FlipHorizontal => redraw(&image, (width, height), (width, height), |context| {
            CGContext::translate_ctm(Some(context), width as f64, 0.0);
            CGContext::scale_ctm(Some(context), -1.0, 1.0);
        })?,
        ImageEdit::Compress | ImageEdit::StripMetadata => image,
    };
    if ctl.is_cancelled() {
        return Err(Error::Cancelled);
    }
    ctl.report(0.6);
    // metadata survives every edit but StripMetadata, with orientation reset
    // because the pixels are now upright
    let properties = match edit {
        ImageEdit::StripMetadata => None,
        _ => image_properties(&source, true),
    };
    let quality = (edit == ImageEdit::Compress).then_some(COMPRESS_QUALITY);
    if format == Format::Webp {
        let (rgba, w, h) = rgba_from_cgimage(&image)?;
        let quality = quality.map_or(90.0, |q| q * 100.0);
        encode_webp(&rgba, w, h, output, quality)?;
    } else {
        encode_with_quality(
            None,
            Some(&image),
            properties.as_deref(),
            format,
            output,
            quality,
        )?;
    }
    if edit == ImageEdit::Compress {
        ensure_smaller(input, output)?;
    }
    Ok(())
}

/// Compress must actually save space; a re-encode that grows the file (an
/// already heavily compressed photo) is reported instead of kept.
pub(crate) fn ensure_smaller(input: &Path, output: &Path) -> Result<(), Error> {
    let before = std::fs::metadata(input).map_err(Error::Io)?.len();
    let after = std::fs::metadata(output).map_err(Error::Io)?.len();
    if after as f64 >= before as f64 * 0.95 {
        return Err(Error::Backend("already as small as it gets".into()));
    }
    Ok(())
}

/// Draw `image` at `draw` size into a `canvas`-sized bitmap after
/// `transform` has set up the CTM. Keeps the image's own color space when a
/// bitmap context accepts it (wide-gamut photos stay wide), else sRGB.
fn redraw(
    image: &CGImage,
    canvas: (usize, usize),
    draw: (usize, usize),
    transform: impl Fn(&CGContext),
) -> Result<CFRetained<CGImage>, Error> {
    let (width, height) = canvas;
    let context = [CGImage::color_space(Some(image)), srgb()]
        .into_iter()
        .flatten()
        .find_map(|space| bitmap(&space, width, height))
        .ok_or_else(|| Error::Backend("CGBitmapContextCreate failed".into()))?;
    CGContext::set_interpolation_quality(Some(&context), CGInterpolationQuality::High);
    transform(&context);
    let size = CGSize::new(draw.0 as f64, draw.1 as f64);
    CGContext::draw_image(
        Some(&context),
        CGRect::new(CGPoint::new(0.0, 0.0), size),
        Some(image),
    );
    CGBitmapContextCreateImage(Some(&context))
        .ok_or_else(|| Error::Backend("CGBitmapContextCreateImage failed".into()))
}

fn bitmap(space: &CGColorSpace, width: usize, height: usize) -> Option<CFRetained<CGContext>> {
    unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            width,
            height,
            8,
            width * 4,
            Some(space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
}

/// Cut the subject out with Vision's foreground instance mask (the model
/// behind Photos' "Lift Subject") and write it as a PNG with alpha.
pub(crate) fn remove_background(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    use objc2::AnyThread;
    use objc2_core_video::{
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_OneComponent8,
        kCVPixelFormatType_OneComponent32Float,
    };
    use objc2_foundation::{NSArray, NSDictionary};
    use objc2_vision::{VNGenerateForegroundInstanceMaskRequest, VNImageRequestHandler, VNRequest};

    let (source, image) = validated_source(input)?;
    let image = oriented_image(&source, &image)?;
    ctl.report(0.1);
    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &image,
            &NSDictionary::new(),
        )
    };
    let request = unsafe { VNGenerateForegroundInstanceMaskRequest::new() };
    let as_request: objc2::rc::Retained<VNRequest> =
        objc2::rc::Retained::into_super(objc2::rc::Retained::into_super(request.clone()));
    let requests = NSArray::from_retained_slice(&[as_request]);
    handler
        .performRequests_error(&requests)
        .map_err(|error| Error::Backend(error.localizedDescription().to_string()))?;
    if ctl.is_cancelled() {
        return Err(Error::Cancelled);
    }
    ctl.report(0.6);
    let observation = unsafe { request.results() }
        .and_then(|results| results.firstObject())
        .ok_or_else(|| Error::Backend("no subject found".into()))?;
    let mask = unsafe {
        observation.generateScaledMaskForImageForInstances_fromRequestHandler_error(
            &observation.allInstances(),
            &handler,
        )
    }
    .map_err(|error| Error::Backend(error.localizedDescription().to_string()))?;
    let (mut rgba, width, height) = rgba_from_cgimage(&image)?;
    let (mask_w, mask_h) = (CVPixelBufferGetWidth(&mask), CVPixelBufferGetHeight(&mask));
    if (mask_w, mask_h) != (width as usize, height as usize) {
        return Err(Error::Backend("subject mask size mismatch".into()));
    }
    let format = CVPixelBufferGetPixelFormatType(&mask);
    unsafe { CVPixelBufferLockBaseAddress(&mask, CVPixelBufferLockFlags::ReadOnly) };
    let base = CVPixelBufferGetBaseAddress(&mask) as *const u8;
    let stride = CVPixelBufferGetBytesPerRow(&mask);
    let coverage = |x: usize, y: usize| -> f32 {
        // SAFETY: (x, y) is inside the locked buffer; rows are `stride` bytes
        unsafe {
            let row = base.add(y * stride);
            if format == kCVPixelFormatType_OneComponent32Float {
                (row as *const f32).add(x).read_unaligned()
            } else if format == kCVPixelFormatType_OneComponent8 {
                *row.add(x) as f32 / 255.0
            } else {
                1.0
            }
        }
    };
    let supported = !base.is_null()
        && (format == kCVPixelFormatType_OneComponent32Float
            || format == kCVPixelFormatType_OneComponent8);
    if supported {
        for y in 0..mask_h {
            for x in 0..mask_w {
                let pixel = &mut rgba[(y * mask_w + x) * 4..][..4];
                let alpha = pixel[3] as f32 * coverage(x, y).clamp(0.0, 1.0);
                pixel[3] = alpha.round() as u8;
                // back to premultiplied for CGImage
                for channel in &mut pixel[..3] {
                    *channel = (*channel as f32 * alpha / 255.0).round() as u8;
                }
            }
        }
    }
    unsafe { CVPixelBufferUnlockBaseAddress(&mask, CVPixelBufferLockFlags::ReadOnly) };
    if !supported {
        return Err(Error::Backend("unexpected subject mask format".into()));
    }
    ctl.report(0.85);
    let cutout = cgimage_from_rgba(&rgba, width, height)?;
    encode_with_quality(None, Some(&cutout), None, Format::Png, output, None)
}
