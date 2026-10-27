//! Compress for every image format. Lossy formats are re-encoded at a lower
//! quality; PNG (and ICO entries) are reduced to a 256-colour palette with
//! dithering, GIF frames to a smaller palette, TIFF is LZW-packed, BMP
//! becomes PNG, SVG becomes SVGZ, and RAW/PSD/JXL get a HEIC copy. The
//! result must still be meaningfully smaller (see `ensure_smaller`).

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use objc2_core_foundation::{CFMutableDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::CGImage;
use objc2_image_io::{
    CGImageDestination, CGImageSource, kCGImagePropertyTIFFCompression,
    kCGImagePropertyTIFFDictionary,
};

use crate::backend::{Control, Error};
use crate::edit::{ImageEdit, edit_image, ensure_smaller};
use crate::engine::Engine;
use crate::format::Format;
use crate::image::{
    as_cftype, cf_url, cgimage_from_rgba, encode_with_quality, image_properties, immutable,
    oriented_image, rgba_from_cgimage, validated_source,
};

/// Quality of the HEIC copy made for RAW, PSD and JPEG XL.
const HEIC_QUALITY: f32 = 0.75;
/// Palette size for GIF frames: small enough for LZW to pay off, large
/// enough for photos and gradients to survive without dithering.
const GIF_COLORS: usize = 96;
/// Strength of the Floyd-Steinberg error diffusion (1.0 = full).
const DITHER: f32 = 0.8;

/// Whether Compress is offered for `format` on this machine.
pub(crate) fn can_compress(engine: &Engine, format: Format) -> bool {
    match format {
        Format::Jpeg | Format::Heic | Format::Webp | Format::Avif | Format::Tiff => {
            engine.can_convert(format, format)
        }
        Format::Png | Format::Bmp | Format::Gif | Format::Ico => {
            engine.can_convert(format, Format::Png)
        }
        Format::Svg => true,
        Format::Raw | Format::Psd | Format::Jxl => engine.can_convert(format, Format::Heic),
        _ => false,
    }
}

/// Extension of the compressed copy when it is not the input's own.
pub(crate) fn output_extension(format: Format) -> Option<&'static str> {
    match format {
        Format::Bmp => Some("png"),
        Format::Svg => Some("svgz"),
        Format::Raw | Format::Psd | Format::Jxl => Some("heic"),
        _ => None,
    }
}

pub(crate) fn compress_image(
    input: &Path,
    format: Format,
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    match format {
        Format::Jpeg | Format::Heic | Format::Webp | Format::Avif => {
            return edit_image(input, format, ImageEdit::Compress, output, ctl);
        }
        Format::Png => palette_png(input, output, ctl)?,
        Format::Bmp => lossless_png(input, output)?,
        Format::Gif => gif(input, output, ctl)?,
        Format::Ico => ico(input, output, ctl)?,
        Format::Tiff => tiff_lzw(input, output)?,
        Format::Svg => svgz(input, output)?,
        Format::Raw | Format::Psd | Format::Jxl => heic_copy(input, output)?,
        _ => return Err(Error::Unsupported),
    }
    ensure_smaller(input, output)
}

/// Upright straight RGBA of every image in the file (all ICO sizes, all GIF
/// frames), each with its ImageIO properties.
fn frames(input: &Path) -> Result<(CFRetained<CGImageSource>, Vec<CFRetained<CGImage>>), Error> {
    let (source, first) = validated_source(input)?;
    let mut images = vec![oriented_image(&source, &first)?];
    for index in 1..unsafe { source.count() } {
        let image = unsafe { source.image_at_index(index, None) }
            .ok_or_else(|| Error::Decode("could not decode image".into()))?;
        images.push(image);
    }
    Ok((source, images))
}

fn palette_png(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    let (source, image) = validated_source(input)?;
    let image = oriented_image(&source, &image)?;
    let (rgba, width, height) = rgba_from_cgimage(&image)?;
    ctl.report(0.3);
    let (palette, indices) = quantize(&rgba, width as usize, 256, true);
    if ctl.is_cancelled() {
        return Err(Error::Cancelled);
    }
    ctl.report(0.7);
    let png = indexed_png(width, height, &palette, &indices)?;
    std::fs::write(output, png).map_err(Error::Io)
}

