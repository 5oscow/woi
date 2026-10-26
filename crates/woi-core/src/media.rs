//! Audio and video. Native first: `afconvert` (Core Audio) for audio into
//! M4A/WAV/AIFF/FLAC and `avconvert` (AVFoundation) for MOV/MP4 rewraps.
//! When an `ffmpeg` binary is installed it adds everything else (MP3, OGG,
//! OPUS, WEBM, MKV, GIF, and MKV/WEBM/AVI/WMV/... inputs) and takes over
//! video, where its stream copy is much faster than avconvert.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use crate::backend::{Backend, Control, Error};
use crate::format::{Category, Format};
use crate::process;

const AFCONVERT: &str = "/usr/bin/afconvert";
const AVCONVERT: &str = "/usr/bin/avconvert";

pub(crate) struct MediaBackend {
    ffmpeg: Option<PathBuf>,
}

impl MediaBackend {
    pub(crate) fn new() -> Self {
        MediaBackend {
            ffmpeg: find_tool("ffmpeg"),
        }
    }

    #[cfg(test)]
    pub(crate) fn native_only() -> Self {
        MediaBackend { ffmpeg: None }
    }
}

/// GUI apps don't inherit the shell PATH, so look in the usual install
/// locations too.
pub(crate) fn find_tool(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(
            ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"]
                .into_iter()
                .map(PathBuf::from),
        )
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Inputs Core Audio decodes (audio tracks of MP4-family video included).
fn core_audio_reads(format: Format) -> bool {
    use Format::*;
    matches!(
        format,
        Mp3 | M4a | Wav | Flac | Aiff | Aac | Ogg | Opus | Mp4 | Mov | M4v | ThreeGp
    )
}

fn core_audio_file_type(format: Format) -> Option<(&'static str, &'static [&'static str])> {
    Some(match format {
        Format::M4a => ("m4af", &["-d", "aac", "-b", "256000", "-s", "2"]),
        Format::Wav => ("WAVE", &["-d", "LEI16"]),
        Format::Aiff => ("AIFF", &["-d", "BEI16"]),
        Format::Flac => ("flac", &["-d", "flac"]),
        _ => return None,
    })
}

fn av_foundation_video(format: Format) -> bool {
    matches!(format, Format::Mp4 | Format::Mov | Format::M4v)
}

fn is_video(format: Format) -> bool {
    format.category() == Category::Video
}

/// Audio targets ffmpeg writes from any audio or video input.
fn ffmpeg_audio_target(format: Format) -> bool {
    use Format::*;
    matches!(format, Mp3 | M4a | Wav | Flac | Aiff | Ogg | Opus)
}

fn native(from: Format, to: Format) -> bool {
    (core_audio_reads(from) && core_audio_file_type(to).is_some())
        || (av_foundation_video(from) && matches!(to, Format::Mp4 | Format::Mov))
}

fn ffmpeg_can(from: Format, to: Format) -> bool {
    let audio_or_video = matches!(from.category(), Category::Audio | Category::Video);
    (audio_or_video && ffmpeg_audio_target(to))
        || ((is_video(from) || from == Format::Gif)
            && matches!(to, Format::Mp4 | Format::Mov | Format::Mkv | Format::Webm))
        || (is_video(from) && to == Format::Gif)
}

impl Backend for MediaBackend {
    fn name(&self) -> &'static str {
        "media"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        from != to && (native(from, to) || (self.ffmpeg.is_some() && ffmpeg_can(from, to)))
    }

    fn convert(
        &self,
        input: &Path,
        from: Format,
        to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        if let Some((file_type, data)) = core_audio_file_type(to)
            && core_audio_reads(from)
        {
            return afconvert(input, file_type, data, output, ctl);
        }
        match &self.ffmpeg {
            Some(ffmpeg) if ffmpeg_can(from, to) => {
                Ffmpeg::new(ffmpeg).convert(input, to, output, ctl)
            }
            _ if native(from, to) => avconvert(input, to, output, ctl),
            _ => Err(Error::Unsupported),
        }
    }
}

fn afconvert(
    input: &Path,
    file_type: &str,
    data: &[&str],
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    ctl.report(0.05);
    process::run(
        Command::new(AFCONVERT)
            .arg("-f")
            .arg(file_type)
            .args(data)
            .arg(input)
            .arg(output),
        ctl,
        |_| {},
    )?;
    Ok(())
}

/// MOV/MP4 rewrap without re-encoding; falls back to a full-quality
/// re-encode for codecs the target container can't carry.
fn avconvert(input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
    process::staged(output, to.extension(), |staged| {
        let mut result = Err(Error::Unsupported);
        for preset in ["PresetPassthrough", "PresetHighestQuality"] {
            std::fs::remove_file(staged).ok();
            result = process::run(
                Command::new(AVCONVERT)
                    .args(["--preset", preset, "--progress", "--source"])
                    .arg(input)
                    .arg("--output")
                    .arg(staged),
                ctl,
                |line| {
                    // "avconvert progress:  42.00% complete"
                    if let Some(percent) = line
                        .split_whitespace()
                        .find_map(|word| word.strip_suffix('%')?.parse::<f32>().ok())
                    {
                        ctl.report(percent / 100.0 * 0.98);
                    }
                },
            )
            .map(drop);
            if result.is_ok() || matches!(result, Err(Error::Cancelled)) {
                break;
            }
        }
        result
    })
}

/// Probed stream facts that decide between stream copy and re-encode.
#[derive(Default)]
struct Probe {
    duration_us: Option<f64>,
    video: Option<String>,
    audio: Option<String>,
}

struct Ffmpeg<'a> {
    bin: &'a Path,
}

