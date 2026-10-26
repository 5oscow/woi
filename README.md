# woi

Project state, architecture, lessons and roadmap: see [HANDOFF.md](HANDOFF.md).

macOS-only (Apple Silicon, macOS 13+) drag-and-drop radial wheel utility, built
in Rust on [GPUI](https://github.com/zed-industries/zed) (pinned git revision,
see `crates/woi-app/Cargo.toml`).

## Prerequisites

The Rust toolchain is self-contained under `.toolchain/` (installed via
`rustup` with `CARGO_HOME`/`RUSTUP_HOME` pointed there). Xcode Command Line
Tools are required; full Xcode is *not* (GPUI's `runtime_shaders` feature
compiles Metal shaders at runtime instead of at build time).

## Build & run

```sh
source env.sh
scripts/bundle.sh          # builds dist/woi.app (release)
open dist/woi.app          # launches the resident app (no Dock icon)
```

During development, `cargo run -p woi-app` runs the same resident app: a
menu-bar status item ("woi") plus a pre-warmed radial wheel that appears when
you drag a file and tap a modifier. To quit: status item -> **Quit woi**, or
`pkill -x woi`.

Dev/debug flags on the `woi` binary:

```sh
woi --debug-resident-drop <file> [--slice N] [--kind convert|tools|actions]
                                          # drive one drop through the real app
woi --snapshot .snapshots                 # requires --features snapshot
```

## Layout

- `crates/woi-core` — conversion engine (no gpui dependency)
- `crates/woi-mac` — macOS platform glue via objc2 (no gpui dependency)
- `crates/woi-app` — `woi` binary (gpui + gpui_platform)
- `crates/woi-cli` — `woi-cli` for converting from the terminal
- `scripts/` — `bundle.sh` (app bundle), `conversion-matrix.sh` (every
  offered conversion), `e2e.sh` (real drags; takes over the mouse)
