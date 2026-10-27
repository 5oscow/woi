//! Tools wheel: one-step edits that keep a file's format (compress, rotate,
//! cut out, mute, …) plus a few that combine several files into one (merge
//! PDFs, zip) or unpack one (extract). Outputs land beside the first input
//! with a descriptive suffix and the engine's no-clobber naming.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use crate::archive::{BSDTAR, ensure_safe, unix_to_zip_time, zip_options};
use crate::backend::{Control, Error};
use crate::edit::{ImageEdit, edit_image, remove_background};
use crate::engine::{Engine, JobHandle, finalize_dir, link_unique, output_stem, remove_path};
use crate::format::{Category, Format, detect, format_from_name};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    MergePdfs,
    CombineToPdf,
    RemoveBackground,
    Compress,
    HalfSize,
    RotateRight,
    FlipHorizontal,
    StripMetadata,
    SplitPages,
    Mute,
    Extract,
    Zip,
}

impl Tool {
    /// Every tool, in wheel order.
    pub const ALL: [Tool; 12] = [
        Tool::MergePdfs,
        Tool::CombineToPdf,
        Tool::RemoveBackground,
        Tool::Compress,
        Tool::HalfSize,
        Tool::RotateRight,
        Tool::FlipHorizontal,
        Tool::StripMetadata,
        Tool::SplitPages,
        Tool::Mute,
        Tool::Extract,
        Tool::Zip,
    ];

    /// Short wheel-slice label.
    pub fn label(self) -> &'static str {
        match self {
            Tool::MergePdfs => "Merge",
            Tool::CombineToPdf => "Make PDF",
            Tool::RemoveBackground => "Cutout",
            Tool::Compress => "Compress",
            Tool::HalfSize => "Half Size",
            Tool::RotateRight => "Rotate",
            Tool::FlipHorizontal => "Flip",
            Tool::StripMetadata => "Clean",
            Tool::SplitPages => "Split",
            Tool::Mute => "Mute",
            Tool::Extract => "Extract",
            Tool::Zip => "Zip",
        }
    }

    /// Hub line describing what the tool does.
    pub fn description(self) -> &'static str {
        match self {
            Tool::MergePdfs => "Merge into one PDF",
            Tool::CombineToPdf => "Combine into one PDF",
            Tool::RemoveBackground => "Remove background",
            Tool::Compress => "Make the file smaller",
            Tool::HalfSize => "Resize to 50%",
            Tool::RotateRight => "Rotate 90° right",
            Tool::FlipHorizontal => "Flip horizontally",
            Tool::StripMetadata => "Remove location & metadata",
            Tool::SplitPages => "One PDF per page",
            Tool::Mute => "Remove audio",
            Tool::Extract => "Extract here",
            Tool::Zip => "Compress to ZIP",
        }
    }

    /// Present participle for progress ("Compressing photo.jpg").
    pub fn progress(self) -> &'static str {
        match self {
            Tool::MergePdfs => "Merging",
            Tool::CombineToPdf => "Combining",
            Tool::RemoveBackground => "Cutting out",
            Tool::Compress => "Compressing",
            Tool::HalfSize => "Resizing",
            Tool::RotateRight => "Rotating",
            Tool::FlipHorizontal => "Flipping",
            Tool::StripMetadata => "Cleaning",
            Tool::SplitPages => "Splitting",
            Tool::Mute => "Muting",
            Tool::Extract => "Extracting",
            Tool::Zip => "Zipping",
        }
    }

    /// Past tense for results ("Compressed 3 files").
    pub fn past(self) -> &'static str {
        match self {
            Tool::MergePdfs => "Merged",
            Tool::CombineToPdf => "Combined",
            Tool::RemoveBackground => "Cut out",
            Tool::Compress => "Compressed",
            Tool::HalfSize => "Resized",
            Tool::RotateRight => "Rotated",
            Tool::FlipHorizontal => "Flipped",
            Tool::StripMetadata => "Cleaned",
            Tool::SplitPages => "Split",
            Tool::Mute => "Muted",
            Tool::Extract => "Extracted",
            Tool::Zip => "Zipped",
        }
    }

    /// Base verb for failures ("Couldn't compress photo.jpg").
    pub fn verb(self) -> &'static str {
        match self {
            Tool::MergePdfs => "merge",
            Tool::CombineToPdf => "combine",
            Tool::RemoveBackground => "cut out",
            Tool::Compress => "compress",
            Tool::HalfSize => "resize",
            Tool::RotateRight => "rotate",
            Tool::FlipHorizontal => "flip",
            Tool::StripMetadata => "clean",
            Tool::SplitPages => "split",
            Tool::Mute => "mute",
            Tool::Extract => "extract",
            Tool::Zip => "zip",
        }
    }

    /// Whether all dragged files go into one job with one output; other
    /// tools run once per file.
    pub fn combines(self) -> bool {
        matches!(self, Tool::MergePdfs | Tool::CombineToPdf | Tool::Zip)
    }
}