/// `ffmpeg -encoders` output, read once per process.
static ENCODERS: OnceLock<String> = OnceLock::new();

impl<'a> Ffmpeg<'a> {
    fn new(bin: &'a Path) -> Self {
        Ffmpeg { bin }
    }

    fn has_encoder(&self, name: &str) -> bool {
        ENCODERS
            .get_or_init(|| {
                Command::new(self.bin)
                    .args(["-hide_banner", "-encoders"])
                    .output()
                    .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
                    .unwrap_or_default()
            })
            .split_whitespace()
            .any(|word| word == name)
    }

    fn probe(&self, input: &Path) -> Probe {
        let ffprobe = self.bin.with_file_name("ffprobe");
        let Ok(out) = Command::new(&ffprobe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration:stream=codec_type,codec_name",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(input)
            .output()
        else {
            return Probe::default();
        };
        let mut probe = Probe::default();
        let mut codec = None;
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            match line.split_once('=') {
                Some(("codec_name", name)) => codec = Some(name.to_string()),
                Some(("codec_type", "video")) if probe.video.is_none() => {
                    probe.video = codec.take();
                }
                Some(("codec_type", "audio")) if probe.audio.is_none() => {
                    probe.audio = codec.take();
                }
                Some(("duration", seconds)) => {
                    probe.duration_us = seconds.parse::<f64>().ok().map(|s| s * 1e6);
                }
                _ => {}
            }
        }
        probe
    }

    fn convert(&self, input: &Path, to: Format, output: &Path, ctl: &Control) -> Result<(), Error> {
        let probe = self.probe(input);
        ctl.report(0.02);
        let plans = self.plans(to, &probe);
        let mut result = Err(Error::Unsupported);
        for args in plans {
            result = self.run(input, &args, to, output, probe.duration_us, ctl);
            if result.is_ok() || matches!(result, Err(Error::Cancelled)) {
                break;
            }
            log::info!("ffmpeg plan failed, trying next: {:?}", result);
        }
        result
    }

