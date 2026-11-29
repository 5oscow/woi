//! woi: resident radial-wheel app (plus snapshot and single-drop dev modes).

mod app;
mod controller;
mod home;
mod hud;
mod logo;
mod settings;
mod settings_view;
#[cfg(feature = "snapshot")]
mod snapshot;
mod theme;
mod wheel;

use controller::WheelKind;

struct TeeWriter {
    file: Option<std::fs::File>,
}

impl std::io::Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        std::io::Write::write(&mut std::io::stderr(), buf)?;
        if let Some(file) = &mut self.file {
            file.write_all(buf)?;
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::Write::flush(&mut std::io::stderr())?;
        if let Some(file) = &mut self.file {
            file.flush()?;
        }
        Ok(())
    }
}

fn init_logging(file_log: bool) {
    let file = if file_log {
        let dir = dirs_path();
        std::fs::create_dir_all(&dir).ok().and_then(|_| {
            let path = dir.join("woi.log");
            let needs_truncate = std::fs::metadata(&path)
                .map(|m| m.len() > 2 * 1024 * 1024)
                .unwrap_or(false);
            std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(needs_truncate)
                .append(!needs_truncate)
                .open(path)
                .ok()
        })
    } else {
        None
    };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("woi=info"))
        .target(env_logger::Target::Pipe(Box::new(TeeWriter { file })))
        .format(|buf, record| {
            use std::io::Write;
            writeln!(
                buf,
                "[{} {:5} {}] {}",
                buf.timestamp_millis(),
                record.level(),
                record.target(),
                record.args()
            )
        })
        .init();
}

fn dirs_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    std::path::PathBuf::from(home).join("Library/Logs/woi")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    init_logging(args.is_empty());
    let first = args.first().map(String::as_str);
    match first {
        #[cfg(feature = "snapshot")]
        Some("--snapshot") => {
            let dir = args
                .get(1)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| {
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.snapshots")
                });
            snapshot::run(&dir);
        }
        Some("--debug-resident-drop") => {
            let file = args.get(1).expect(
                "usage: --debug-resident-drop <file> [--slice N] [--kind convert|tools|actions]",
            );
            let slice = args
                .iter()
                .position(|a| a == "--slice")
                .and_then(|i| args.get(i + 1))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let kind = match args
                .iter()
                .position(|a| a == "--kind")
                .and_then(|i| args.get(i + 1))
                .map(String::as_str)
            {
                Some("actions") => WheelKind::Actions,
                Some("tools") => WheelKind::Tools,
                _ => WheelKind::Convert,
            };
            app::debug_resident_drop(std::path::PathBuf::from(file), kind, slice);
        }
        Some("--debug-motion") => app::debug_motion(),
        _ => app::run_resident(),
    }
}