/// A tool run: `inputs` holds every file for a combining tool, else one.
#[derive(Clone, Debug)]
pub struct ToolJob {
    pub tool: Tool,
    pub inputs: Vec<PathBuf>,
    /// Destination directory; defaults to the first input's parent.
    pub output_dir: Option<PathBuf>,
}

fn ffmpeg() -> Option<&'static Path> {
    static FFMPEG: OnceLock<Option<PathBuf>> = OnceLock::new();
    FFMPEG
        .get_or_init(|| crate::media::find_tool("ffmpeg"))
        .as_deref()
}

/// Folders and unknown files can still be zipped.
fn kind(path: &Path) -> Option<Format> {
    if path.is_dir() {
        return None;
    }
    format_from_name(path).or_else(|| detect(path))
}

/// Image formats the edit tools can write back in place.
fn editable(engine: &Engine, format: Format) -> bool {
    format.category() == Category::Image
        && !matches!(
            format,
            Format::Svg | Format::Gif | Format::Ico | Format::Raw | Format::Psd
        )
        && engine.can_convert(format, format)
}

fn decodable_image(engine: &Engine, format: Format) -> bool {
    format.category() == Category::Image
        && format != Format::Svg
        && engine.can_convert(format, Format::Png)
}

impl Engine {
    /// Tools offered for `files`, in wheel order: the per-file tools every
    /// file supports, plus combining tools when the whole set qualifies.
    pub fn tools_for(&self, files: &[PathBuf]) -> Vec<Tool> {
        let kinds: Vec<Option<Format>> = files.iter().map(|file| kind(file)).collect();
        let Some(first) = kinds.first() else {
            return Vec::new();
        };
        let mut tools = self.file_tools(*first);
        for kind in &kinds[1..] {
            let others = self.file_tools(*kind);
            tools.retain(|tool| others.contains(tool));
        }
        if kinds.len() > 1 {
            if kinds.iter().all(|kind| *kind == Some(Format::Pdf)) {
                tools.push(Tool::MergePdfs);
            }
            if kinds
                .iter()
                .all(|kind| kind.is_some_and(|format| decodable_image(self, format)))
            {
                tools.push(Tool::CombineToPdf);
            }
            if !tools.contains(&Tool::Zip) {
                tools.push(Tool::Zip);
            }
        }
        Tool::ALL
            .into_iter()
            .filter(|tool| tools.contains(tool))
            .collect()
    }