    /// Candidate argument lists, best first (later ones are fallbacks).
    fn plans(&self, to: Format, probe: &Probe) -> Vec<Vec<String>> {
        let video = probe.video.as_deref();
        let audio = probe.audio.as_deref();
        let owned = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let aac = if self.has_encoder("aac_at") {
            "aac_at"
        } else {
            "aac"
        };
        let audio_only = |codec: &[&str]| {
            let mut args = owned(&["-vn", "-map", "0:a:0"]);
            args.extend(owned(codec));
            vec![args]
        };
        match to {
            Format::Mp3 => audio_only(&["-c:a", "libmp3lame", "-q:a", "2"]),
            Format::M4a => audio_only(&["-c:a", aac, "-b:a", "256k"]),
            Format::Wav => audio_only(&["-c:a", "pcm_s16le"]),
            Format::Aiff => audio_only(&["-c:a", "pcm_s16be"]),
            Format::Flac => audio_only(&["-c:a", "flac"]),
            Format::Opus => audio_only(&["-c:a", "libopus", "-b:a", "128k"]),
            Format::Ogg if self.has_encoder("libvorbis") => {
                audio_only(&["-c:a", "libvorbis", "-q:a", "5"])
            }
            Format::Ogg => audio_only(&["-c:a", "libopus", "-b:a", "160k"]),
            Format::Gif => vec![owned(&[
                "-an",
                "-vf",
                "fps=15,scale='min(iw,640)':-1:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=3",
                "-loop",
                "0",
            ])],
            Format::Mp4 | Format::Mov => {
                let mut plans = Vec::new();
                let copy_video = matches!(video, Some("h264" | "hevc" | "mpeg4"));
                let copy_audio = matches!(audio, None | Some("aac" | "alac" | "mp3"));
                let mut encode = owned(&["-map", "0:v:0", "-map", "0:a:0?"]);
                if copy_video && copy_audio {
                    let mut copy = encode.clone();
                    copy.extend(owned(&["-c", "copy"]));
                    if video == Some("hevc") {
                        copy.extend(owned(&["-tag:v", "hvc1"]));
                    }
                    plans.push(copy);
                }
                if self.has_encoder("libx264") {
                    encode.extend(owned(&[
                        "-c:v", "libx264", "-crf", "20", "-preset", "veryfast",
                    ]));
                } else {
                    encode.extend(owned(&["-c:v", "h264_videotoolbox", "-q:v", "65"]));
                }
                encode.extend(owned(&[
                    "-pix_fmt",
                    "yuv420p",
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                    "-c:a",
                    aac,
                    "-b:a",
                    "192k",
                ]));
                plans.push(encode);
                for plan in &mut plans {
                    plan.extend(owned(&["-movflags", "+faststart"]));
                }
                plans
            }
            Format::Mkv => vec![
                owned(&["-map", "0:v?", "-map", "0:a?", "-map", "0:s?", "-c", "copy"]),
                owned(&["-map", "0:v?", "-map", "0:a?", "-c", "copy"]),
            ],
            Format::Webm => {
                let mut plans = Vec::new();
                if matches!(video, Some("vp8" | "vp9" | "av1"))
                    && matches!(audio, None | Some("opus" | "vorbis"))
                {
                    plans.push(owned(&["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy"]));
                }
                plans.push(owned(&[
                    "-map",
                    "0:v:0",
                    "-map",
                    "0:a:0?",
                    "-c:v",
                    "libvpx-vp9",
                    "-crf",
                    "32",
                    "-b:v",
                    "0",
                    "-row-mt",
                    "1",
                    "-deadline",
                    "good",
                    "-cpu-used",
                    "4",
                    "-c:a",
                    "libopus",
                    "-b:a",
                    "128k",
                ]));
                plans
            }
            _ => Vec::new(),
        }
    }

    fn run(
        &self,
        input: &Path,
        args: &[String],
        to: Format,
        output: &Path,
        duration_us: Option<f64>,
        ctl: &Control,
    ) -> Result<(), Error> {
        let muxer = muxer(to);
        process::run(
            Command::new(self.bin)
                .args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error"])
                .args(["-progress", "pipe:1", "-nostats", "-i"])
                .arg(input)
                .args(args)
                .args(["-f", muxer])
                .arg(output),
            ctl,
            |line| {
                if let (Some(total), Some(us)) = (duration_us, line.strip_prefix("out_time_us="))
                    && let Ok(us) = us.parse::<f64>()
                    && total > 0.0
                {
                    ctl.report((us / total) as f32 * 0.98);
                }
            },
        )
        .map(drop)
    }
}

