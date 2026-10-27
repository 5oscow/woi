use std::collections::HashSet;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;

use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFMutableDictionary, CFNumber, CFRetained, CFString, CFType, CFURL,
    CFURLPathStyle, CGPoint, CGRect, CGSize, Type,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColor, CGColorSpace, CGContext,
    CGDataProvider, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB, kCGColorWhite,
};
use objc2_image_io::{
    CGImageDestination, CGImageSource, CGImageSourceStatus, kCGImageDestinationBackgroundColor,
    kCGImageDestinationLossyCompressionQuality, kCGImagePropertyOrientation,
    kCGImagePropertyTIFFDictionary, kCGImagePropertyTIFFOrientation,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize,
};

use crate::backend::{Backend, Control, Error};
use crate::format::Format;

/// macOS ImageIO image pipeline: hardware-accelerated decode/encode (WebP,
/// RAW, PSD and JPEG XL decode included), libwebp for WebP output, and
/// AppKit's native SVG renderer.
pub(crate) struct ImageIoBackend {
    decodes: HashSet<Format>,
    encodes: HashSet<Format>,
}

impl ImageIoBackend {
    pub(crate) fn new() -> Self {
        let mut decodes = probe(false);
        let mut encodes = probe(true);
        decodes.insert(Format::Svg);
        // only targets we can name (GIF/PSD/JXL encoders may exist but are
        // not offered); WebP goes through libwebp
        encodes.retain(|format| ENCODE_UTIS.iter().any(|(known, _)| known == format));
        encodes.insert(Format::Webp);
        ImageIoBackend { decodes, encodes }
    }

    #[cfg(test)]
    pub(crate) fn caps(&self) -> (HashSet<Format>, HashSet<Format>) {
        (self.decodes.clone(), self.encodes.clone())
    }
}

fn uti_to_format(uti: &str) -> Option<Format> {
    Some(match uti {
        "public.jpeg" => Format::Jpeg,
        "public.png" => Format::Png,
        "public.heic" | "public.heif" => Format::Heic,
        "public.tiff" => Format::Tiff,
        "public.avif" => Format::Avif,
        "com.microsoft.bmp" => Format::Bmp,
        "com.compuserve.gif" => Format::Gif,
        "org.webmproject.webp" => Format::Webp,
        "com.microsoft.ico" => Format::Ico,
        "com.adobe.photoshop-image" => Format::Psd,
        "public.jpeg-xl" => Format::Jxl,
        raw if raw.ends_with("raw-image") => Format::Raw,
        _ => return None,
    })
}

/// ImageIO output formats and their UTIs.
const ENCODE_UTIS: [(Format, &str); 7] = [
    (Format::Jpeg, "public.jpeg"),
    (Format::Png, "public.png"),
    (Format::Heic, "public.heic"),
    (Format::Tiff, "public.tiff"),
    (Format::Avif, "public.avif"),
    (Format::Bmp, "com.microsoft.bmp"),
    (Format::Ico, "com.microsoft.ico"),
];

fn format_uti(format: Format) -> &'static str {
    ENCODE_UTIS
        .iter()
        .find(|(known, _)| *known == format)
        .map(|(_, uti)| *uti)
        .expect("not an ImageIO output format")
}

fn probe(destination: bool) -> HashSet<Format> {
    let list = unsafe {
        if destination {
            CGImageDestination::type_identifiers()
        } else {
            CGImageSource::type_identifiers()
        }
    };
    let mut formats = HashSet::new();
    for i in 0..list.count() {
        let uti = unsafe {
            let raw = list.value_at_index(i);
            CFRetained::retain(NonNull::new_unchecked(raw as *mut CFString))
        };
        if let Some(format) = uti_to_format(&uti.to_string()) {
            formats.insert(format);
        }
    }
    formats
}

pub(crate) fn cf_url(path: &Path) -> Result<CFRetained<CFURL>, Error> {
    let string = CFString::from_str(
        path.to_str()
            .ok_or_else(|| Error::Backend("non-UTF-8 path".into()))?,
    );
    CFURL::with_file_system_path(
        None,
        Some(&string),
        CFURLPathStyle::CFURLPOSIXPathStyle,
        false,
    )
    .ok_or_else(|| Error::Backend("could not build file URL".into()))
}