    fn file_tools(&self, kind: Option<Format>) -> Vec<Tool> {
        let Some(format) = kind else {
            return vec![Tool::Zip];
        };
        let mut tools = Vec::new();
        match format.category() {
            Category::Image => {
                if decodable_image(self, format) {
                    tools.push(Tool::RemoveBackground);
                }
                if crate::squeeze::can_compress(self, format) {
                    tools.push(Tool::Compress);
                }
                if editable(self, format) {
                    tools.extend([
                        Tool::HalfSize,
                        Tool::RotateRight,
                        Tool::FlipHorizontal,
                        Tool::StripMetadata,
                    ]);
                }
            }
            Category::Pdf => tools.extend([Tool::Compress, Tool::RotateRight, Tool::SplitPages]),
            Category::Video => {
                if ffmpeg().is_some() || matches!(format, Format::Mp4 | Format::Mov | Format::M4v) {
                    tools.push(Tool::Compress);
                }
                if ffmpeg().is_some() {
                    tools.push(Tool::Mute);
                }
            }
            Category::Archive => tools.push(Tool::Extract),
            _ => {}
        }
        if format != Format::Zip {
            tools.push(Tool::Zip);
        }
        tools
    }

    /// Run a tool on its own thread; same progress protocol as `spawn`.
    pub fn spawn_tool(self: &Arc<Engine>, job: ToolJob) -> JobHandle {
        self.spawn_work(move |engine, ctl| run_tool(engine, &job, ctl))
    }
}

fn run_tool(engine: &Engine, job: &ToolJob, ctl: &Control) -> Result<PathBuf, Error> {
    let first = job
        .inputs
        .first()
        .ok_or_else(|| Error::Backend("no files".into()))?;
    for input in &job.inputs {
        std::fs::symlink_metadata(input).map_err(Error::Io)?;
    }
    match job.tool {
        Tool::Zip => return zip(engine, job, ctl),
        Tool::Extract => return extract(engine, first, job.output_dir.clone(), ctl),
        _ => {}
    }
    for input in &job.inputs {
        if !std::fs::metadata(input).map_err(Error::Io)?.is_file() {
            return Err(Error::Backend("input is not a regular file".into()));
        }
    }
    let format = detect(first).ok_or(Error::Unsupported)?;
    let stem = output_stem(first);
    let ext = if format.category() == Category::Video || format == Format::Pdf {
        format.extension().to_string()
    } else {
        // keep the input's own spelling (".jpeg", ".JPG")
        first
            .extension()
            .and_then(|ext| ext.to_str())
            .map_or_else(|| format.extension().to_string(), str::to_string)
    };
    let (stem, ext) = match job.tool {
        Tool::MergePdfs => (format!("{stem} merged"), "pdf".to_string()),
        Tool::CombineToPdf => (format!("{stem} combined"), "pdf".to_string()),
        Tool::RemoveBackground => (format!("{stem} cutout"), "png".to_string()),
        Tool::Compress if format.category() == Category::Video => {
            (format!("{stem} compressed"), "mp4".to_string())
        }
        Tool::Compress => (
            format!("{stem} compressed"),
            crate::squeeze::output_extension(format).map_or(ext, str::to_string),
        ),
        Tool::HalfSize => (format!("{stem} half"), ext),
        Tool::RotateRight => (format!("{stem} rotated"), ext),
        Tool::FlipHorizontal => (format!("{stem} flipped"), ext),
        Tool::StripMetadata => (format!("{stem} clean"), ext),
        Tool::SplitPages => (format!("{stem} pages"), "pdf".to_string()),
        Tool::Mute => (format!("{stem} muted"), ext),
        Tool::Zip | Tool::Extract => unreachable!(),
    };
    let image_edit = |edit: ImageEdit, tmp: &Path| edit_image(first, format, edit, tmp, ctl);
    let (tmp, dir) = engine.write_beside(
        first,
        job.output_dir.clone(),
        &stem,
        &ext,
        ctl,
        |tmp| match (job.tool, format.category()) {
            (Tool::MergePdfs, _) => crate::pdf::merge_pdfs(&job.inputs, tmp, ctl),
            (Tool::CombineToPdf, _) => crate::pdf::images_to_pdf(&job.inputs, tmp, ctl),
            (Tool::RemoveBackground, _) => remove_background(first, tmp, ctl),
            (Tool::Compress, Category::Pdf) => crate::pdf::compress_pdf(first, tmp, ctl),
            (Tool::Compress, Category::Video) => {
                crate::media::compress_video(ffmpeg(), first, tmp, ctl)
            }
            (Tool::Compress, _) => crate::squeeze::compress_image(first, format, tmp, ctl),
            (Tool::RotateRight, Category::Pdf) => crate::pdf::rotate_pdf(first, tmp, ctl),
            (Tool::RotateRight, _) => image_edit(ImageEdit::RotateRight, tmp),
            (Tool::HalfSize, _) => image_edit(ImageEdit::HalfSize, tmp),
            (Tool::FlipHorizontal, _) => image_edit(ImageEdit::FlipHorizontal, tmp),
            (Tool::StripMetadata, _) => image_edit(ImageEdit::StripMetadata, tmp),
            (Tool::SplitPages, _) => crate::pdf::split_pdf(first, tmp, ctl),
            (Tool::Mute, _) => match ffmpeg() {
                Some(bin) => crate::media::mute_video(bin, first, format, tmp, ctl),
                None => Err(Error::Unsupported),
            },
            (Tool::Zip | Tool::Extract, _) => Err(Error::Unsupported),
        },
    )?;
    if tmp.is_dir() {
        finalize_dir(&tmp, &stem, &dir)
    } else {
        link_unique(&tmp, &stem, &ext, &dir)
    }
}

