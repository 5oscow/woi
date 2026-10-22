> [!IMPORTANT]
> Remove this line to confirm you've reviewed this PR before submitting.

# woi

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
cargo run -p woi-app
```

The `woi` binary opens a spike window: a transparent, borderless,
non-activating popup centered on the cursor that is a file drop target. It
quits after 60s or on Escape / Cmd-Q.

## Layout

- `crates/woi-core` — conversion engine (no gpui dependency)
- `crates/woi-mac` — macOS platform glue via objc2 (no gpui dependency)
- `crates/woi-app` — `woi` binary (gpui + gpui_platform)