fn lossless_png(input: &Path, output: &Path) -> Result<(), Error> {
    let (source, image) = validated_source(input)?;
    let image = oriented_image(&source, &image)?;
    encode_with_quality(None, Some(&image), None, Format::Png, output, None)
}

fn gif(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    let (source, images) = frames(input)?;
    let url = cf_url(output)?;
    let uti = CFString::from_str("com.compuserve.gif");
    let destination = unsafe { CGImageDestination::with_url(&url, &uti, images.len(), None) }
        .ok_or_else(|| Error::Encode("CGImageDestinationCreate failed".into()))?;
    unsafe { destination.set_properties(source.properties(None).as_deref()) };
    for (index, image) in images.iter().enumerate() {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let (rgba, width, _) = rgba_from_cgimage(image)?;
        // no dithering: noise defeats GIF's LZW
        let (palette, indices) = quantize(&rgba, width as usize, GIF_COLORS, false);
        let mut pixels = Vec::with_capacity(rgba.len());
        for &index in &indices {
            let [r, g, b, a] = palette[index as usize];
            // GIF alpha is on/off; premultiplied for CGImage
            pixels.extend_from_slice(&if a >= 128 {
                [r, g, b, 255]
            } else {
                [0, 0, 0, 0]
            });
        }
        let frame = cgimage_from_rgba(&pixels, width, CGImage::height(Some(image)) as u32)?;
        let properties = unsafe { source.properties_at_index(index, None) };
        unsafe { destination.add_image(&frame, properties.as_deref()) };
        ctl.report((index + 1) as f32 / images.len() as f32 * 0.9);
    }
    if !unsafe { destination.finalize() } {
        return Err(Error::Encode("could not write GIF".into()));
    }
    Ok(())
}