/// `name` → (stem, extension) for placing a file under its own name.
fn split_name(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

/// One item zips to `<name>.zip` (Finder's naming), several to
/// `Archive.zip`, beside the first.
fn zip(engine: &Engine, job: &ToolJob, ctl: &Control) -> Result<PathBuf, Error> {
    let first = &job.inputs[0];
    let stem = match job.inputs.as_slice() {
        [single] => single
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Archive".into()),
        _ => "Archive".to_string(),
    };
    let (tmp, dir) =
        engine.write_beside(first, job.output_dir.clone(), &stem, "zip", ctl, |tmp| {
            zip_items(&job.inputs, tmp, ctl)
        })?;
    link_unique(&tmp, &stem, "zip", &dir)
}

enum Entry {
    Dir,
    File(u64),
    Symlink(PathBuf),
}

/// Walk `path` (a file, folder or symlink) into `(source, archive name,
/// entry)` triples; `.DS_Store` files are skipped.
fn collect(
    path: &Path,
    name: String,
    entries: &mut Vec<(PathBuf, String, Entry)>,
) -> Result<(), Error> {
    let metadata = std::fs::symlink_metadata(path).map_err(Error::Io)?;
    if metadata.file_type().is_symlink() {
        let target = std::fs::read_link(path).map_err(Error::Io)?;
        entries.push((path.to_path_buf(), name, Entry::Symlink(target)));
    } else if metadata.is_dir() {
        entries.push((path.to_path_buf(), format!("{name}/"), Entry::Dir));
        let mut children: Vec<_> = std::fs::read_dir(path)
            .map_err(Error::Io)?
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .filter(|child| child != ".DS_Store")
            .collect();
        children.sort();
        for child in children {
            collect(
                &path.join(&child),
                format!("{name}/{}", child.to_string_lossy()),
                entries,
            )?;
        }
    } else if metadata.is_file() {
        entries.push((path.to_path_buf(), name, Entry::File(metadata.len())));
    }
    Ok(())
}

fn zip_items(items: &[PathBuf], output: &Path, ctl: &Control) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    let mut entries = Vec::new();
    for item in items {
        let name = item
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| Error::Backend("cannot zip a volume root".into()))?;
        collect(item, name, &mut entries)?;
    }
    let total: u64 = entries
        .iter()
        .map(|(_, _, entry)| match entry {
            Entry::File(size) => *size,
            _ => 0,
        })
        .sum::<u64>()
        .max(1);
    let file = File::create(output).map_err(Error::Io)?;
    let mut writer = zip::ZipWriter::new(BufWriter::new(file));
    let mut done = 0u64;
    let mut buffer = vec![0u8; 256 * 1024];
    for (path, name, entry) in &entries {
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let metadata = std::fs::symlink_metadata(path).map_err(Error::Io)?;
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|since| unix_to_zip_time(since.as_secs()));
        let mode = metadata.permissions().mode() & 0o7777;
        let options = zip_options(Some(mode), mtime);
        let zip_error = |error: zip::result::ZipError| Error::Encode(error.to_string());
        match entry {
            Entry::Dir => writer.add_directory(name, options).map_err(zip_error)?,
            Entry::Symlink(target) => writer
                .add_symlink(name, target.to_string_lossy(), options)
                .map_err(zip_error)?,
            Entry::File(size) => {
                let options = options.large_file(*size >= u32::MAX as u64);
                writer.start_file(name, options).map_err(zip_error)?;
                let mut source = File::open(path).map_err(Error::Io)?;
                loop {
                    let read = source.read(&mut buffer).map_err(Error::Io)?;
                    if read == 0 {
                        break;
                    }
                    writer.write_all(&buffer[..read]).map_err(Error::Io)?;
                    done += read as u64;
                    ctl.report(done as f32 / total as f32 * 0.98);
                    if ctl.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                }
            }
        }
    }
    writer
        .finish()
        .map_err(|error| Error::Encode(error.to_string()))?
        .flush()
        .map_err(Error::Io)
}

