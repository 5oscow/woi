//! woi: resident radial-wheel app + debug harness modes.

mod app;
mod controller;
mod debug;
mod hud;
#[cfg(feature = "snapshot")]
mod snapshot;
mod theme;
mod wheel;

use controller::WheelKind;
use std::path::PathBuf;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("woi=info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(String::as_str);
    match first {
        Some("--self-check") => debug::self_check(),
        Some("--debug-drag") => debug::debug_drag(),
        Some("--debug-panel") => {
            let autoshow = args.iter().any(|f| f == "--debug-panel-autoshow");
            debug::debug_panel(autoshow || args.iter().any(|f| f == "--debug-panel-autoshow-loop"));
        }
        #[cfg(feature = "snapshot")]
        Some("--snapshot") => {
            let dir = args.get(1).map(PathBuf::from).unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.snapshots")
            });
            snapshot::run(&dir);
        }
        Some("--demo-hud") => {
            app::run_demo_hud(args.get(1).map(String::as_str).unwrap_or("success"));
        }
        Some("--demo-wheel") => {
            let kind = match args.get(1).map(String::as_str) {
                Some("tools") => WheelKind::Tools,
                Some("actions") => WheelKind::Actions,
                _ => WheelKind::Convert,
            };
            let files: Vec<PathBuf> = args.iter().skip(2).map(PathBuf::from).collect();
            app::run_demo(kind, files);
        }
        _ => app::run_resident(),
    }
}