/// Every icon size re-stored as a palette PNG (the ICO format allows PNG
/// entries up to 256 px; larger ones are dropped).
fn ico(input: &Path, output: &Path, ctl: &Control) -> Result<(), Error> {
    let (_, images) = frames(input)?;
    let mut entries = Vec::new();
    for image in &images {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let (rgba, width, height) = rgba_from_cgimage(image)?;
        if width > 256 || height > 256 {
            continue;
        }
        let (palette, indices) = quantize(&rgba, width as usize, 256, true);
        entries.push((
            width,
            height,
            indexed_png(width, height, &palette, &indices)?,
        ));
    }
    if entries.is_empty() {
        return Err(Error::Backend("no icon sizes up to 256 px".into()));
    }
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * entries.len();
    for (width, height, png) in &entries {
        // 0 means 256
        ico.extend_from_slice(&[*width as u8, *height as u8, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    for (_, _, png) in &entries {
        ico.extend_from_slice(png);
    }
    std::fs::write(output, ico).map_err(Error::Io)
}

/// Lossless: every page re-written with LZW compression.
fn tiff_lzw(input: &Path, output: &Path) -> Result<(), Error> {
    let (source, _) = validated_source(input)?;
    let count = unsafe { source.count() };
    let url = cf_url(output)?;
    let uti = CFString::from_str("public.tiff");
    let destination = unsafe { CGImageDestination::with_url(&url, &uti, count, None) }
        .ok_or_else(|| Error::Encode("CGImageDestinationCreate failed".into()))?;
    let tiff = CFMutableDictionary::<CFString, CFType>::with_capacity(1);
    let lzw = CFNumber::new_i32(5);
    let properties = CFMutableDictionary::<CFString, CFType>::with_capacity(1);
    unsafe {
        tiff.add(kCGImagePropertyTIFFCompression, as_cftype(&*lzw));
        properties.add(kCGImagePropertyTIFFDictionary, as_cftype(&*tiff));
        for index in 0..count {
            destination.add_image_from_source(&source, index, Some(immutable(&properties)));
        }
        if !destination.finalize() {
            return Err(Error::Encode("could not write TIFF".into()));
        }
    }
    Ok(())
}

fn svgz(input: &Path, output: &Path) -> Result<(), Error> {
    let svg = std::fs::read(input).map_err(Error::Io)?;
    let file = std::fs::File::create(output).map_err(Error::Io)?;
    let mut gzip = flate2::write::GzEncoder::new(file, Compression::best());
    gzip.write_all(&svg).map_err(Error::Io)?;
    gzip.finish().map_err(Error::Io)?;
    Ok(())
}

/// Flattened, upright HEIC with the original metadata.
fn heic_copy(input: &Path, output: &Path) -> Result<(), Error> {
    let (source, image) = validated_source(input)?;
    let image = oriented_image(&source, &image)?;
    let properties = image_properties(&source, true);
    encode_with_quality(
        None,
        Some(&image),
        properties.as_deref(),
        Format::Heic,
        output,
        Some(HEIC_QUALITY),
    )
}

/// Median-cut palette of at most `max` colours for straight RGBA pixels,
/// plus each pixel's palette index. Exact when the image already has no more
/// than `max` colours.
fn quantize(rgba: &[u8], width: usize, max: usize, dither: bool) -> (Vec<[u8; 4]>, Vec<u8>) {
    let pixels: Vec<[u8; 4]> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| {
            // fully transparent pixels are all one colour
            if p[3] == 0 {
                [0, 0, 0, 0]
            } else {
                [p[0], p[1], p[2], p[3]]
            }
        })
        .collect();
    if let Some(palette) = exact_palette(&pixels, max) {
        let lookup: HashMap<[u8; 4], u8> = palette
            .iter()
            .enumerate()
            .map(|(index, color)| (*color, index as u8))
            .collect();
        let indices = pixels.iter().map(|p| lookup[p]).collect();
        return (palette, indices);
    }
    let palette = median_cut(&pixels, max);
    let indices = remap(&pixels, width, &palette, dither);
    (palette, indices)
}

fn exact_palette(pixels: &[[u8; 4]], max: usize) -> Option<Vec<[u8; 4]>> {
    let mut seen = std::collections::HashSet::new();
    for pixel in pixels {
        if seen.insert(*pixel) && seen.len() > max {
            return None;
        }
    }
    let mut palette: Vec<[u8; 4]> = seen.into_iter().collect();
    palette.sort_by_key(order);
    Some(palette)
}

/// Palette order: translucent entries first (short tRNS), then by luma so
/// that neighbouring indices look alike (helps the row filters).
fn order(color: &[u8; 4]) -> (u8, u32) {
    (
        color[3],
        color[0] as u32 * 2 + color[1] as u32 * 5 + color[2] as u32,
    )
}

/// Histogram bucket: 5 bits per colour channel, 4 for alpha.
fn bucket(p: [u8; 4]) -> u32 {
    (p[0] as u32 >> 3) << 14 | (p[1] as u32 >> 3) << 9 | (p[2] as u32 >> 3) << 4 | p[3] as u32 >> 4
}

struct Bin {
    count: u64,
    sum: [u64; 4],
    lo: [u8; 4],
    hi: [u8; 4],
}

fn median_cut(pixels: &[[u8; 4]], max: usize) -> Vec<[u8; 4]> {
    let mut bins: HashMap<u32, Bin> = HashMap::new();
    for p in pixels {
        let bin = bins.entry(bucket(*p)).or_insert(Bin {
            count: 0,
            sum: [0; 4],
            lo: *p,
            hi: *p,
        });
        bin.count += 1;
        #[allow(clippy::needless_range_loop)] // four parallel arrays
        for c in 0..4 {
            bin.sum[c] += p[c] as u64;
            bin.lo[c] = bin.lo[c].min(p[c]);
            bin.hi[c] = bin.hi[c].max(p[c]);
        }
    }
    let bins: Vec<Bin> = bins.into_values().collect();
    let mean = |bin: &Bin| -> [u8; 4] { std::array::from_fn(|c| (bin.sum[c] / bin.count) as u8) };
    let mut boxes: Vec<Vec<usize>> = vec![(0..bins.len()).collect()];
    while boxes.len() < max {
        // split the box with the most pixel-weighted spread
        let extent = |members: &[usize]| -> (u64, usize) {
            let mut lo = [255u8; 4];
            let mut hi = [0u8; 4];
            let mut count = 0;
            for &m in members {
                count += bins[m].count;
                for c in 0..4 {
                    lo[c] = lo[c].min(bins[m].lo[c]);
                    hi[c] = hi[c].max(bins[m].hi[c]);
                }
            }
            let (channel, range) = (0..4)
                .map(|c| (c, hi[c] - lo[c]))
                .max_by_key(|(_, range)| *range)
                .unwrap_or((0, 0));
            (count * range as u64, channel)
        };
        let Some((index, (score, channel))) = boxes
            .iter()
            .enumerate()
            .filter(|(_, members)| members.len() > 1)
            .map(|(index, members)| (index, extent(members)))
            .max_by_key(|(_, (score, _))| *score)
        else {
            break;
        };
        if score == 0 {
            break;
        }
        let mut members = boxes.swap_remove(index);
        members.sort_by_key(|&m| mean(&bins[m])[channel]);
        let total: u64 = members.iter().map(|&m| bins[m].count).sum();
        let mut running = 0;
        let split = members
            .iter()
            .position(|&m| {
                running += bins[m].count;
                running * 2 >= total
            })
            .map_or(1, |at| (at + 1).clamp(1, members.len() - 1));
        let upper = members.split_off(split);
        boxes.push(members);
        boxes.push(upper);
    }
    let mut palette: Vec<[u8; 4]> = boxes
        .iter()
        .map(|members| {
            let mut count = 0;
            let mut sum = [0u64; 4];
            for &m in members {
                count += bins[m].count;
                for (total, part) in sum.iter_mut().zip(bins[m].sum) {
                    *total += part;
                }
            }
            std::array::from_fn(|c| (sum[c] / count.max(1)) as u8)
        })
        .collect();
    palette.sort_by_key(order);
    palette.dedup();
    palette
}

fn nearest(palette: &[[u8; 4]], color: [i32; 4]) -> u8 {
    let mut best = (u32::MAX, 0);
    for (index, p) in palette.iter().enumerate() {
        let d = |c: usize| (p[c] as i32 - color[c]).pow(2) as u32;
        // alpha errors show more than colour errors
        let distance = d(0) * 2 + d(1) * 3 + d(2) + d(3) * 4;
        if distance < best.0 {
            best = (distance, index);
        }
    }
    best.1 as u8
}

/// Palette index per pixel, with Floyd-Steinberg error diffusion on colour.
fn remap(pixels: &[[u8; 4]], width: usize, palette: &[[u8; 4]], dither: bool) -> Vec<u8> {
    let mut cache: HashMap<u32, u8> = HashMap::new();
    let mut lookup = |color: [i32; 4]| -> u8 {
        let clamped = color.map(|c| c.clamp(0, 255) as u8);
        let key = (clamped[0] as u32 >> 2) << 18
            | (clamped[1] as u32 >> 2) << 12
            | (clamped[2] as u32 >> 2) << 6
            | clamped[3] as u32 >> 2;
        *cache
            .entry(key)
            .or_insert_with(|| nearest(palette, clamped.map(i32::from)))
    };
    let mut indices = Vec::with_capacity(pixels.len());
    let mut error_here = vec![[0f32; 3]; width + 2];
    let mut error_next = vec![[0f32; 3]; width + 2];
    for row in pixels.chunks(width) {
        for (x, p) in row.iter().enumerate() {
            let mut color = p.map(i32::from);
            if dither && p[3] > 0 {
                for c in 0..3 {
                    color[c] += error_here[x + 1][c].round() as i32;
                }
            }
            let index = lookup(color);
            indices.push(index);
            if dither && p[3] > 0 {
                let chosen = palette[index as usize];
                for c in 0..3 {
                    let error = (color[c].clamp(0, 255) - chosen[c] as i32) as f32 * DITHER;
                    error_here[x + 2][c] += error * 7.0 / 16.0;
                    error_next[x][c] += error * 3.0 / 16.0;
                    error_next[x + 1][c] += error * 5.0 / 16.0;
                    error_next[x + 2][c] += error / 16.0;
                }
            }
        }
        std::mem::swap(&mut error_here, &mut error_next);
        error_next.iter_mut().for_each(|e| *e = [0.0; 3]);
    }
    indices
}

/// Indexed-colour PNG (PLTE + tRNS), packed to the smallest bit depth.
fn indexed_png(
    width: u32,
    height: u32,
    palette: &[[u8; 4]],
    indices: &[u8],
) -> Result<Vec<u8>, Error> {
    let depth: u8 = match palette.len() {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    };
    let per_byte = 8 / depth as usize;
    let rows: Vec<Vec<u8>> = indices
        .chunks(width as usize)
        .map(|row| {
            row.chunks(per_byte)
                .map(|chunk| {
                    chunk.iter().enumerate().fold(0u8, |byte, (i, &index)| {
                        byte | index << (8 - depth as usize * (i + 1))
                    })
                })
                .collect()
        })
        .collect();
    // unfiltered usually wins for palettes; per-row filters win on smooth
    // gradients: keep the smaller
    let plain = deflate(&filter_rows(&rows, false))?;
    let filtered = deflate(&filter_rows(&rows, true))?;
    let data = if filtered.len() < plain.len() {
        filtered
    } else {
        plain
    };

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::with_capacity(13);
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    header.extend_from_slice(&[depth, 3, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"sRGB", &[0]);
    let plte: Vec<u8> = palette.iter().flat_map(|c| [c[0], c[1], c[2]]).collect();
    chunk(&mut png, b"PLTE", &plte);
    // palette is sorted by alpha, so the translucent entries come first
    let alphas: Vec<u8> = palette.iter().map(|c| c[3]).collect();
    if let Some(last) = alphas.iter().rposition(|&a| a < 255) {
        chunk(&mut png, b"tRNS", &alphas[..=last]);
    }
    chunk(&mut png, b"IDAT", &data);
    chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

fn deflate(raw: &[u8]) -> Result<Vec<u8>, Error> {
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), Compression::best());
    zlib.write_all(raw).map_err(Error::Io)?;
    zlib.finish().map_err(Error::Io)
}

/// PNG scanlines, each led by its filter byte: all "none", or per row the
/// filter with the smallest sum of absolute residuals (libpng's heuristic).
fn filter_rows(rows: &[Vec<u8>], adaptive: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.iter().map(|row| row.len() + 1).sum());
    let empty = vec![0u8; rows.first().map_or(0, Vec::len)];
    for (y, row) in rows.iter().enumerate() {
        let above = if y == 0 { &empty } else { &rows[y - 1] };
        let candidates: Vec<(u8, Vec<u8>)> = if adaptive { (0..5).collect() } else { vec![0] }
            .into_iter()
            .map(|kind| {
                let filtered = row
                    .iter()
                    .enumerate()
                    .map(|(x, &value)| {
                        let left = if x == 0 { 0 } else { row[x - 1] };
                        let up = above[x];
                        let corner = if x == 0 { 0 } else { above[x - 1] };
                        let predicted = match kind {
                            0 => 0,
                            1 => left,
                            2 => up,
                            3 => ((left as u16 + up as u16) / 2) as u8,
                            _ => paeth(left, up, corner),
                        };
                        value.wrapping_sub(predicted)
                    })
                    .collect();
                (kind, filtered)
            })
            .collect();
        let (kind, best) = candidates
            .into_iter()
            .min_by_key(|(_, bytes)| {
                bytes
                    .iter()
                    .map(|&b| (b as i8).unsigned_abs() as u64)
                    .sum::<u64>()
            })
            .unwrap_or_default();
        out.push(kind);
        out.extend_from_slice(&best);
    }
    out
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let estimate = left as i16 + up as i16 - corner as i16;
    let (dl, du, dc) = (
        (estimate - left as i16).abs(),
        (estimate - up as i16).abs(),
        (estimate - corner as i16).abs(),
    );
    if dl <= du && dl <= dc {
        left
    } else if du <= dc {
        up
    } else {
        corner
    }
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(data);
    png.extend_from_slice(&crc.sum().to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::tests::{ctl, decode, write_image};

    /// Photo-like: smooth gradients plus sensor-style noise.
    fn photo(dir: &Path, name: &str, format: Format) -> std::path::PathBuf {
        write_image(dir.join(name), (300, 200), format, |x, y| {
            let noise = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)) % 13;
            [
                (x * 200 / 300 + noise) as u8,
                (y * 200 / 200 + noise) as u8,
                ((x + y) / 4 + noise) as u8,
                255,
            ]
        })
    }

    #[test]
    fn png_becomes_a_smaller_palette_png() {
        let dir = tempfile::tempdir().unwrap();
        let input = photo(dir.path(), "in.png", Format::Png);
        let output = dir.path().join("out.png");
        compress_image(&input, Format::Png, &output, &ctl()).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        assert_eq!(bytes[25], 3, "indexed colour");
        let (rgba, w, h) = decode(&output);
        assert_eq!((w, h), (300, 200));
        let (original, _, _) = decode(&input);
        let error: u64 = rgba
            .iter()
            .zip(&original)
            .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs() as u64)
            .sum();
        assert!(
            error / (rgba.len() as u64) < 8,
            "mean error {}",
            error / rgba.len() as u64
        );
    }

    #[test]
    fn few_colours_are_kept_exactly_with_alpha() {
        let pixels: Vec<u8> = (0..64)
            .flat_map(|i| match i % 3 {
                0 => [255, 0, 0, 255],
                1 => [0, 0, 255, 128],
                _ => [9, 9, 9, 0],
            })
            .collect();
        let (palette, indices) = quantize(&pixels, 8, 256, true);
        assert_eq!(palette.len(), 3);
        let back: Vec<u8> = indices.iter().flat_map(|&i| palette[i as usize]).collect();
        let expected: Vec<u8> = pixels
            .chunks(4)
            .flat_map(|p| {
                if p[3] == 0 {
                    [0, 0, 0, 0]
                } else {
                    [p[0], p[1], p[2], p[3]]
                }
            })
            .collect();
        assert_eq!(back, expected);
        let png = indexed_png(8, 8, &palette, &indices).unwrap();
        assert_eq!(png[24], 2, "3 colours pack into 2 bits");
    }

    #[test]
    fn bmp_tiff_svg_and_ico_shrink() {
        let dir = tempfile::tempdir().unwrap();
        for (format, name, ext) in [
            (Format::Bmp, "in.bmp", "png"),
            (Format::Tiff, "in.tiff", "tiff"),
            (Format::Ico, "in.ico", "ico"),
        ] {
            let input = write_image(dir.path().join(name), (64, 64), format, |x, y| {
                [(x * 4) as u8, (y * 4) as u8, 90, 255]
            });
            let output = dir.path().join(format!("out.{ext}"));
            compress_image(&input, format, &output, &ctl()).unwrap();
            let (_, w, h) = decode(&output);
            assert_eq!((w, h), (64, 64), "{format:?}");
        }
        let svg = dir.path().join("in.svg");
        let body = "<svg xmlns=\"http://www.w3.org/2000/svg\">".to_string()
            + &"<rect width=\"10\" height=\"10\" fill=\"#38c\"/>".repeat(50)
            + "</svg>";
        std::fs::write(&svg, &body).unwrap();
        let svgz = dir.path().join("out.svgz");
        compress_image(&svg, Format::Svg, &svgz, &ctl()).unwrap();
        let mut back = String::new();
        std::io::Read::read_to_string(
            &mut flate2::read::GzDecoder::new(std::fs::File::open(&svgz).unwrap()),
            &mut back,
        )
        .unwrap();
        assert_eq!(back, body);
    }

    #[test]
    fn animated_gif_keeps_its_frames() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in.gif");
        let url = cf_url(&input).unwrap();
        let uti = CFString::from_str("com.compuserve.gif");
        let destination = unsafe { CGImageDestination::with_url(&url, &uti, 3, None) }.unwrap();
        for frame in 0..3u32 {
            let pixels: Vec<u8> = (0..200 * 200)
                .flat_map(|i| [(i % 200 + frame * 40) as u8, (i / 200) as u8, 60, 255])
                .collect();
            let image = cgimage_from_rgba(&pixels, 200, 200).unwrap();
            unsafe { destination.add_image(&image, None) };
        }
        assert!(unsafe { destination.finalize() });
        let output = dir.path().join("out.gif");
        compress_image(&input, Format::Gif, &output, &ctl()).unwrap();
        let (source, _) = validated_source(&output).unwrap();
        assert_eq!(unsafe { source.count() }, 3);
    }

    #[test]
    fn photo_formats_are_all_offered() {
        let engine = Engine::new();
        for format in [
            Format::Jpeg,
            Format::Png,
            Format::Heic,
            Format::Webp,
            Format::Avif,
            Format::Tiff,
            Format::Bmp,
            Format::Gif,
            Format::Ico,
            Format::Svg,
            Format::Psd,
        ] {
            assert!(can_compress(&engine, format), "{format:?}");
        }
    }
}
