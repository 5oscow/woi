use std::path::Path;

/// Broad file category shown to the user when picking an action.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Image,
    Video,
    Audio,
    Pdf,
    Document,
    Slides,
    Spreadsheet,
    Ebook,
    Subtitle,
    Archive,
}

/// A concrete file format the engine knows how to name and (sometimes) convert.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Jpeg,
    Png,
    Webp,
    Heic,
    Tiff,
    Avif,
    Bmp,
    Gif,
    Svg,
    Srt,
    Vtt,
    Txt,
    Zip,
    Tar,
    TarGz,
    Rar,
    Pdf,
    Docx,
    Doc,
    Odt,
    Pages,
    Md,
    Rtf,
    Html,
    Epub,
    Pptx,
    Ppt,
    Xlsx,
    Xls,
    Ods,
    Csv,
    Tsv,
    Mp3,
    M4a,
    Wav,
    Flac,
    Ogg,
    Opus,
    Aiff,
    Wma,
    Mp4,
    Mov,
    Mkv,
    Webm,
    Avi,
    Wmv,
}

impl Format {
    /// Every declared format, in declaration order. Used by the engine to
    /// enumerate "any other supported" targets deterministically.
    pub const ALL: [Format; 46] = [
        Format::Jpeg,
        Format::Png,
        Format::Webp,
        Format::Heic,
        Format::Tiff,
        Format::Avif,
        Format::Bmp,
        Format::Gif,
        Format::Svg,
        Format::Srt,
        Format::Vtt,
        Format::Txt,
        Format::Zip,
        Format::Tar,
        Format::TarGz,
        Format::Rar,
        Format::Pdf,
        Format::Docx,
        Format::Doc,
        Format::Odt,
        Format::Pages,
        Format::Md,
        Format::Rtf,
        Format::Html,
        Format::Epub,
        Format::Pptx,
        Format::Ppt,
        Format::Xlsx,
        Format::Xls,
        Format::Ods,
        Format::Csv,
        Format::Tsv,
        Format::Mp3,
        Format::M4a,
        Format::Wav,
        Format::Flac,
        Format::Ogg,
        Format::Opus,
        Format::Aiff,
        Format::Wma,
        Format::Mp4,
        Format::Mov,
        Format::Mkv,
        Format::Webm,
        Format::Avi,
        Format::Wmv,
    ];

    /// The category this format belongs to.
    pub fn category(self) -> Category {
        use Format::*;
        match self {
            Jpeg | Png | Webp | Heic | Tiff | Avif | Bmp | Gif | Svg => Category::Image,
            Srt | Vtt => Category::Subtitle,
            Zip | Tar | TarGz | Rar => Category::Archive,
            Epub => Category::Ebook,
            Pptx | Ppt => Category::Slides,
            Xlsx | Xls | Ods | Csv | Tsv => Category::Spreadsheet,
            Pdf => Category::Pdf,
            Docx | Doc | Odt | Pages | Md | Rtf | Html | Txt => Category::Document,
            Mp3 | M4a | Wav | Flac | Ogg | Opus | Aiff | Wma => Category::Audio,
            Mp4 | Mov | Mkv | Webm | Avi | Wmv => Category::Video,
        }
    }