pub(crate) fn as_cftype<T>(value: &T) -> &CFType {
    unsafe { &*(value as *const T as *const CFType) }
}

pub(crate) type Options = CFRetained<CFMutableDictionary<CFString, CFType>>;

pub(crate) fn immutable(options: &Options) -> &CFDictionary {
    unsafe { &*(&**options as *const CFMutableDictionary<CFString, CFType> as *const CFDictionary) }
}

fn destination_options(to: Format, quality: Option<f32>) -> Option<Options> {
    let dict = CFMutableDictionary::<CFString, CFType>::with_capacity(2);
    let mut any = false;
    let quality = match to {
        Format::Jpeg => Some(quality.unwrap_or(0.9)),
        Format::Heic => Some(quality.unwrap_or(0.85)),
        Format::Avif => Some(quality.unwrap_or(0.7)),
        _ => None,
    };
    if let Some(quality) = quality {
        let number = CFNumber::new_f32(quality);
        unsafe {
            dict.add(
                kCGImageDestinationLossyCompressionQuality,
                as_cftype(&*number),
            );
        }
        any = true;
    }
    if matches!(to, Format::Jpeg | Format::Bmp)
        && let Some(white) = unsafe { CGColor::constant_color(Some(kCGColorWhite)) }
    {
        unsafe {
            dict.add(kCGImageDestinationBackgroundColor, as_cftype(&*white));
        }
        any = true;
    }
    any.then_some(dict)
}

pub(crate) fn srgb() -> Option<CFRetained<CGColorSpace>> {
    unsafe { CGColorSpace::with_name(Some(kCGColorSpaceSRGB)) }
}

/// Properties of the first image. With `upright`, orientation is reset to 1
/// at the top level and in the TIFF dictionary (where JPEG/HEIC also carry
/// it), because the pixels have already been rotated.
pub(crate) fn image_properties(
    source: &CGImageSource,
    upright: bool,
) -> Option<CFRetained<CFDictionary>> {
    let properties = unsafe { source.properties_at_index(0, None) }?;
    if !upright {
        return Some(properties);
    }
    let key = |name: &CFString| name as *const CFString as *const c_void;
    let one = CFNumber::new_i32(1);
    let one = &*one as *const CFNumber as *const c_void;
    unsafe {
        let mutable = CFMutableDictionary::new_copy(None, 0, Some(&properties))?;
        CFMutableDictionary::set_value(Some(&mutable), key(kCGImagePropertyOrientation), one);
        let tiff = properties.value(key(kCGImagePropertyTIFFDictionary));
        if !tiff.is_null()
            && let Some(tiff) =
                CFMutableDictionary::new_copy(None, 0, Some(&*(tiff as *const CFDictionary)))
        {
            CFMutableDictionary::set_value(Some(&tiff), key(kCGImagePropertyTIFFOrientation), one);
            CFMutableDictionary::set_value(
                Some(&mutable),
                key(kCGImagePropertyTIFFDictionary),
                &*tiff as *const CFMutableDictionary as *const c_void,
            );
        }
        Some(CFRetained::retain(
            NonNull::from(&*mutable).cast::<CFDictionary>(),
        ))
    }
}

fn orientation(source: &CGImageSource) -> u8 {
    unsafe {
        let Some(properties) = source.properties_at_index(0, None) else {
            return 1;
        };
        let value =
            properties.value(kCGImagePropertyOrientation as *const CFString as *const c_void);
        if value.is_null() {
            return 1;
        }
        (&*(value as *const CFNumber)).as_i32().unwrap_or(1) as u8
    }
}

pub(crate) fn encode_with_destination(
    source: Option<&CGImageSource>,
    image: Option<&CGImage>,
    properties: Option<&CFDictionary>,
    to: Format,
    output: &Path,
) -> Result<(), Error> {
    encode_with_quality(source, image, properties, to, output, None)
}