/// ffmpeg muxer name for a container format.
fn muxer(format: Format) -> &'static str {
    match format {
        Format::M4a => "ipod",
        Format::M4v => "mp4",
        Format::Mkv => "matroska",
        Format::Mpeg => "mpeg",
        Format::Wmv => "asf",
        other => other.extension(),
    }
}

/// Smaller H.264/AAC MP4 (written to `output`, whatever the input
/// container). ffmpeg when installed, else AVFoundation's HEVC 1080p preset.
pub(crate) fn compress_video(
    ffmpeg: Option<&Path>,
    input: &Path,
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    match ffmpeg {
        Some(bin) => {
            let ffmpeg = Ffmpeg::new(bin);
            let probe = ffmpeg.probe(input);
            ctl.report(0.02);
            let video: &[&str] = if ffmpeg.has_encoder("libx264") {
                &["-c:v", "libx264", "-crf", "28", "-preset", "medium"]
            } else {
                &["-c:v", "h264_videotoolbox", "-q:v", "45"]
            };
            let aac = if ffmpeg.has_encoder("aac_at") {
                "aac_at"
            } else {
                "aac"
            };
            let args: Vec<String> = ["-map", "0:v:0", "-map", "0:a:0?"]
                .iter()
                .chain(video)
                .chain(&[
                    "-pix_fmt",
                    "yuv420p",
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                    "-c:a",
                    aac,
                    "-b:a",
                    "128k",
                    "-movflags",
                    "+faststart",
                ])
                .map(|arg| arg.to_string())
                .collect();
            ffmpeg.run(input, &args, Format::Mp4, output, probe.duration_us, ctl)?;
        }
        None => process::staged(output, "mp4", |staged| {
            process::run(
                Command::new(AVCONVERT)
                    .args(["--preset", "PresetHEVC1920x1080", "--progress", "--source"])
                    .arg(input)
                    .arg("--output")
                    .arg(staged),
                ctl,
                |line| {
                    if let Some(percent) = line
                        .split_whitespace()
                        .find_map(|word| word.strip_suffix('%')?.parse::<f32>().ok())
                    {
                        ctl.report(percent / 100.0 * 0.98);
                    }
                },
            )
            .map(drop)
        })?,
    }
    crate::edit::ensure_smaller(input, output)
}