    /// Canonical lowercase extension without a dot ("tar.gz" for `TarGz`).
    pub fn extension(self) -> &'static str {
        use Format::*;
        match self {
            Jpeg => "jpg",
            Png => "png",
            Webp => "webp",
            Heic => "heic",
            Tiff => "tiff",
            Avif => "avif",
            Bmp => "bmp",
            Gif => "gif",
            Svg => "svg",
            Srt => "srt",
            Vtt => "vtt",
            Txt => "txt",
            Zip => "zip",
            Tar => "tar",
            TarGz => "tar.gz",
            Rar => "rar",
            Pdf => "pdf",
            Docx => "docx",
            Doc => "doc",
            Odt => "odt",
            Pages => "pages",
            Md => "md",
            Rtf => "rtf",
            Html => "html",
            Epub => "epub",
            Pptx => "pptx",
            Ppt => "ppt",
            Xlsx => "xlsx",
            Xls => "xls",
            Ods => "ods",
            Csv => "csv",
            Tsv => "tsv",
            Mp3 => "mp3",
            M4a => "m4a",
            Wav => "wav",
            Flac => "flac",
            Ogg => "ogg",
            Opus => "opus",
            Aiff => "aiff",
            Wma => "wma",
            Mp4 => "mp4",
            Mov => "mov",
            Mkv => "mkv",
            Webm => "webm",
            Avi => "avi",
            Wmv => "wmv",
        }
    }

    /// Short uppercase label for the wheel slice.
    pub fn label(self) -> &'static str {
        use Format::*;
        match self {
            Jpeg => "JPG",
            Png => "PNG",
            Webp => "WEBP",
            Heic => "HEIC",
            Tiff => "TIFF",
            Avif => "AVIF",
            Bmp => "BMP",
            Gif => "GIF",
            Svg => "SVG",
            Srt => "SRT",
            Vtt => "VTT",
            Txt => "TXT",
            Zip => "ZIP",
            Tar => "TAR",
            TarGz => "GZIP",
            Rar => "RAR",
            Pdf => "PDF",
            Docx => "DOCX",
            Doc => "DOC",
            Odt => "ODT",
            Pages => "PAGES",
            Md => "MD",
            Rtf => "RTF",
            Html => "HTML",
            Epub => "EPUB",
            Pptx => "PPTX",
            Ppt => "PPT",
            Xlsx => "XLSX",
            Xls => "XLS",
            Ods => "ODS",
            Csv => "CSV",
            Tsv => "TSV",
            Mp3 => "MP3",
            M4a => "M4A",
            Wav => "WAV",
            Flac => "FLAC",
            Ogg => "OGG",
            Opus => "OPUS",
            Aiff => "AIFF",
            Wma => "WMA",
            Mp4 => "MP4",
            Mov => "MOV",
            Mkv => "MKV",
            Webm => "WEBM",
            Avi => "AVI",
            Wmv => "WMV",
        }
    }

    /// Parse an extension (no dot, case-insensitive) or a common alias.
    pub fn from_extension(ext: &str) -> Option<Format> {
        use Format::*;
        Some(match ext.to_lowercase().as_str() {
            "jpg" | "jpeg" => Jpeg,
            "png" => Png,
            "webp" => Webp,
            "heic" | "heif" => Heic,
            "tiff" | "tif" => Tiff,
            "avif" => Avif,
            "bmp" => Bmp,
            "gif" => Gif,
            "svg" => Svg,
            "srt" => Srt,
            "vtt" => Vtt,
            "txt" | "text" => Txt,
            "zip" => Zip,
            "tar" => Tar,
            "tar.gz" | "tgz" => TarGz,
            "rar" => Rar,
            "pdf" => Pdf,
            "docx" => Docx,
            "doc" => Doc,
            "odt" => Odt,
            "pages" => Pages,
            "md" | "markdown" => Md,
            "rtf" => Rtf,
            "html" | "htm" => Html,
            "epub" => Epub,
            "pptx" => Pptx,
            "ppt" => Ppt,
            "xlsx" => Xlsx,
            "xls" => Xls,
            "ods" => Ods,
            "csv" => Csv,
            "tsv" => Tsv,
            "mp3" => Mp3,
            "m4a" => M4a,
            "wav" => Wav,
            "flac" => Flac,
            "ogg" => Ogg,
            "opus" => Opus,
            "aiff" | "aif" => Aiff,
            "wma" => Wma,
            "mp4" => Mp4,
            "mov" => Mov,
            "mkv" => Mkv,
            "webm" => Webm,
            "avi" => Avi,
            "wmv" => Wmv,
            _ => return None,
        })
    }

    /// Magic-number detection on the first ~512 bytes of a file.
    pub fn sniff(head: &[u8]) -> Option<Format> {
        use Format::*;
        if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some(Jpeg);
        }
        if head.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
            return Some(Png);
        }
        if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
            return Some(Gif);
        }
        if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
            return Some(Webp);
        }
        if head.starts_with(b"BM") {
            return Some(Bmp);
        }
        if head.starts_with(&[0x49, 0x49, 0x2A, 0x00])
            || head.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
        {
            return Some(Tiff);
        }
        if head.len() >= 12 && &head[4..8] == b"ftyp" {
            return match &head[8..12] {
                b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1" => Some(Heic),
                b"avif" | b"avis" => Some(Avif),
                _ => None,
            };
        }
        if head.starts_with(b"%PDF") {
            return Some(Pdf);
        }
        if head.starts_with(b"PK\x03\x04") {
            return Some(Zip);
        }
        if head.len() >= 262 && &head[257..262] == b"ustar" {
            return Some(Tar);
        }
        if head.starts_with(&[0x1F, 0x8B]) {
            return Some(TarGz);
        }
        if head.starts_with(b"Rar!\x1A\x07") {
            return Some(Rar);
        }
        if head.starts_with(b"WEBVTT") {
            return Some(Vtt);
        }
        let text = std::str::from_utf8(head).unwrap_or("");
        let trimmed = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
        if trimmed.starts_with("<svg")
            || (trimmed.starts_with("<?xml") && text[..text.len().min(4096)].contains("<svg"))
        {
            return Some(Svg);
        }
        None
    }
}