/// `encode_with_destination` with an explicit lossy quality (0–1) in place
/// of the format's default.
pub(crate) fn encode_with_quality(
    source: Option<&CGImageSource>,
    image: Option<&CGImage>,
    properties: Option<&CFDictionary>,
    to: Format,
    output: &Path,
    quality: Option<f32>,
) -> Result<(), Error> {
    let url = cf_url(output)?;
    let uti = CFString::from_str(format_uti(to));
    let options = destination_options(to, quality);
    let destination = unsafe {
        CGImageDestination::with_url(&url, &uti, 1, options.as_ref().map(immutable))
            .ok_or_else(|| Error::Encode("CGImageDestinationCreate failed".into()))?
    };
    unsafe {
        match (source, image) {
            (Some(source), _) => destination.add_image_from_source(source, 0, properties),
            (None, Some(image)) => destination.add_image(image, properties),
            (None, None) => return Err(Error::Encode("nothing to write".into())),
        }
        if !destination.finalize() {
            return Err(Error::Encode(format!("could not write {}", to.label())));
        }
    }
    Ok(())
}

/// Open a CGImageSource, reject unreadable/truncated data (the provider data
/// probe forces a real decode — ImageIO otherwise transcodes lazily), and
/// return the source plus its first image.
pub(crate) fn validated_source(
    input: &Path,
) -> Result<(CFRetained<CGImageSource>, CFRetained<CGImage>), Error> {
    let url = cf_url(input)?;
    let source = unsafe {
        CGImageSource::with_url(&url, None)
            .ok_or_else(|| Error::Decode("not a readable image".into()))?
    };
    unsafe {
        if source.count() == 0 || source.status_at_index(0) != CGImageSourceStatus::StatusComplete {
            return Err(Error::Decode(
                "image data is incomplete or unreadable".into(),
            ));
        }
    }
    let image = unsafe {
        source
            .image_at_index(0, None)
            .ok_or_else(|| Error::Decode("could not decode image".into()))?
    };
    let provider = CGImage::data_provider(Some(&image));
    let decoded = provider
        .as_ref()
        .and_then(|p| CGDataProvider::data(Some(p)));
    if decoded.is_none() {
        return Err(Error::Decode(
            "image data is incomplete or unreadable".into(),
        ));
    }
    Ok((source, image))
}

/// The raw first image, or an orientation-baked thumbnail of it when EXIF
/// orientation requires a transform.
pub(crate) fn oriented_image(
    source: &CGImageSource,
    image: &CGImage,
) -> Result<CFRetained<CGImage>, Error> {
    if orientation(source) <= 1 {
        return Ok(image.retain());
    }
    let max_side = (CGImage::width(Some(image)) as u32).max(CGImage::height(Some(image)) as u32);
    let thumb_options = thumbnail_options(max_side);
    unsafe {
        source
            .thumbnail_at_index(0, Some(immutable(&thumb_options)))
            .ok_or_else(|| Error::Decode("could not decode image".into()))
    }
}

/// Largest side ICO entries support.
const ICO_MAX: u32 = 256;

fn convert_imageio(input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    let (source, image) = validated_source(input)?;
    ctl.report(0.2);
    if to == Format::Ico {
        let options = thumbnail_options(ICO_MAX);
        let icon = unsafe { source.thumbnail_at_index(0, Some(immutable(&options))) }
            .ok_or_else(|| Error::Decode("could not decode image".into()))?;
        return encode_with_destination(None, Some(&*square(&icon)?), None, to, output);
    }
    if orientation(&source) <= 1 {
        let properties = image_properties(&source, false);
        encode_with_destination(Some(&source), None, properties.as_deref(), to, output)
    } else {
        let image = oriented_image(&source, &image)?;
        let properties = image_properties(&source, true);
        encode_with_destination(None, Some(&image), properties.as_deref(), to, output)
    }
}

fn thumbnail_options(max_pixel_size: u32) -> Options {
    let dict = CFMutableDictionary::<CFString, CFType>::with_capacity(3);
    let yes = CFBoolean::new(true);
    let size = CFNumber::new_i32(max_pixel_size as i32);
    unsafe {
        dict.add(kCGImageSourceCreateThumbnailFromImageAlways, as_cftype(yes));
        dict.add(kCGImageSourceCreateThumbnailWithTransform, as_cftype(yes));
        dict.add(kCGImageSourceThumbnailMaxPixelSize, as_cftype(&*size));
    }
    dict
}

