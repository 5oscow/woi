//! PPTX/PPT → PDF by scripting Microsoft PowerPoint (when installed).
//! PowerPoint is sandboxed: it opens and saves without a "Grant File
//! Access" prompt only inside its own container, so the deck is copied into
//! a private folder there, exported, and the PDF copied back out. Jobs are
//! serialized: PowerPoint is a single shared app.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::backend::{Backend, Control, Error};
use crate::format::Format;

const POWERPOINT: &str = "/Applications/Microsoft PowerPoint.app";

/// Paths arrive as argv, never spliced into the script text. PowerPoint is
/// quit afterwards only if this run launched it and nothing else is open.
const SCRIPT: &str = r#"on run argv
    set source to POSIX file (item 1 of argv)
    set target to item 2 of argv
    set wasRunning to application "Microsoft PowerPoint" is running
    with timeout of 300 seconds
        tell application "Microsoft PowerPoint"
            open source
            set deck to active presentation
            save deck in (POSIX file target) as save as PDF
            close deck saving no
            if not wasRunning and (count of presentations) is 0 then quit
        end tell
    end timeout
end run"#;

pub(crate) struct PowerPointBackend {
    available: bool,
}

impl PowerPointBackend {
    pub(crate) fn new() -> Self {
        PowerPointBackend {
            available: Path::new(POWERPOINT).is_dir() && staging_root().is_some(),
        }
    }
}

/// PowerPoint's sandbox container, where it reads and writes freely.
fn staging_root() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let data = PathBuf::from(home).join("Library/Containers/com.microsoft.Powerpoint/Data");
    data.is_dir().then(|| data.join("tmp"))
}

impl Backend for PowerPointBackend {
    fn name(&self) -> &'static str {
        "powerpoint"
    }

    fn can_convert(&self, from: Format, to: Format) -> bool {
        self.available && matches!(from, Format::Pptx | Format::Ppt) && to == Format::Pdf
    }

    fn convert(
        &self,
        input: &Path,
        from: Format,
        _to: Format,
        output: &Path,
        ctl: &Control,
    ) -> Result<(), Error> {
        static LOCK: Mutex<()> = Mutex::new(());
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let _turn = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if ctl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let root = staging_root().ok_or(Error::Unsupported)?;
        let stage = root.join(format!(
            "woi-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&stage).map_err(Error::Io)?;
        let result = (|| {
            let deck = stage.join(format!("deck.{}", from.extension()));
            let pdf = stage.join("deck.pdf");
            std::fs::copy(input, &deck).map_err(Error::Io)?;
            ctl.report(0.1);
            crate::process::run(
                Command::new("/usr/bin/osascript")
                    .arg("-e")
                    .arg(SCRIPT)
                    .arg(&deck)
                    .arg(&pdf),
                ctl,
                |_| {},
            )
            .map_err(explain)?;
            ctl.report(0.9);
            if !pdf.is_file() {
                return Err(Error::Backend("PowerPoint did not write a PDF".into()));
            }
            std::fs::copy(&pdf, output).map(drop).map_err(Error::Io)
        })();
        std::fs::remove_dir_all(&stage).ok();
        result
    }
}

/// Turn AppleScript error numbers into something actionable.
fn explain(error: Error) -> Error {
    let Error::Backend(reason) = error else {
        return error;
    };
    let message = if reason.contains("-1743") {
        "allow woi to control PowerPoint in System Settings → Privacy & Security → Automation"
    } else if reason.contains("-9074") {
        "PowerPoint couldn't open the file; check for a PowerPoint window waiting for you"
    } else if reason.contains("-1712") {
        "PowerPoint took too long"
    } else if reason.contains("-600") || reason.contains("-609") {
        "PowerPoint quit unexpectedly"
    } else {
        return Error::Backend(reason);
    };
    Error::Backend(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_explained() {
        let explained = explain(Error::Backend(
            "osascript: execution error: Not authorized to send Apple events (-1743)".into(),
        ));
        assert!(explained.to_string().contains("Automation"));
        let other = explain(Error::Backend("osascript: something else".into()));
        assert_eq!(other.to_string(), "osascript: something else");
    }

    /// Drives the real PowerPoint: run with `WOI_TEST_POWERPOINT=<deck.pptx>`.
    #[test]
    fn deck_to_pdf_with_powerpoint() {
        let Some(deck) = std::env::var_os("WOI_TEST_POWERPOINT") else {
            return;
        };
        let backend = PowerPointBackend::new();
        assert!(backend.can_convert(Format::Pptx, Format::Pdf));
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("deck.pdf");
        backend
            .convert(
                Path::new(&deck),
                Format::Pptx,
                Format::Pdf,
                &output,
                &crate::image::tests::ctl(),
            )
            .unwrap();
        assert!(std::fs::read(&output).unwrap().starts_with(b"%PDF"));
    }
}
