use crate::format::Format;

/// Curated wheel ordering per input format. The engine intersects this with
/// what the registered backends can actually do, then appends any other
/// supported targets in `Format::ALL` order.
pub(crate) fn curated(input: Format) -> &'static [Format] {
    use Format::*;
    match input {
        Jpeg => &[Png, Webp, Heic, Tiff, Avif, Bmp, Pdf],
        Png => &[Jpeg, Webp, Heic, Tiff, Avif, Bmp, Pdf],
        Heic => &[Jpeg, Png, Webp, Tiff, Avif, Bmp, Pdf],
        Webp => &[Png, Jpeg, Heic, Tiff, Avif, Bmp, Pdf],
        Tiff | Avif | Bmp => &[Png, Jpeg, Webp, Heic, Tiff, Avif, Bmp, Pdf],
        Gif => &[Png, Jpeg, Webp, Heic, Tiff, Avif, Bmp, Pdf],
        Svg => &[Png, Jpeg, Webp, Heic, Tiff, Avif],
        Srt => &[Vtt, Txt],
        Vtt => &[Srt, Txt],
        Zip => &[TarGz, Tar],
        Tar => &[Zip, TarGz],
        TarGz => &[Zip, Tar],
        Rar => &[Zip, TarGz, Tar],
        Md => &[Html, Docx, Txt, Rtf],
        Docx => &[Rtf, Txt, Html, Odt, Doc],
        Rtf => &[Docx, Txt, Html, Odt, Doc],
        Txt => &[Docx, Rtf, Html, Md],
        Html => &[Docx, Txt, Rtf, Odt],
        Doc => &[Docx, Rtf, Txt, Html, Odt],
        Odt => &[Docx, Rtf, Txt, Html, Doc],
        Pdf => &[Png, Jpeg, Txt],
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
        assert!(engine.outputs_for(Format::Mp4).is_empty());
        assert!(engine.outputs_for(Format::Pages).is_empty());
    }

    #[test]
    fn curated_table_is_used() {
        let _ = Arc::new(curated(Format::Png));
        assert_eq!(curated(Format::Svg)[0], Format::Png);
    }
}