/// ICO entries must be square and a standard icon size: fit the image,
/// centered, on the smallest transparent canvas of 16/32/48/64/128/256 px
/// that holds its longest side.
fn square(image: &CGImage) -> Result<CFRetained<CGImage>, Error> {
    let (width, height) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let longest = width.max(height).max(1);
    let side = [16, 32, 48, 64, 128, ICO_MAX as usize]
        .into_iter()
        .find(|&s| s >= longest)
        .unwrap_or(ICO_MAX as usize);
    let scale = side as f64 / longest as f64;
    let (w, h) = (width as f64 * scale, height as f64 * scale);
    let space = srgb().ok_or_else(|| Error::Backend("no sRGB colorspace".into()))?;
    let context = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            side,
            side,
            8,
            side * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or_else(|| Error::Backend("CGBitmapContextCreate failed".into()))?;
    CGContext::draw_image(
        Some(&context),
        CGRect::new(
            CGPoint::new((side as f64 - w) / 2.0, (side as f64 - h) / 2.0),
            CGSize::new(w, h),
        ),
        Some(image),
    );
    CGBitmapContextCreateImage(Some(&context))
        .ok_or_else(|| Error::Backend("CGBitmapContextCreateImage failed".into()))
}

/// Premultiplied-RGBA bytes → CGImage.
pub(crate) fn cgimage_from_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<CFRetained<CGImage>, Error> {
    use objc2_core_foundation::CFData;
    use objc2_core_graphics::{CGBitmapInfo, CGColorRenderingIntent};
    let data = CFData::from_bytes(rgba);
    let provider = CGDataProvider::with_cf_data(Some(&data))
        .ok_or_else(|| Error::Backend("CGDataProviderCreate failed".into()))?;
    let space = srgb().ok_or_else(|| Error::Backend("no sRGB colorspace".into()))?;
    unsafe {
        CGImage::new(
            width as usize,
            height as usize,
            8,
            32,
            width as usize * 4,
            Some(&space),
            CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
        .ok_or_else(|| Error::Backend("CGImageCreate failed".into()))
    }
}

/// CGImage → unpremultiplied RGBA bytes in a fresh buffer (top-down rows).
pub(crate) fn rgba_from_cgimage(image: &CGImage) -> Result<(Vec<u8>, u32, u32), Error> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    let mut buffer = vec![0u8; width * height * 4];
    let space = srgb().ok_or_else(|| Error::Backend("no sRGB colorspace".into()))?;
    let context = unsafe {
        CGBitmapContextCreate(
            buffer.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or_else(|| Error::Backend("CGBitmapContextCreate failed".into()))?;
    CGContext::draw_image(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width as f64, height as f64),
        ),
        Some(image),
    );
    drop(context);
    unpremultiply(&mut buffer);
    Ok((buffer, width as u32, height as u32))
}

fn unpremultiply(buffer: &mut [u8]) {
    for pixel in buffer.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        if alpha == 0 {
            pixel[0] = 0;
            pixel[1] = 0;
            pixel[2] = 0;
        } else if alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((*channel as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

pub(crate) fn encode_webp(
    rgba: &[u8],
    width: u32,
    height: u32,
    output: &Path,
    quality: f32,
) -> Result<(), Error> {
    let mut config =
        webp::WebPConfig::new().map_err(|_| Error::Backend("WebPConfig init failed".into()))?;
    config.quality = quality;
    config.method = 2;
    config.thread_level = 1;
    config.lossless = 0;
    let memory = webp::Encoder::from_rgba(rgba, width, height)
        .encode_advanced(&config)
        .map_err(|code| Error::Encode(format!("webp encode failed ({code:?})")))?;
    std::fs::write(output, &*memory).map_err(Error::Io)
}

/// Render an SVG with AppKit's native renderer: the long side is scaled up
/// to 2048 px (never down) and capped at 8192 px, or fit to `ICO_MAX` for icons.
fn rasterize_svg(input: &Path, icon: bool) -> Result<CFRetained<CGImage>, Error> {
    use objc2::AnyThread;
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
    let path = input
        .to_str()
        .ok_or_else(|| Error::Backend("non-UTF-8 path".into()))?;
    objc2::rc::autoreleasepool(|_| {
        let image = NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path))
            .ok_or_else(|| Error::Decode("not a readable SVG".into()))?;
        let size = image.size();
        let longest = size.width.max(size.height);
        if !longest.is_finite() || longest <= 0.0 {
            return Err(Error::Decode("empty SVG".into()));
        }
        let scale = if icon {
            ICO_MAX as f64 / longest
        } else {
            (2048.0 / longest).max(1.0).min(8192.0 / longest)
        };
        let mut rect = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new((size.width * scale).round(), (size.height * scale).round()),
        );
        let cg = unsafe { image.CGImageForProposedRect_context_hints(&mut rect, None, None) }
            .ok_or_else(|| Error::Decode("could not render SVG".into()))?;
        Ok(cg.retain())
    })
}

