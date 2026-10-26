use crate::format::Format;

/// Curated wheel ordering per input format. The engine intersects this with
/// what the registered backends can actually do, then appends any other
/// supported targets in `Format::ALL` order.
pub(crate) fn curated(input: Format) -> &'static [Format] {
    use Format::*;
    const VIDEO: &[Format] = &[Mp4, Mov, Gif, Mp3, M4a, Webm, Mkv, Wav];
    const AUDIO: &[Format] = &[Mp3, M4a, Wav, Flac, Aiff, Ogg, Opus];
    match input {
        Jpeg => &[Png, Webp, Heic, Tiff, Avif, Bmp, Pdf, Ico],
        Png => &[Jpeg, Webp, Heic, Ico, Tiff, Avif, Bmp, Pdf],
        Heic => &[Jpeg, Png, Webp, Tiff, Avif, Bmp, Pdf],
        Webp => &[Png, Jpeg, Heic, Tiff, Avif, Bmp, Pdf, Ico],
        Tiff | Avif | Bmp | Ico => &[Png, Jpeg, Webp, Heic, Tiff, Avif, Bmp, Pdf],
        Raw | Psd | Jxl => &[Jpeg, Png, Heic, Tiff, Webp, Avif, Pdf],
        Gif => &[Mp4, Png, Jpeg, Webp, Webm, Heic, Tiff, Pdf],
        Svg => &[Png, Jpeg, Pdf, Webp, Ico, Heic, Tiff, Avif],
        Srt => &[Vtt, Txt],
        Vtt => &[Srt, Txt],
        Zip => &[TarGz, Tar],
        Tar => &[Zip, TarGz],
        TarGz => &[Zip, Tar],
        TarXz | TarBz2 | SevenZ | Rar => &[Zip, TarGz, Tar],
        Pdf => &[Docx, Jpeg, Png, Txt, Rtf],
        Md => &[Pdf, Html, Docx, Txt, Rtf],
        Docx => &[Pdf, Txt, Rtf, Html, Odt, Doc],
        Doc | Odt | Rtf => &[Pdf, Docx, Txt, Html, Rtf, Odt, Doc],
        Txt => &[Pdf, Docx, Rtf, Html, Md],
        Html => &[Pdf, Docx, Txt, Rtf, Odt],
        Epub => &[Pdf, Docx, Txt, Rtf],
        Pptx | Ppt => &[Pdf],
        Xlsx => &[Pdf, Csv, Tsv, Html],
        Xls | Ods => &[Xlsx, Pdf, Csv, Tsv],
        Csv => &[Xlsx, Pdf, Tsv],
        Tsv => &[Csv, Xlsx, Pdf],
        Mp4 => &[Mp3, Mov, Gif, M4a, Webm, Mkv, Wav],
        Mov => &[Mp4, Gif, Mp3, M4a, Webm, Mkv, Wav],
        M4v | Mkv | Webm | Avi | Wmv | Mpeg | Flv | ThreeGp => VIDEO,
        Mp3 | M4a | Wav | Flac | Aiff | Aac | Ogg | Opus | Wma => AUDIO,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::engine::Engine;

    #[test]
    fn wheel_order_images() {
        let engine = Engine::new();
        let outs = engine.outputs_for(Format::Jpeg);
        assert!(!outs.is_empty());
        assert!(!outs.contains(&Format::Jpeg));
        // Curated order is preserved for what the machine supports.
        assert_eq!(outs[0], Format::Png);
        assert_eq!(outs[1], Format::Webp);
    }

    #[test]
    fn wheel_order_archives_and_subtitles() {
        let engine = Engine::new();
        assert_eq!(
            engine.outputs_for(Format::Zip)[..2],
            [Format::TarGz, Format::Tar]
        );
        assert_eq!(engine.outputs_for(Format::Srt), &[Format::Vtt, Format::Txt]);
        assert_eq!(engine.outputs_for(Format::Vtt), &[Format::Srt, Format::Txt]);
    }

    #[test]
    fn unsupported_inputs_get_nothing() {
        let engine = Engine::new();
        assert!(engine.outputs_for(Format::Pages).is_empty());
        // PPTX needs PowerPoint; never anything but PDF
        assert!(
            engine
                .outputs_for(Format::Pptx)
                .iter()
                .all(|to| *to == Format::Pdf)
        );
    }

    #[test]
    fn curated_table_is_used() {
        let _ = Arc::new(curated(Format::Png));
        assert_eq!(curated(Format::Svg)[0], Format::Png);
    }
}