/// Unpack into a folder named after the archive; an archive holding a
/// single top-level item yields that item directly (no double nesting).
fn extract(
    engine: &Engine,
    input: &Path,
    output_dir: Option<PathBuf>,
    ctl: &Control,
) -> Result<PathBuf, Error> {
    if !std::fs::metadata(input).map_err(Error::Io)?.is_file() {
        return Err(Error::Backend("input is not a regular file".into()));
    }
    let stem = output_stem(input);
    let (tmp, dir) = engine.write_beside(input, output_dir, &stem, "dir", ctl, |tmp| {
        let mut names = String::new();
        crate::process::run(Command::new(BSDTAR).arg("-tf").arg(input), ctl, |name| {
            names.push_str(name);
            names.push('\n');
        })
        .map_err(|error| match error {
            Error::Backend(reason) => Error::Decode(reason),
            other => other,
        })?;
        for name in names.lines() {
            ensure_safe(Path::new(name))?;
        }
        ctl.report(0.2);
        std::fs::create_dir(tmp).map_err(Error::Io)?;
        crate::process::run(
            Command::new(BSDTAR)
                .args(["-x", "--exclude", "__MACOSX", "--exclude", "._*", "-f"])
                .arg(input)
                .arg("-C")
                .arg(tmp),
            ctl,
            |_| {},
        )?;
        ctl.report(0.95);
        Ok(())
    })?;
    let top: Vec<PathBuf> = std::fs::read_dir(&tmp)
        .map_err(Error::Io)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name() != ".DS_Store")
        .map(|entry| entry.path())
        .collect();
    match top.as_slice() {
        [] => {
            remove_path(&tmp);
            Err(Error::Backend("the archive is empty".into()))
        }
        [only] => {
            let name = only
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| stem.clone());
            let placed = if only.is_dir() {
                finalize_dir(only, &name, &dir)
            } else {
                let (item_stem, item_ext) = split_name(&name);
                link_unique(only, item_stem, item_ext, &dir)
            };
            remove_path(&tmp);
            placed
        }
        _ => finalize_dir(&tmp, &stem, &dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Progress;
    use crate::image::tests::{decode, jpeg, write_image};

    fn run(engine: &Arc<Engine>, tool: Tool, inputs: &[PathBuf]) -> Result<PathBuf, String> {
        let handle = engine.spawn_tool(ToolJob {
            tool,
            inputs: inputs.to_vec(),
            output_dir: None,
        });
        while let Ok(update) = handle.progress.recv_blocking() {
            match update {
                Progress::Fraction(_) => {}
                Progress::Done(path) => return Ok(path),
                Progress::Failed(reason) => return Err(reason),
                Progress::Cancelled => return Err("cancelled".into()),
            }
        }
        Err("no result".into())
    }

    fn png(dir: &Path, name: &str) -> PathBuf {
        // left half red, right half blue
        write_image(dir.join(name), (40, 30), Format::Png, |x, _| {
            if x < 20 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        })
    }

    fn pdf(engine: &Arc<Engine>, dir: &Path, name: &str, pages: usize) -> PathBuf {
        let images: Vec<PathBuf> = (0..pages)
            .map(|page| png(dir, &format!(".{name}-{page}.png")))
            .collect();
        let made = run(engine, Tool::CombineToPdf, &images).unwrap();
        let path = dir.join(name);
        std::fs::rename(made, &path).unwrap();
        path
    }

    fn page_count(path: &Path) -> usize {
        objc2_core_graphics::CGPDFDocument::number_of_pages(Some(
            &objc2_core_graphics::CGPDFDocument::with_url(Some(
                &crate::image::cf_url(path).unwrap(),
            ))
            .unwrap(),
        ))
    }

    #[test]
    fn tools_offered_per_kind() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let photo = jpeg(dir.path(), "a.jpg", 8, 8);
        let graphic = png(dir.path(), "b.png");
        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(
            engine.tools_for(std::slice::from_ref(&photo)),
            [
                Tool::RemoveBackground,
                Tool::Compress,
                Tool::HalfSize,
                Tool::RotateRight,
                Tool::FlipHorizontal,
                Tool::StripMetadata,
                Tool::Zip
            ]
        );
        // every image format compresses; two images can become one PDF
        let both = engine.tools_for(&[photo.clone(), graphic.clone()]);
        assert!(both.contains(&Tool::Compress));
        assert_eq!(both[0], Tool::CombineToPdf);
        assert_eq!(engine.tools_for(&[folder]), [Tool::Zip]);
        assert_eq!(
            engine.tools_for(&[dir.path().join("x.zip")]),
            [Tool::Extract]
        );
        assert_eq!(
            engine.tools_for(&[dir.path().join("x.pdf"), dir.path().join("y.pdf")]),
            [
                Tool::MergePdfs,
                Tool::Compress,
                Tool::RotateRight,
                Tool::SplitPages,
                Tool::Zip
            ]
        );
        assert!(engine.tools_for(&[]).is_empty());
    }

    #[test]
    fn image_edits_keep_format_and_name() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let input = png(dir.path(), "pic.png");

        let rotated = run(&engine, Tool::RotateRight, std::slice::from_ref(&input)).unwrap();
        assert_eq!(rotated, dir.path().join("pic rotated.png"));
        let (rgba, w, h) = decode(&rotated);
        assert_eq!((w, h), (30, 40));
        // red (left) half is now on top
        assert_eq!(&rgba[..3], &[255, 0, 0]);
        assert_eq!(&rgba[((h - 1) * w * 4) as usize..][..3], &[0, 0, 255]);

        let flipped = run(&engine, Tool::FlipHorizontal, std::slice::from_ref(&input)).unwrap();
        let (rgba, w, _) = decode(&flipped);
        assert_eq!(&rgba[..3], &[0, 0, 255]);
        assert_eq!(&rgba[((w - 1) * 4) as usize..][..3], &[255, 0, 0]);

        let half = run(&engine, Tool::HalfSize, std::slice::from_ref(&input)).unwrap();
        assert_eq!(half, dir.path().join("pic half.png"));
        let (_, w, h) = decode(&half);
        assert_eq!((w, h), (20, 15));

        // second run never clobbers the first
        let again = run(&engine, Tool::HalfSize, std::slice::from_ref(&input)).unwrap();
        assert_eq!(again, dir.path().join("pic half 2.png"));
    }

    #[test]
    fn compress_and_clean_jpeg() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        // noisy content so quality matters
        let input = write_image(
            dir.path().join("noise.jpg"),
            (400, 300),
            Format::Jpeg,
            |x, y| {
                let v = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)) as u8;
                [v, v.wrapping_mul(3), v.wrapping_add(x as u8), 255]
            },
        );
        let small = run(&engine, Tool::Compress, std::slice::from_ref(&input)).unwrap();
        assert_eq!(small, dir.path().join("noise compressed.jpg"));
        assert!(
            std::fs::metadata(&small).unwrap().len() < std::fs::metadata(&input).unwrap().len()
        );
        let clean = run(&engine, Tool::StripMetadata, std::slice::from_ref(&input)).unwrap();
        assert_eq!(decode(&clean).1, 400);
    }

    #[test]
    fn pdf_split_merge_rotate() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let three = pdf(&engine, dir.path(), "doc.pdf", 3);
        assert_eq!(page_count(&three), 3);
        let two = pdf(&engine, dir.path(), "other.pdf", 2);

        let pages = run(&engine, Tool::SplitPages, std::slice::from_ref(&three)).unwrap();
        assert_eq!(pages, dir.path().join("doc pages"));
        let mut names: Vec<String> = std::fs::read_dir(&pages)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["doc 1.pdf", "doc 2.pdf", "doc 3.pdf"]);
        assert_eq!(page_count(&pages.join("doc 2.pdf")), 1);

        let merged = run(&engine, Tool::MergePdfs, &[three.clone(), two.clone()]).unwrap();
        assert_eq!(merged, dir.path().join("doc merged.pdf"));
        assert_eq!(page_count(&merged), 5);
        // inputs untouched
        assert_eq!(page_count(&three), 3);

        let rotated = run(&engine, Tool::RotateRight, std::slice::from_ref(&two)).unwrap();
        let document = objc2_core_graphics::CGPDFDocument::with_url(Some(
            &crate::image::cf_url(&rotated).unwrap(),
        ))
        .unwrap();
        let page = objc2_core_graphics::CGPDFDocument::page(Some(&document), 1).unwrap();
        assert_eq!(
            objc2_core_graphics::CGPDFPage::rotation_angle(Some(&page)),
            90
        );

        let single = pdf(&engine, dir.path(), "one.pdf", 1);
        assert!(
            run(&engine, Tool::SplitPages, &[single])
                .unwrap_err()
                .contains("one page")
        );
    }

    #[test]
    fn zip_then_extract_round_trip() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Stuff");
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        std::fs::write(folder.join("a.txt"), b"alpha").unwrap();
        std::fs::write(folder.join("inner/b.txt"), b"beta").unwrap();
        std::fs::write(folder.join(".DS_Store"), b"junk").unwrap();
        std::os::unix::fs::symlink("a.txt", folder.join("link")).unwrap();

        let archive = run(&engine, Tool::Zip, std::slice::from_ref(&folder)).unwrap();
        assert_eq!(archive, dir.path().join("Stuff.zip"));

        // single top-level folder comes back as itself, next to the original
        let extracted = run(&engine, Tool::Extract, std::slice::from_ref(&archive)).unwrap();
        assert_eq!(extracted, dir.path().join("Stuff 2"));
        assert_eq!(std::fs::read(extracted.join("a.txt")).unwrap(), b"alpha");
        assert_eq!(
            std::fs::read(extracted.join("inner/b.txt")).unwrap(),
            b"beta"
        );
        assert!(!extracted.join(".DS_Store").exists());
        assert_eq!(
            std::fs::read_link(extracted.join("link")).unwrap(),
            Path::new("a.txt")
        );

        // several items -> Archive.zip; extracting gives an "Archive" folder
        let loose = [dir.path().join("x.txt"), dir.path().join("y.txt")];
        for path in &loose {
            std::fs::write(path, b"x").unwrap();
        }
        let archive = run(&engine, Tool::Zip, &loose).unwrap();
        assert_eq!(archive, dir.path().join("Archive.zip"));
        let extracted = run(&engine, Tool::Extract, &[archive]).unwrap();
        assert_eq!(extracted, dir.path().join("Archive"));
        assert!(extracted.join("x.txt").is_file());
        // no temp leftovers
        assert!(std::fs::read_dir(dir.path()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with("woi-part")
        }));
    }

    #[test]
    fn remove_background_writes_png_or_reports_no_subject() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        // dark disc on a white background
        let input = write_image(
            dir.path().join("disc.jpg"),
            (256, 256),
            Format::Jpeg,
            |x, y| {
                let (dx, dy) = (x as i32 - 128, y as i32 - 128);
                if dx * dx + dy * dy < 70 * 70 {
                    [30, 60, 160, 255]
                } else {
                    [255, 255, 255, 255]
                }
            },
        );
        match run(&engine, Tool::RemoveBackground, &[input]) {
            Ok(path) => {
                assert_eq!(path, dir.path().join("disc cutout.png"));
                let (rgba, w, h) = decode(&path);
                assert_eq!((w, h), (256, 256));
                // a corner is background
                assert_eq!(rgba[3], 0);
            }
            Err(reason) => assert!(reason.contains("no subject"), "{reason}"),
        }
    }
}

