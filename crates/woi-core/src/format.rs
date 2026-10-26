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

macro_rules! formats {
    ($($variant:ident $ext:literal $label:literal $category:ident,)*) => {
        /// A concrete file format the engine knows how to name and
        /// (sometimes) convert.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub enum Format {
            $($variant,)*
        }

        impl Format {
            /// Every declared format, in declaration order. Used by the engine
            /// to enumerate "any other supported" targets deterministically.
            pub const ALL: &[Format] = &[$(Format::$variant,)*];

            /// The category this format belongs to.
            pub fn category(self) -> Category {
                match self {
                    $(Format::$variant => Category::$category,)*
                }
            }

            /// Canonical lowercase extension without a dot ("tar.gz" for `TarGz`).
            pub fn extension(self) -> &'static str {
                match self {
                    $(Format::$variant => $ext,)*
                }
            }

            /// Short uppercase label for the wheel slice.
            pub fn label(self) -> &'static str {
                match self {
                    $(Format::$variant => $label,)*
                }
            }
        }
    };
}

formats! {
    Jpeg "jpg" "JPG" Image,
    Png "png" "PNG" Image,
    Webp "webp" "WEBP" Image,
    Heic "heic" "HEIC" Image,
    Tiff "tiff" "TIFF" Image,
    Avif "avif" "AVIF" Image,
    Bmp "bmp" "BMP" Image,
    Gif "gif" "GIF" Image,
    Ico "ico" "ICO" Image,
    Svg "svg" "SVG" Image,
    Raw "raw" "RAW" Image,
    Psd "psd" "PSD" Image,
    Jxl "jxl" "JXL" Image,
    Pdf "pdf" "PDF" Pdf,
    Docx "docx" "DOCX" Document,
    Doc "doc" "DOC" Document,
    Odt "odt" "ODT" Document,
    Pages "pages" "PAGES" Document,
    Rtf "rtf" "RTF" Document,
    Html "html" "HTML" Document,
    Md "md" "MD" Document,
    Txt "txt" "TXT" Document,
    Epub "epub" "EPUB" Ebook,
    Pptx "pptx" "PPTX" Slides,
    Ppt "ppt" "PPT" Slides,
    Xlsx "xlsx" "XLSX" Spreadsheet,
    Xls "xls" "XLS" Spreadsheet,
    Ods "ods" "ODS" Spreadsheet,
    Csv "csv" "CSV" Spreadsheet,
    Tsv "tsv" "TSV" Spreadsheet,
    Srt "srt" "SRT" Subtitle,
    Vtt "vtt" "VTT" Subtitle,
    Zip "zip" "ZIP" Archive,
    Tar "tar" "TAR" Archive,
    TarGz "tar.gz" "GZIP" Archive,
    TarXz "tar.xz" "XZ" Archive,
    TarBz2 "tar.bz2" "BZ2" Archive,
    SevenZ "7z" "7Z" Archive,
    Rar "rar" "RAR" Archive,
    Mp3 "mp3" "MP3" Audio,
    M4a "m4a" "M4A" Audio,
    Wav "wav" "WAV" Audio,
    Flac "flac" "FLAC" Audio,
    Aiff "aiff" "AIFF" Audio,
    Aac "aac" "AAC" Audio,
    Ogg "ogg" "OGG" Audio,
    Opus "opus" "OPUS" Audio,
    Wma "wma" "WMA" Audio,
    Mp4 "mp4" "MP4" Video,
    Mov "mov" "MOV" Video,
    M4v "m4v" "M4V" Video,
    Mkv "mkv" "MKV" Video,
    Webm "webm" "WEBM" Video,
    Avi "avi" "AVI" Video,
    Wmv "wmv" "WMV" Video,
    Mpeg "mpg" "MPEG" Video,
    Flv "flv" "FLV" Video,
    ThreeGp "3gp" "3GP" Video,
}

