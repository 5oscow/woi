use std::collections::HashSet;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;

use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFMutableDictionary, CFNumber, CFRetained, CFString, CFType,
    CFURL, CFURLPathStyle, CGPoint, CGRect, CGSize, Type,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapInfo, CGColor, CGColorRenderingIntent, CGColorSpace, CGContext,
    CGDataProvider, CGImage, CGImageAlphaInfo, kCGColorSpaceSRGB, kCGColorWhite,
};
use objc2_image_io::{
    CGImageDestination, CGImageSource, CGImageSourceStatus, kCGImageDestinationBackgroundColor,
    kCGImageDestinationLossyCompressionQuality, kCGImagePropertyOrientation,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize,
};

use crate::backend::{Backend, Control, Error};
use crate::format::Format;

/// macOS ImageIO image pipeline: hardware-accelerated decode/encode, plus a
/// WebP bridge (image/webp crates) and SVG rasterization (resvg).
pub(crate) struct ImageIoBackend {
    decodes: HashSet<Format>,
    encodes: HashSet<Format>,
}

impl ImageIoBackend {
    pub(crate) fn new() -> Self {
        let mut decodes = probe(false);
        let mut encodes = probe(true);
        decodes.insert(Format::Webp);
        decodes.insert(Format::Svg);
        encodes.remove(&Format::Gif); // GIF encode exists on macOS but is not a woi target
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
        _ => return None,
    })
}

pub(crate) fn format_uti(format: Format) -> &'static str {
    match format {
        Format::Jpeg => "public.jpeg",
        Format::Png => "public.png",
        Format::Heic => "public.heic",
        Format::Tiff => "public.tiff",
        Format::Avif => "public.avif",
        Format::Bmp => "com.microsoft.bmp",
        _ => unreachable!("not an ImageIO output format"),
    }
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

fn as_cftype<T>(value: &T) -> &CFType {
    unsafe { &*(value as *const T as *const CFType) }
}

type Options = CFRetained<CFMutableDictionary<CFString, CFType>>;

fn immutable(options: &Options) -> &CFDictionary {
    unsafe { &*(&**options as *const CFMutableDictionary<CFString, CFType> as *const CFDictionary) }
}