impl Backend for ImageIoBackend {
    fn can_convert(&self, from: Format, to: Format) -> bool {
        self.decodes.contains(&from) && self.encodes.contains(&to)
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
        let image = match from {
            Format::Svg => rasterize_svg(input, to == Format::Ico)?,
            _ if to == Format::Webp => {
                let (source, image) = validated_source(input)?;
                oriented_image(&source, &image)?
            }
            _ => return convert_imageio(input, to, output, ctl),
        };
        ctl.report(0.5);
        if to == Format::Webp {
            let (rgba, w, h) = rgba_from_cgimage(&image)?;
            encode_webp(&rgba, w, h, output, 85.0)
        } else if to == Format::Ico {
            encode_with_destination(None, Some(&*square(&image)?), None, to, output)
        } else {
            encode_with_destination(None, Some(&image), None, to, output)
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    pub(crate) fn ctl() -> Control {
        let (tx, _rx) = async_channel::unbounded();
        Control::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tx,
        )
    }

    pub(crate) fn backend() -> ImageIoBackend {
        ImageIoBackend::new()
    }

    /// Encode an image natively; pixels are straight RGBA (keep alpha 0 or 255).
    pub(crate) fn write_image(
        path: PathBuf,
        (w, h): (u32, u32),
        to: Format,
        pixel: impl Fn(u32, u32) -> [u8; 4],
    ) -> PathBuf {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&pixel(x, y));
            }
        }
        let image = cgimage_from_rgba(&rgba, w, h).unwrap();
        encode_with_destination(None, Some(&image), None, to, &path).unwrap();
        path
    }

    /// Decoded (unpremultiplied RGBA, width, height).
    pub(crate) fn decode(path: &Path) -> (Vec<u8>, u32, u32) {
        let (source, image) = validated_source(path).unwrap();
        rgba_from_cgimage(&oriented_image(&source, &image).unwrap()).unwrap()
    }

    fn png_with_alpha(dir: &Path, name: &str) -> PathBuf {
        write_image(dir.join(name), (40, 20), Format::Png, |x, _| {
            if x < 20 {
                [200, 10, 10, 255]
            } else {
                [0, 0, 0, 0]
            }
        })
    }

    pub(crate) fn jpeg(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        write_image(dir.join(name), (w, h), Format::Jpeg, |x, y| {
            [(x % 256) as u8, (y % 256) as u8, 128, 255]
        })
    }

    #[test]
    fn probe_reports_formats() {
        let (decodes, encodes) = backend().caps();
        for required in [Format::Jpeg, Format::Png, Format::Heic, Format::Tiff] {
            assert!(decodes.contains(&required), "decode {required:?}");
            assert!(encodes.contains(&required), "encode {required:?}");
        }
        assert!(decodes.contains(&Format::Gif));
        assert!(decodes.contains(&Format::Webp));
        assert!(decodes.contains(&Format::Svg));
        assert!(encodes.contains(&Format::Webp));
    }

    #[test]
    fn png_to_jpeg_flattens_alpha_on_white() {
        let dir = tempfile::tempdir().unwrap();
        let input = png_with_alpha(dir.path(), "in.png");
        let out = dir.path().join("out.jpg");
        backend()
            .convert(&input, Format::Png, Format::Jpeg, &out, &ctl())
            .unwrap();
        let (rgba, w, h) = decode(&out);
        assert_eq!((w, h), (40, 20));
        let at = ((10 * w + 30) * 4) as usize;
        let transparent_pixel = &rgba[at..at + 3];
        assert!(
            transparent_pixel[0] > 200 && transparent_pixel[1] > 200 && transparent_pixel[2] > 200,
            "transparent area should be white, got {transparent_pixel:?}"
        );
    }

    #[test]
    fn jpeg_png_heic_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let input = jpeg(dir.path(), "in.jpg", 64, 32);
        let b = backend();
        let (decodes, encodes) = b.caps();
        let png = dir.path().join("out.png");
        b.convert(&input, Format::Jpeg, Format::Png, &png, &ctl())
            .unwrap();
        let (_, w, h) = decode(&png);
        assert_eq!((w, h), (64, 32));
        if decodes.contains(&Format::Heic) && encodes.contains(&Format::Heic) {
            let heic = dir.path().join("out.heic");
            b.convert(&input, Format::Jpeg, Format::Heic, &heic, &ctl())
                .unwrap();
            let back = dir.path().join("back.png");
            b.convert(&heic, Format::Heic, Format::Png, &back, &ctl())
                .unwrap();
            let (_, w, h) = decode(&back);
            assert_eq!((w, h), (64, 32));
        }
    }

    #[test]
    fn exif_orientation_is_baked() {
        let dir = tempfile::tempdir().unwrap();
        let input = jpeg(dir.path(), "in.jpg", 40, 20);
        // Rewrite with EXIF orientation = 6 (90° CW) via ImageIO properties.
        let url = cf_url(&input).unwrap();
        let source = unsafe { CGImageSource::with_url(&url, None).unwrap() };
        let rotated = dir.path().join("rot.jpg");
        let out_url = cf_url(&rotated).unwrap();
        let uti = CFString::from_str("public.jpeg");
        let props = CFMutableDictionary::<CFString, CFType>::with_capacity(1);
        let six = CFNumber::new_i32(6);
        unsafe {
            props.add(kCGImagePropertyOrientation, as_cftype(&*six));
        }
        unsafe {
            let dest = CGImageDestination::with_url(&out_url, &uti, 1, None).unwrap();
            dest.add_image_from_source(&source, 0, Some(props.as_opaque()));
            assert!(dest.finalize());
        }
        let out = dir.path().join("out.png");
        backend()
            .convert(&rotated, Format::Jpeg, Format::Png, &out, &ctl())
            .unwrap();
        let (_, w, h) = decode(&out);
        assert_eq!((w, h), (20, 40));
    }

    #[test]
    fn webp_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let input = jpeg(dir.path(), "in.jpg", 48, 24);
        let b = backend();
        let webp = dir.path().join("out.webp");
        b.convert(&input, Format::Jpeg, Format::Webp, &webp, &ctl())
            .unwrap();
        let (_, w, h) = decode(&webp);
        assert_eq!((w, h), (48, 24));
        let back = dir.path().join("back.png");
        b.convert(&webp, Format::Webp, Format::Png, &back, &ctl())
            .unwrap();
        let (_, w, h) = decode(&back);
        assert_eq!((w, h), (48, 24));
    }

    #[test]
    fn svg_to_png_size_rule() {
        let dir = tempfile::tempdir().unwrap();
        let svg = dir.path().join("icon.svg");
        std::fs::write(
            &svg,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#336699"/></svg>"##,
        )
        .unwrap();
        let out = dir.path().join("out.png");
        backend()
            .convert(&svg, Format::Svg, Format::Png, &out, &ctl())
            .unwrap();
        let (rgba, w, h) = decode(&out);
        assert_eq!((w, h), (2048, 1024));
        let at = ((512 * w + 1024) * 4) as usize;
        let pixel = &rgba[at..at + 3];
        for (got, want) in pixel.iter().zip([0x33u8, 0x66, 0x99]) {
            assert!(got.abs_diff(want) <= 2, "pixel {pixel:?}");
        }
        let icon = dir.path().join("icon.ico");
        backend()
            .convert(&svg, Format::Svg, Format::Ico, &icon, &ctl())
            .unwrap();
        assert_eq!(decode(&icon).1, 256);
    }

    #[test]
    fn raster_to_ico_snaps_to_icon_size() {
        let dir = tempfile::tempdir().unwrap();
        let input = jpeg(dir.path(), "in.jpg", 160, 120);
        let icon = dir.path().join("out.ico");
        backend()
            .convert(&input, Format::Jpeg, Format::Ico, &icon, &ctl())
            .unwrap();
        let (_, w, h) = decode(&icon);
        assert_eq!((w, h), (256, 256));
    }

    #[test]
    fn corrupt_input_is_decode_error() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("bad.png");
        std::fs::write(&input, b"this is not an image at all").unwrap();
        let out = dir.path().join("out.jpg");
        let err = backend()
            .convert(&input, Format::Png, Format::Jpeg, &out, &ctl())
            .unwrap_err();
        assert!(matches!(err, Error::Decode(_)));
        assert!(!out.exists());
    }

    #[test]
    fn webp_output_bakes_exif_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let input = jpeg(dir.path(), "in.jpg", 40, 20);
        let url = cf_url(&input).unwrap();
        let source = unsafe { CGImageSource::with_url(&url, None).unwrap() };
        let rotated = dir.path().join("rot.jpg");
        let out_url = cf_url(&rotated).unwrap();
        let uti = CFString::from_str("public.jpeg");
        let props = CFMutableDictionary::<CFString, CFType>::with_capacity(1);
        let six = CFNumber::new_i32(6);
        unsafe {
            props.add(kCGImagePropertyOrientation, as_cftype(&*six));
        }
        unsafe {
            let dest = CGImageDestination::with_url(&out_url, &uti, 1, None).unwrap();
            dest.add_image_from_source(&source, 0, Some(props.as_opaque()));
            assert!(dest.finalize());
        }
        let out = dir.path().join("out.webp");
        backend()
            .convert(&rotated, Format::Jpeg, Format::Webp, &out, &ctl())
            .unwrap();
        let (_, w, h) = decode(&out);
        assert_eq!((w, h), (20, 40));
    }

    #[test]
    fn truncated_png_is_decode_error() {
        let dir = tempfile::tempdir().unwrap();
        let good = png_with_alpha(dir.path(), "good.png");
        let bytes = std::fs::read(&good).unwrap();
        let input = dir.path().join("truncated.png");
        std::fs::write(&input, &bytes[..bytes.len() / 3]).unwrap();
        let out = dir.path().join("out.jpg");
        let err = backend()
            .convert(&input, Format::Png, Format::Jpeg, &out, &ctl())
            .unwrap_err();
        assert!(matches!(err, Error::Decode(_) | Error::Encode(_)));
    }
}