impl Format {
    /// Parse an extension (no dot, case-insensitive) or a common alias.
    pub fn from_extension(ext: &str) -> Option<Format> {
        use Format::*;
        Some(match ext.to_lowercase().as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => Jpeg,
            "png" => Png,
            "webp" => Webp,
            "heic" | "heif" | "hif" => Heic,
            "tiff" | "tif" => Tiff,
            "avif" => Avif,
            "bmp" => Bmp,
            "gif" => Gif,
            "ico" => Ico,
            "svg" => Svg,
            "dng" | "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "raf"
            | "orf" | "rw2" | "rwl" | "pef" | "srw" | "x3f" | "erf" | "mos" | "3fr" | "fff"
            | "iiq" => Raw,
            "psd" => Psd,
            "jxl" => Jxl,
            "pdf" => Pdf,
            "docx" => Docx,
            "doc" => Doc,
            "odt" => Odt,
            "pages" => Pages,
            "rtf" => Rtf,
            "html" | "htm" | "xhtml" => Html,
            "md" | "markdown" | "mdown" | "mkd" => Md,
            "txt" | "text" => Txt,
            "epub" => Epub,
            "pptx" => Pptx,
            "ppt" => Ppt,
            "xlsx" | "xlsm" => Xlsx,
            "xls" => Xls,
            "ods" => Ods,
            "csv" => Csv,
            "tsv" | "tab" => Tsv,
            "srt" => Srt,
            "vtt" => Vtt,
            "zip" => Zip,
            "tar" => Tar,
            "tar.gz" | "tgz" => TarGz,
            "tar.xz" | "txz" => TarXz,
            "tar.bz2" | "tbz" | "tbz2" => TarBz2,
            "7z" => SevenZ,
            "rar" => Rar,
            "mp3" => Mp3,
            "m4a" | "m4b" => M4a,
            "wav" | "wave" => Wav,
            "flac" => Flac,
            "aiff" | "aif" | "aifc" => Aiff,
            "aac" => Aac,
            "ogg" | "oga" => Ogg,
            "opus" => Opus,
            "wma" => Wma,
            "mp4" => Mp4,
            "mov" | "qt" => Mov,
            "m4v" => M4v,
            "mkv" => Mkv,
            "webm" => Webm,
            "avi" => Avi,
            "wmv" => Wmv,
            "mpg" | "mpeg" | "m2v" | "ts" | "mts" | "m2ts" | "vob" => Mpeg,
            "flv" | "f4v" => Flv,
            "3gp" | "3g2" => ThreeGp,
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
                b"qt  " => Some(Mov),
                b"M4A " | b"M4B " => Some(M4a),
                b"M4V " | b"M4VH" | b"M4VP" => Some(M4v),
                brand if brand.starts_with(b"3g") => Some(ThreeGp),
                b"isom" | b"iso2" | b"mp41" | b"mp42" | b"avc1" | b"dash" => Some(Mp4),
                _ => None,
            };
        }
        if head.len() >= 12 && &head[0..4] == b"RIFF" {
            match &head[8..12] {
                b"WAVE" => return Some(Wav),
                b"AVI " => return Some(Avi),
                _ => {}
            }
        }
        if head.len() >= 12 && &head[0..4] == b"FORM" && matches!(&head[8..12], b"AIFF" | b"AIFC") {
            return Some(Aiff);
        }
        for (magic, format) in [
            (&b"OggS"[..], Ogg),
            (b"fLaC", Flac),
            (b"ID3", Mp3),
            (b"\x1A\x45\xDF\xA3", Mkv),
            (b"8BPS", Psd),
            (b"7z\xBC\xAF\x27\x1C", SevenZ),
            (b"\xFD7zXZ\x00", TarXz),
            (b"BZh", TarBz2),
        ] {
            if head.starts_with(magic) {
                return Some(format);
            }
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

/// Format implied by the file name alone (`.tar.gz` and friends count as one
/// suffix). No disk access, so it is safe on latency-sensitive paths.
pub fn format_from_name(path: &Path) -> Option<Format> {
    let name = path.file_name()?.to_str()?.to_lowercase();
    for (suffix, format) in [
        (".tar.gz", Format::TarGz),
        (".tar.xz", Format::TarXz),
        (".tar.bz2", Format::TarBz2),
    ] {
        if name.len() > suffix.len() && name.ends_with(suffix) {
            return Some(format);
        }
    }
    let (_, ext) = name.rsplit_once('.')?;
    Format::from_extension(ext)
}

/// Detect a file's format: extension first, then magic numbers on the file
/// head. Directories return `None`.
pub fn detect(path: &Path) -> Option<Format> {
    if !path.is_file() {
        return None;
    }
    if let Some(format) = format_from_name(path) {
        return Some(format);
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