fn destination_options(to: Format) -> Option<Options> {
    let dict = CFMutableDictionary::<CFString, CFType>::with_capacity(2);
    let mut any = false;
    let quality = match to {
        Format::Jpeg => Some(0.9),
        Format::Heic => Some(0.85),
        Format::Avif => Some(0.7),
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

/// Properties of the first image, minus orientation (which we bake into pixels).
fn image_properties(
    source: &CGImageSource,
    strip_orientation: bool,
) -> Option<CFRetained<CFDictionary>> {
    let properties = unsafe { source.properties_at_index(0, None) }?;
    if !strip_orientation {
        return Some(properties);
    }
    let mutable = unsafe { CFMutableDictionary::new_copy(None, 0, Some(&properties)) }?;
    unsafe {
        CFMutableDictionary::remove_value(
            Some(&mutable),
            kCGImagePropertyOrientation as *const CFString as *const c_void,
        );
    }
    Some(unsafe { CFRetained::retain(NonNull::from(&*mutable).cast::<CFDictionary>()) })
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
    let url = cf_url(output)?;
    let uti = CFString::from_str(format_uti(to));
    let options = destination_options(to);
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
            return Err(Error::Encode(format!(
                "could not write {}",
                output.display()
            )));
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

fn convert_imageio(input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    let (source, image) = validated_source(input)?;
    ctl.report(0.2);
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

/// Premultiplied-RGBA bytes → CGImage.
fn cgimage_from_rgba(rgba: &[u8], width: u32, height: u32) -> Result<CFRetained<CGImage>, Error> {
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
fn rgba_from_cgimage(image: &CGImage) -> Result<(Vec<u8>, u32, u32), Error> {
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

fn decode_webp(input: &Path) -> Result<(Vec<u8>, u32, u32), Error> {
    let bytes = std::fs::read(input).map_err(Error::Io)?;
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::WebP)
        .map_err(|e| Error::Decode(e.to_string()))?;
    let rgba = image.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    Ok((rgba.into_raw(), width, height))
}

fn encode_webp(rgba: &[u8], width: u32, height: u32, output: &Path) -> Result<(), Error> {
    let mut config =
        webp::WebPConfig::new().map_err(|_| Error::Backend("WebPConfig init failed".into()))?;
    config.quality = 85.0;
    config.method = 2;
    config.thread_level = 1;
    config.lossless = 0;
    let memory = webp::Encoder::from_rgba(rgba, width, height)
        .encode_advanced(&config)
        .map_err(|code| Error::Encode(format!("webp encode failed ({code:?})")))?;
    std::fs::write(output, &*memory).map_err(Error::Io)
}

fn rasterize_svg(input: &Path) -> Result<(Vec<u8>, u32, u32), Error> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(input).map_err(Error::Io)?;
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(&data, &options).map_err(|e| Error::Decode(e.to_string()))?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if width <= 0.0 || height <= 0.0 {
        return Err(Error::Decode("empty SVG".into()));
    }
    let longest = width.max(height);
    let scale = if longest < 2048.0 {
        2048.0 / longest
    } else {
        1.0
    }
    .min(8192.0 / longest);
    let (rw, rh) = (
        (width * scale).round() as u32,
        (height * scale).round() as u32,
    );
    let mut pixmap = tiny_skia::Pixmap::new(rw, rh)
        .ok_or_else(|| Error::Backend("could not allocate pixmap".into()))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok((pixmap.data().to_vec(), rw, rh))
}

impl Backend for ImageIoBackend {
    fn name(&self) -> &'static str {
        "imageio"
    }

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
        if to == Format::Webp && from == Format::Webp {
            let (rgba, w, h) = decode_webp(input)?;
            return encode_webp(&rgba, w, h, output);
        }
        if to == Format::Webp {
            let (rgba, w, h) = match from {
                Format::Svg => rasterize_svg(input)?,
                _ => {
                    let (source, image) = validated_source(input)?;
                    let image = oriented_image(&source, &image)?;
                    rgba_from_cgimage(&image)?
                }
            };
            return encode_webp(&rgba, w, h, output);
        }
        match from {
            Format::Svg => {
                let (rgba, w, h) = rasterize_svg(input)?;
                ctl.report(0.5);
                let image = cgimage_from_rgba(&rgba, w, h)?;
                encode_with_destination(None, Some(&image), None, to, output)
            }
            Format::Webp => {
                let (mut rgba, w, h) = decode_webp(input)?;
                unpremultiply(&mut rgba);
                let image = cgimage_from_rgba(&rgba, w, h)?;
                encode_with_destination(None, Some(&image), None, to, output)
            }
            _ => convert_imageio(input, to, output, ctl),
        }
    }
}

#[cfg(test)]
mod tests {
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

    fn png_with_alpha(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        let mut image = image::RgbaImage::new(40, 20);
        for (x, _, pixel) in image.enumerate_pixels_mut() {
            *pixel = if x < 20 {
                image::Rgba([200, 10, 10, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            };
        }
        image.save(&path).unwrap();
        path
    }

    fn jpeg(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
        let path = dir.join(name);
        let image = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        image.save(&path).unwrap();
        path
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
        let decoded = image::open(&out).unwrap().to_rgb8();
        assert_eq!((decoded.width(), decoded.height()), (40, 20));
        let transparent_pixel = decoded.get_pixel(30, 10);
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
        let decoded = image::open(&png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (64, 32));
        if decodes.contains(&Format::Heic) && encodes.contains(&Format::Heic) {
            let heic = dir.path().join("out.heic");
            b.convert(&input, Format::Jpeg, Format::Heic, &heic, &ctl())
                .unwrap();
            let back = dir.path().join("back.png");
            b.convert(&heic, Format::Heic, Format::Png, &back, &ctl())
                .unwrap();
            let decoded = image::open(&back).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (64, 32));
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
        let decoded = image::open(&out).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (20, 40));
    }

    #[test]
    fn webp_both_directions() {
        let dir = tempfile::tempdir().unwrap();
        let input = jpeg(dir.path(), "in.jpg", 48, 24);
        let b = backend();
        let webp = dir.path().join("out.webp");
        b.convert(&input, Format::Jpeg, Format::Webp, &webp, &ctl())
            .unwrap();
        let decoded = image::load_from_memory_with_format(
            &std::fs::read(&webp).unwrap(),
            image::ImageFormat::WebP,
        )
        .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (48, 24));
        let back = dir.path().join("back.png");
        b.convert(&webp, Format::Webp, Format::Png, &back, &ctl())
            .unwrap();
        let decoded = image::open(&back).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (48, 24));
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
        let decoded = image::open(&out).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2048, 1024));
        let pixel = decoded.to_rgba8().get_pixel(1024, 512).0;
        assert_eq!([pixel[0], pixel[1], pixel[2]], [0x33, 0x66, 0x99]);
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
        let decoded = image::load_from_memory_with_format(
            &std::fs::read(&out).unwrap(),
            image::ImageFormat::WebP,
        )
        .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (20, 40));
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
        let img = image::RgbImage::from_fn(4000, 3000, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 251) as u8, ((x * y) % 251) as u8])
        });
        img.save(&input).unwrap();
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
        let decoded = image::open(&out).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (3000, 4000));
    }
}