/// Drop every audio stream, copying everything else untouched.
pub(crate) fn mute_video(
    ffmpeg: &Path,
    input: &Path,
    format: Format,
    output: &Path,
    ctl: &Control,
) -> Result<(), Error> {
    let ffmpeg = Ffmpeg::new(ffmpeg);
    let probe = ffmpeg.probe(input);
    if probe.audio.is_none() {
        return Err(Error::Backend("this video has no sound".into()));
    }
    let args: Vec<String> = ["-map", "0", "-map", "-0:a", "-c", "copy"]
        .iter()
        .map(|arg| arg.to_string())
        .collect();
    ffmpeg.run(input, &args, format, output, probe.duration_us, ctl)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctl() -> Control {
        let (tx, _rx) = async_channel::unbounded();
        Control::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tx,
        )
    }

    /// 1 s stereo tone as AIFF, written natively.
    fn tone(dir: &Path) -> PathBuf {
        let path = dir.join("tone.aiff");
        let mut samples = Vec::new();
        for i in 0..44_100u32 {
            let value =
                ((i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 12_000.0) as i16;
            samples.extend_from_slice(&value.to_be_bytes());
            samples.extend_from_slice(&value.to_be_bytes());
        }
        let mut comm = Vec::new();
        comm.extend_from_slice(&2u16.to_be_bytes());
        comm.extend_from_slice(&44_100u32.to_be_bytes());
        comm.extend_from_slice(&16u16.to_be_bytes());
        // 44100 as an 80-bit extended float
        comm.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        let mut ssnd = vec![0u8; 8];
        ssnd.extend_from_slice(&samples);
        let mut body = b"AIFF".to_vec();
        for (id, chunk) in [(b"COMM", comm), (b"SSND", ssnd)] {
            body.extend_from_slice(id);
            body.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
            body.extend_from_slice(&chunk);
        }
        let mut file = b"FORM".to_vec();
        file.extend_from_slice(&(body.len() as u32).to_be_bytes());
        file.extend_from_slice(&body);
        std::fs::write(&path, file).unwrap();
        path
    }

    #[test]
    fn native_audio_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let input = tone(dir.path());
        let backend = MediaBackend::native_only();
        let mut previous = (input, Format::Aiff);
        for to in [Format::M4a, Format::Wav, Format::Flac, Format::Aiff] {
            assert!(
                backend.can_convert(previous.1, to),
                "{:?} -> {to:?}",
                previous.1
            );
            let out = dir.path().join(format!("out.{}", to.extension()));
            backend
                .convert(&previous.0, previous.1, to, &out, &ctl())
                .unwrap_or_else(|error| panic!("{:?} -> {to:?}: {error}", previous.1));
            assert!(std::fs::metadata(&out).unwrap().len() > 1000);
            previous = (out, to);
        }
    }

    #[test]
    fn native_capabilities() {
        let backend = MediaBackend::native_only();
        assert!(backend.can_convert(Format::Mp3, Format::M4a));
        assert!(backend.can_convert(Format::Mov, Format::Mp4));
        assert!(backend.can_convert(Format::Mp4, Format::Wav));
        assert!(!backend.can_convert(Format::Wav, Format::Mp3));
        assert!(!backend.can_convert(Format::Mkv, Format::Mp4));
        assert!(!backend.can_convert(Format::Mp4, Format::Gif));
    }

    #[test]
    fn ffmpeg_capabilities() {
        let backend = MediaBackend {
            ffmpeg: Some(PathBuf::from("/nonexistent/ffmpeg")),
        };
        assert!(backend.can_convert(Format::Wav, Format::Mp3));
        assert!(backend.can_convert(Format::Mkv, Format::Mp4));
        assert!(backend.can_convert(Format::Mp4, Format::Gif));
        assert!(backend.can_convert(Format::Gif, Format::Mp4));
        assert!(!backend.can_convert(Format::Mp3, Format::Mp4));
        assert!(!backend.can_convert(Format::Png, Format::Mp4));
    }

    #[test]
    fn ffmpeg_conversions_when_installed() {
        let Some(ffmpeg) = find_tool("ffmpeg") else {
            eprintln!("ffmpeg not installed; skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let input = tone(dir.path());
        let backend = MediaBackend {
            ffmpeg: Some(ffmpeg.clone()),
        };
        for to in [Format::Mp3, Format::Ogg, Format::Opus] {
            let out = dir.path().join(format!("out.{}", to.extension()));
            backend
                .convert(&input, Format::Aiff, to, &out, &ctl())
                .unwrap_or_else(|error| panic!("aiff -> {to:?}: {error}"));
            assert!(std::fs::metadata(&out).unwrap().len() > 1000, "{to:?}");
        }
        let video = dir.path().join("clip.mkv");
        let status = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x240:rate=15:duration=1")
            .args(["-c:v", "libvpx-vp9", "-deadline", "realtime"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(status.success());
        for to in [Format::Mp4, Format::Gif, Format::Webm] {
            let out = dir.path().join(format!("clip-out.{}", to.extension()));
            backend
                .convert(&video, Format::Mkv, to, &out, &ctl())
                .unwrap_or_else(|error| panic!("mkv -> {to:?}: {error}"));
            assert!(std::fs::metadata(&out).unwrap().len() > 1000, "{to:?}");
        }
    }
}