/// Detect a file's format: extension first (`.tar.gz` counts as one suffix),
/// then magic numbers on the file head. Directories return `None`.
pub fn detect(path: &Path) -> Option<Format> {
    if !path.is_file() {
        return None;
    }
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        let name = name.to_lowercase();
        if let Some(base) = name.strip_suffix(".tar.gz")
            && !base.is_empty()
        {
            return Some(Format::TarGz);
        }
        if let Some(format) = name
            .rsplit_once('.')
            .and_then(|(_, ext)| Format::from_extension(ext))
        {
            return Some(format);
        }
    }
    let mut head = [0u8; 512];
    let n = std::fs::File::open(path)
        .and_then(|mut f| std::io::Read::read(&mut f, &mut head))
        .ok()?;
    Format::sniff(&head[..n])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn extension_aliases() {
        assert_eq!(Format::from_extension("jpg"), Some(Format::Jpeg));
        assert_eq!(Format::from_extension("JPEG"), Some(Format::Jpeg));
        assert_eq!(Format::from_extension("JPG"), Some(Format::Jpeg));
        assert_eq!(Format::from_extension("tif"), Some(Format::Tiff));
        assert_eq!(Format::from_extension("TIFF"), Some(Format::Tiff));
        assert_eq!(Format::from_extension("heif"), Some(Format::Heic));
        assert_eq!(Format::from_extension("tgz"), Some(Format::TarGz));
        assert_eq!(Format::from_extension("tar.gz"), Some(Format::TarGz));
        assert_eq!(Format::from_extension("nope"), None);
    }

    #[test]
    fn extension_and_label() {
        assert_eq!(Format::TarGz.extension(), "tar.gz");
        assert_eq!(Format::TarGz.label(), "GZIP");
        assert_eq!(Format::Jpeg.label(), "JPG");
        assert_eq!(Format::Avif.label(), "AVIF");
    }

    #[test]
    fn sniff_magic() {
        assert_eq!(Format::sniff(b"\xFF\xD8\xFF\xE0rest"), Some(Format::Jpeg));
        assert_eq!(Format::sniff(b"\x89PNG\r\n\x1a\nrest"), Some(Format::Png));
        assert_eq!(Format::sniff(b"GIF89a...."), Some(Format::Gif));
        assert_eq!(Format::sniff(b"GIF87a...."), Some(Format::Gif));
        assert_eq!(
            Format::sniff(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some(Format::Webp)
        );
        assert_eq!(Format::sniff(b"BMxxxx"), Some(Format::Bmp));
        assert_eq!(Format::sniff(b"II*\x00xxxx"), Some(Format::Tiff));
        assert_eq!(Format::sniff(b"MM\x00*xxxx"), Some(Format::Tiff));
        assert_eq!(
            Format::sniff(b"\x00\x00\x00\x18ftypheic\x00"),
            Some(Format::Heic)
        );
        assert_eq!(
            Format::sniff(b"\x00\x00\x00\x18ftypavif\x00"),
            Some(Format::Avif)
        );
        assert_eq!(
            Format::sniff(b"\x00\x00\x00\x18ftypmif1\x00"),
            Some(Format::Heic)
        );
        assert_eq!(Format::sniff(b"%PDF-1.7"), Some(Format::Pdf));
        assert_eq!(Format::sniff(b"PK\x03\x04xxxx"), Some(Format::Zip));
        let mut tar_head = [0u8; 512];
        tar_head[257..262].copy_from_slice(b"ustar");
        assert_eq!(Format::sniff(&tar_head), Some(Format::Tar));
        assert_eq!(Format::sniff(&tar_head[..100]), None);
        assert_eq!(Format::sniff(b"\x1F\x8B\x08rest"), Some(Format::TarGz));
        assert_eq!(Format::sniff(b"Rar!\x1A\x07\x00"), Some(Format::Rar));
        assert_eq!(Format::sniff(b"WEBVTT\n\n"), Some(Format::Vtt));
        assert_eq!(Format::sniff(b"<svg xmlns=\"x\"/>"), Some(Format::Svg));
        assert_eq!(
            Format::sniff(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"x\"/>"),
            Some(Format::Svg)
        );
        assert_eq!(Format::sniff(b"<?xml version=\"1.0\"?>\n<rss/>"), None);
    }

    #[test]
    fn detect_by_extension_and_sniff() {
        let dir = tempfile::tempdir().unwrap();
        let jpg = dir.path().join("photo.JPEG");
        fs::File::create(&jpg)
            .unwrap()
            .write_all(b"\xFF\xD8\xFF\xE0")
            .unwrap();
        assert_eq!(detect(&jpg), Some(Format::Jpeg));

        let tgz = dir.path().join("bundle.TAR.GZ");
        fs::write(&tgz, b"\x1F\x8B").unwrap();
        assert_eq!(detect(&tgz), Some(Format::TarGz));

        let no_ext = dir.path().join("noextension");
        fs::File::create(&no_ext)
            .unwrap()
            .write_all(b"WEBVTT\n\ntext")
            .unwrap();
        assert_eq!(detect(&no_ext), Some(Format::Vtt));

        let sub = dir.path().join("a_directory");
        fs::create_dir(&sub).unwrap();
        assert_eq!(detect(&sub), None);
    }
}