#[cfg(test)]
mod timing_tests {
    use super::*;
    #[test]
    fn orientation6_4000x3000_timing() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("big.jpg");
        tests::write_image(input.clone(), (4000, 3000), Format::Jpeg, |x, y| {
            [(x % 251) as u8, (y % 251) as u8, ((x * y) % 251) as u8, 255]
        });
        // stamp orientation 6 via ImageIO
        let url = cf_url(&input).unwrap();
        let source = unsafe { CGImageSource::with_url(&url, None).unwrap() };
        let oriented = dir.path().join("big6.jpg");
        let out_url = cf_url(&oriented).unwrap();
        let uti = CFString::from_str("public.jpeg");
        let props = CFMutableDictionary::<CFString, CFType>::with_capacity(1);
        let six = CFNumber::new_i32(6);
        unsafe {
            props.add(kCGImagePropertyOrientation, as_cftype(&*six));
        }
        unsafe {
            let d = CGImageDestination::with_url(&out_url, &uti, 1, None).unwrap();
            d.add_image_from_source(&source, 0, Some(props.as_opaque()));
            assert!(d.finalize());
        }
        let out = dir.path().join("out.png");
        let start = std::time::Instant::now();
        tests::backend()
            .convert(&oriented, Format::Jpeg, Format::Png, &out, &tests::ctl())
            .unwrap();
        eprintln!(
            "orientation6 4000x3000 JPEG->PNG: {} ms",
            start.elapsed().as_millis()
        );
        let (_, w, h) = tests::decode(&out);
        assert_eq!((w, h), (3000, 4000));
    }
}