#[cfg(test)]
mod system_photo {
    use super::*;

    /// Real subject from the macOS account pictures, when installed.
    #[test]
    fn cutout_of_system_photo() {
        let sample = Path::new("/Library/User Pictures/Animals/Parrot.heic");
        if !sample.exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("Parrot.heic");
        std::fs::copy(sample, &input).unwrap();
        let ctl = crate::image::tests::ctl();
        let output = dir.path().join("out.png");
        remove_background(&input, &output, &ctl).unwrap();
        let (rgba, w, h) = crate::image::tests::decode(&output);
        let transparent = rgba.chunks(4).filter(|pixel| pixel[3] == 0).count();
        let opaque = rgba.chunks(4).filter(|pixel| pixel[3] == 255).count();
        let total = (w * h) as usize;
        // some background removed, some subject kept
        assert!(transparent > total / 20, "{transparent} of {total}");
        assert!(opaque > total / 20, "{opaque} of {total}");
    }
}

#[cfg(test)]
mod video {
    use super::*;

    #[test]
    fn mute_and_compress_with_ffmpeg() {
        let Some(bin) = ffmpeg() else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("clip.mp4");
        let made = Command::new(bin)
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=640x360:rate=30:duration=2",
            ])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=2"])
            .args(["-c:v", "libx264", "-crf", "4", "-c:a", "aac", "-shortest"])
            .arg(&input)
            .status()
            .unwrap();
        assert!(made.success());
        let engine = Engine::new();
        let run = |tool, input: &Path| {
            let handle = engine.spawn_tool(ToolJob {
                tool,
                inputs: vec![input.to_path_buf()],
                output_dir: None,
            });
            loop {
                match handle.progress.recv_blocking().unwrap() {
                    crate::engine::Progress::Done(path) => break Ok(path),
                    crate::engine::Progress::Failed(reason) => break Err(reason),
                    _ => {}
                }
            }
        };
        let muted = run(Tool::Mute, &input).unwrap();
        assert_eq!(muted, dir.path().join("clip muted.mp4"));
        let streams = Command::new(bin.with_file_name("ffprobe"))
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type",
                "-of",
                "csv=p=0",
            ])
            .arg(&muted)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&streams.stdout).trim(), "video");
        // muting a silent file is reported, not silently copied
        let again = run(Tool::Mute, &muted).unwrap_err();
        assert!(again.contains("no sound"), "{again}");
        let small = run(Tool::Compress, &input).unwrap();
        assert_eq!(small, dir.path().join("clip compressed.mp4"));
        assert!(
            std::fs::metadata(&small).unwrap().len() < std::fs::metadata(&input).unwrap().len()
        );
    }
}
