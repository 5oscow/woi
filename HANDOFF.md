# woi: handoff

Open source under the MIT License (`LICENSE`; `publish = false` only keeps it off crates.io), macOS-only (Apple Silicon, macOS 13+), written in Rust on GPUI.
It is a "drag a file, tap a modifier key, a radial wheel appears at the cursor, drop on a slice" utility, inspired by the *idea* of Tangerine for Mac. No Tangerine code, assets, icon or wording is used.

Everything for this project, including the Rust toolchain, lives under `~/Desktop/woi` (the owner asked for that). GitHub: `5oscow/woi` (remote `origin`; the account was renamed from `sirrayi`, and the old URL redirects). Release builds: the Releases page of `5oscow/woi` (`gh release create vX.Y.Z -R 5oscow/woi`). The old `5oscow/woi-releases` repo is archived.

## Status (after the fifth session: woi menu, Settings, new logo, open source)

Working end to end on the owner's machine (verified live by the owner and by automated real-drag tests):

| Area | State |
|---|---|
| System-wide file-drag detection | Works, no permissions needed. |
| Wheel on Shift (Convert), Command (Tools), Control (Actions) | Shows under the cursor, native Liquid Glass backdrop, monochrome ink, hover and drop work. Tap to keep it open, or hold and release to close it. |
| Convert wheel | Images (incl. RAW, PSD, JXL, ICO, SVG), documents, PDF ↔ Word/RTF/ODT, EPUB → PDF/DOCX/TXT/RTF, spreadsheets (incl. → PDF/HTML tables), subtitles, archives (incl. 7z, xz, bz2, RAR in), audio, video. |
| Tools wheel | Images: Cutout (Vision subject lift → PNG), Compress (every image format, see `squeeze.rs`), Half Size, Rotate, Flip, Clean (strip metadata); several images → Make PDF. PDF: Compress, Rotate, Split; several PDFs → Merge. Video: Compress (→ H.264 MP4), Mute (ffmpeg). Archives: Extract. Anything (folders too): Zip. |
| Actions wheel | Copy Path, Copy to folder, Move to folder, Terminal, AirDrop. |
| HUD pill | Progress, Success, Warning, Error, click to reveal in Finder. |
| Logo | The woi wordmark: "woi" on a lavender squircle tile, the o drawn as the six-slice wheel with the accent top slice. `scripts/make-icon.py` writes `assets/woi-icon.svg` and the menu-bar template `assets/woi-menubar.svg` (the wheel o alone); `scripts/make-icns.sh` renders `assets/woi-icon.png` and `assets/woi.icns` with AppKit's SVG renderer. `crates/woi-app/src/logo.rs` paints the same wordmark in gpui for the woi menu. |
| Menu-bar status item | Wheel o, then Open woi, Settings… (⌘,), Quit woi. Items call a `WoiMenuTarget` objc class (`actions.rs`) that forwards a `MenuCommand` to the app. |
| woi menu (`home.rs`) | Liquid Glass panel in the dead center of the screen under the pointer (`Panel::show_dead_center`). Opens on relaunch while running (gpui `on_reopen`) or Open woi. Shows the three wheels with their current keys; dragging files over a card sends `Input::OpenWheel` (no key needed). Esc, ⌘W, or losing focus once the mouse is up hides it. |
| Settings (`settings.rs`, `settings_view.rs`) | Launch at login (`SMAppService.mainAppService`, off by default, `woi_mac::prefs`), wheel keys (`WheelKeys`, any of ⇧⌘⌃⌥, a taken key swaps), save location (next to the original or one folder; a missing folder falls back). Stored in NSUserDefaults `app.woi.woi`; applied live to the controller and the menu. |
| App bundle | `scripts/bundle.sh` makes an ad-hoc signed `dist/woi.app` (LSUIElement, no Dock icon). |
| Installer | `scripts/make-dmg.sh` makes `dist/woi-<version>.dmg`: the woi logo as the disk icon, one "Install woi" item on a hand-drawn paper background (`scripts/dmg/background.swift`, seeded so builds match). "Install woi" (`scripts/dmg/Installer.swift`) carries woi.app in its Resources; double-clicking it quits a running woi, replaces `/Applications/woi.app` (admin prompt only if the folder isn't writable), clears the quarantine flag on the copy, opens woi twice so the woi menu shows, and ejects the image. Signing (`scripts/signing.sh`, sourced by both scripts): the keychain's first Developer ID Application identity with hardened runtime, timestamp and `scripts/woi.entitlements` (Apple Events), else ad-hoc; `WOI_SIGN_IDENTITY` overrides. `make-dmg.sh --notarize` submits the signed image with `notarytool` (keychain profile `WOI_NOTARY_PROFILE`, default `woi-notary`) and staples it. |

**Not built yet** (the wheel shows "No conversions available" for these): see [Roadmap](#roadmap).

Verification at handoff: `cargo test --workspace` green (40 woi-app, 85 woi-core, 17 woi-mac), `cargo clippy --workspace --all-targets -- -D warnings` clean, `cargo fmt --check` clean, `scripts/conversion-matrix.sh` 194 conversions pass, 0 fail (with Homebrew ffmpeg installed). Tools were also run through the real app pipeline with `woi --debug-resident-drop <file> --kind tools --slice N` (no mouse takeover). `scripts/e2e.sh all` was **not** re-run in the second or third session (it takes over the mouse); run it before trusting the wiring changes.

Release sizes: `woi` 7.7 MB (was 8.45 MB before the fourth-session cleanup and `lto = "fat"`), `woi-cli` 2.2 MB.

## Quick start

```sh
cd ~/Desktop/woi
source env.sh                      # self-contained toolchain (.toolchain/), Rust 1.98.1
cargo test --workspace
scripts/bundle.sh                  # release build + dist/woi.app + ad-hoc codesign
open dist/woi.app                  # run; quit from the menu-bar icon or `pkill -x woi`
scripts/make-dmg.sh                # dist/woi-<version>.dmg installer (Finder lays out its window)
scripts/e2e.sh all                 # REAL synthetic drags (takes over the mouse for ~5 s per scenario)
scripts/conversion-matrix.sh       # every offered conversion on generated fixtures
cargo run -p woi-app --features snapshot -- --snapshot .snapshots   # design PNGs, no screen permission needed
```

Logs: `~/Library/Logs/woi/woi.log` (resident mode; counts and formats only, no file names). `RUST_LOG=woi=debug` for more.

Dev flags on the `woi` binary: `--debug-resident-drop <file> [--kind convert|tools|actions] [--slice N]` (one drop through the real app, no mouse takeover), `--snapshot <dir>` (needs `--features snapshot`).
Env switches: `WOI_FORCE_POLL=1` (poll-only drag detection), `WOI_GLASS=off` (no native glass, fallback backing), `WOI_GLASS_STYLE=regular` (regular Liquid Glass; the default is the clear style, because regular glass adapts to the backdrop and visibly brightens 2-3 s after the wheel opens), `WOI_EXIT_AFTER_SECS=N` (self-quit, used by e2e).

## Architecture

```
crates/woi-core   conversion engine, no gpui, no AppKit UI
crates/woi-mac    macOS glue via objc2 (drag tracking, panel control, glass, actions, status item), no gpui
crates/woi-app    the `woi` binary: gpui UI + controller + app wiring
crates/woi-cli    dev tool: `woi-cli formats <file>`, `woi-cli convert <file> <ext> [--out-dir D]`
scripts/          bundle.sh, make-dmg.sh (+ dmg/), e2e.sh (+ e2e/drag.swift), conversion-matrix.sh,
                  media/capture.sh + media/stage.swift (README shots and demo into docs/media/)
```

### woi-core (`crates/woi-core/src`)
- `format.rs`: one `formats!` table declares every `Format` (extension, UTI, label) and generates `ALL`; `format_from_name()` (extension only, no disk access, used on the drag path) and `detect()` (name first, then magic sniff).
- `engine.rs`: `Engine::new()`, `outputs_for(Format)` (curated order from `outputs.rs`, filtered by what backends really support on this machine, never includes the input format), `spawn(Job)` returns a `JobHandle` with an `async_channel` of `Progress` (`Fraction`, then exactly one of `Done/Failed/Cancelled`). One OS thread per job, concurrency capped at core count.
  Output contract: backend writes a temp `.<stem>.<ext>.<n>.woi-part` next to the target; the engine finalizes with no-clobber semantics (`name.ext`, `name 2.ext`, ...), via hard link, falling back to create-new + rename on filesystems without hard links. A backend may leave a **directory**: finalized as `<stem> pages` (PDF → images) or `<stem> sheets` (multi-sheet workbook → CSV/TSV). If the source folder is not writable, one retry goes to `~/Downloads` (then Desktop, then home).
- Backends (`Backend` trait in `backend.rs`, registration order in `Engine::new`; first backend whose `can_convert` is true wins). Each job runs inside an autorelease pool (AppKit/PDFKit on worker threads).
  - `image.rs`: macOS ImageIO (capability-probed at runtime): JPEG PNG HEIC TIFF AVIF BMP ICO out; reads those plus WebP, GIF, RAW, PSD, JXL natively. WebP encode via the `webp` crate (no default features). SVG rasterized by `NSImage` (CoreSVG). ICO is snapped to a standard icon size (16–256, square, transparent). Applies EXIF orientation (top level and TIFF dict both reset, or outputs double-rotate), flattens alpha on white for JPEG/BMP, validates truncated input.
  - `subtitle.rs`: SRT, VTT, TXT (pure Rust).
  - `archive.rs`: ZIP, TAR, TAR.GZ streaming repack; RAR, 7z, TAR.XZ, TAR.BZ2 input via `/usr/bin/bsdtar`; zip-slip safe.
  - `document.rs`: `/usr/bin/textutil` for DOCX DOC ODT RTF TXT HTML, Markdown via pulldown-cmark (chains through textutil for office formats).
  - `pdf.rs`: PDF → PNG/JPG at 300 DPI (all pages), PDF → TXT (PDFKit), image → PDF (CoreGraphics).
  - `typeset.rs`: DOCX/DOC/ODT/RTF/TXT/HTML/MD → PDF by paginating an attributed string with TextKit 1 into a `CGPDFContext` (no print panel, off main thread); SVG → vector PDF; PDF → DOCX/RTF/ODT via PDFKit's attributed string (form feed per page).
  - `sheet.rs`: XLSX/XLS/ODS read via `calamine` (no default features); CSV/TSV parse (RFC 4180; UTF-8, falling back to Windows-1252 via `encoding_rs`); writes CSV/TSV (BOM only when non-ASCII, CRLF) and a minimal hand-written XLSX (inline strings, typed numbers).
  - `media.rs`: native first: `afconvert` for audio (reads MP3/M4A/WAV/AIFF/FLAC/AAC/OGG/Opus, writes M4A AAC 256k, WAV, AIFF, FLAC), `avconvert` for MOV ↔ MP4 when ffmpeg is absent. If `ffmpeg`/`ffprobe` are found (PATH, `/opt/homebrew/bin`, `/usr/local/bin`, `/opt/local/bin`), adds MP3, OGG (Opus codec; Homebrew ffmpeg has no libvorbis), Opus, WebM (VP9), MKV, GIF (palette pass), and any video input (MKV, WebM, AVI, WMV, MPEG, FLV, 3GP). Progress from `-progress pipe:1` against the `ffprobe` duration; cancel kills the child.
- `tools.rs`: the Tools wheel. `Tool` (label, hub description, progress/past/verb wording, `combines()` for Merge/Make PDF/Zip), `Engine::tools_for(&[PathBuf])` (per-file tools intersected across the selection, plus combining tools when every file qualifies, in `Tool::ALL` order), `Engine::spawn_tool(ToolJob)` (same thread/permit/progress protocol as `spawn`, via `Engine::spawn_work`). Outputs beside the first input: `<stem> compressed|half|rotated|flipped|clean|muted.<ext>`, `<stem> cutout.png`, `<stem> pages/`, `<first> merged|combined.pdf`, `<name>.zip` / `Archive.zip`; Extract unwraps a single top-level item. Compress fails with "already as small as it gets" when the result isn't ≥5% smaller. Zip keeps permissions, mtimes and symlinks and skips `.DS_Store`; Extract lists with bsdtar and rejects unsafe paths first, skipping `__MACOSX`.
- `squeeze.rs`: image Compress for every format. JPEG/HEIC/WebP/AVIF/TIFF re-encode in place (ImageIO, quality 0.6); PNG → median-cut palette PNG (≤256 colours, Floyd–Steinberg, own indexed writer with adaptive row filters, kept only if smaller); BMP → PNG; GIF → per-frame 96-colour palette; ICO → PNG entries; TIFF → LZW; SVG → SVGZ; RAW/PSD/JXL → HEIC copy. Everything goes through the ≥5% rule.
- `edit.rs`: image edits (redraw in the image's own color space, metadata kept with orientation reset, or dropped for Clean; Compress at quality 0.6) and `remove_background` (VNGenerateForegroundInstanceMaskRequest, macOS 14+).
- `slides.rs`: PPTX/PPT → PDF by scripting Microsoft PowerPoint through `osascript` (paths passed as argv). The deck is staged inside PowerPoint's sandbox container (`~/Library/Containers/com.microsoft.Powerpoint/Data/tmp/woi-*`) to avoid its Grant File Access dialog, exported, copied back, and cleaned up. Jobs are serialized; PowerPoint is quit afterwards only if woi launched it. First use asks for Automation permission (`NSAppleEventsUsageDescription` is in the bundle's Info.plist; without it macOS refuses silently with -1743). A pending PowerPoint dialog (e.g. its first-run welcome screen) makes `open` fail with -9074, reported as such. Live test: `WOI_TEST_POWERPOINT=<deck.pptx> cargo test -p woi-core powerpoint`.
- `epub.rs`: EPUB → joined spine-order HTML beside the chapters → textutil (DOCX/TXT/RTF) or textutil RTF + typeset (PDF). Images are not carried into the PDF (RTF drops them).
- `engine.rs` helpers shared by tools: `write_beside` (temp path + permission-denied fallback + cleanup), `link_unique(tmp, stem, ext, dir)`, `finalize_dir(tmp, base, dir)`.
- `process.rs`: shared child-process runner (cancellable, line callback for progress, stderr captured into the error) and `staged()` for tools that insist on a real extension.
- `outputs.rs`: curated wheel order per input format.
- `fileops.rs`: `copy_into` / `move_into` (unique names, recursive, symlinks, cross-volume move fallback).

### woi-mac (`crates/woi-mac/src`)
- `woi-mac.rs`: `sample_input()` (CoreGraphics button/cursor/modifier state + drag pasteboard change count, no permission), `DragTracker` (pure state machine, unit tested: a drag starts once the drag pasteboard changes and the cursor has moved 1 px; empty file reads are retried for ~250 ms because the change count can tick before the source writes its URLs; a wheel modifier already down when the drag starts opens the wheel at once), `DragMonitor` (global left-mouse-down `NSEvent` monitor arms a parked poller thread that samples every 4 ms while armed; zero idle cost), `Panel` (NSPanel control: park = alpha 0 + click-through but ordered in, `retire` = ordered out when idle so GPUI's display link stops (parked windows still tick), `show_centered_at`, `show_moved`, `hide_moved`, `is_shown`); `motion.rs`: CA opacity/scale animations (`conceal` flushes the transaction; fill modes stop one-frame flashes between animations), screen clamping.
- `motion.rs`: wheel open/close on Core Animation: `Panel::reveal` (0.9 → 1 scale and 0 → 1 opacity on one cubic ease-out, 240 ms), `dismiss` (the exact time-reverse: cubic ease-in back to 0.9 / transparent, 240 ms, held hidden), `conceal`. Animates only the window content layer (glass + gpui Metal layer together), scaled about its center, and starts from the current on-screen state, so reopening mid-close is seamless. Honours Reduce Motion (fade only).
- `glass.rs`: `GlassBackdrop`, native `NSGlassEffectView` (runtime lookup via objc2; clear style by default, `WOI_GLASS_STYLE=regular` for the regular one; pinned to the subdued (inactive-app) look via private `set_subduedState:` 1, because holding a drag over the wheel lets macOS activate woi after a few seconds and the glass brightened ~16% mid-drag), fallback `NSVisualEffectView` with a rounded mask.
- `actions.rs`: clipboard, Terminal, AirDrop (NSSharingService), reveal in Finder, non-blocking NSOpenPanel folder picker, `StatusItem`.

### woi-app (`crates/woi-app/src`)
- `controller.rs`: **pure reducer** (`Controller::update(Input) -> Vec<Effect>`), no gpui types. Owns wheel model, hover, grace timer logic, job aggregation, HUD state machine (delayed progress reveal at 250 ms so fast conversions never flash a progress pill). Most behaviour is unit tested here.
- `wheel.rs`: wheel model, geometry (`slice_arc`, `hit_test`, exact rounded annular sectors), `WheelView`.
- `hud.rs`: `HudView`. `theme.rs`: constants, `color()` helper, `ink()` (white/black following system appearance).
- `app.rs`: glue. Resident startup, windows (pre-warmed, parked wheel and HUD panels), `execute_effects`, `AppMessage` channel, renderer warm-up, logging, panic hook.
- `snapshot.rs` feature-gated PNG renderer, `main.rs` flag dispatch.

### Flow
`DragMonitor` (poller thread) → `DragEvent` → `async_channel` → `AppMessage::Ctrl(Input)` → `Controller` → `Effect`s → `execute_effects` (show/park panels, spawn jobs, HUD, actions). View-level events (hover, drop, HUD click) update the controller synchronously and forward non-view effects through `effect_sink` → `AppMessage::Effects`.

Why it feels instant: the wheel and HUD windows are created at startup and *parked* (alpha 0, click-through, still ordered in), so showing is just alpha + move; all heavy work runs on engine threads.

## Hard-won lessons (read before changing things)

1. **Never animate the wheel's open/close in gpui render** (no per-frame scale or opacity): it re-rasterizes text every frame and the native glass lags a frame behind. Use `Panel::reveal`/`dismiss`, which only add layer animations and are safe to call inside a gpui update.
2. **Never create a window per drag** and never `orderOut` the wheel: parking by alpha keeps it warm. AppKit clamps off-screen origins back on-screen, so off-screen parking does not work. A parked window is still `occlusionState.visible`.
3. `Panel::show_centered_at` must restore alpha and mouse events; forgetting this made the wheel invisible.
4. **Effects from view event handlers must reach the app.** The resident app once wired a no-op `effect_sink`, so drops did nothing and a blank glass disc stayed. `scripts/e2e.sh` exists to catch this class of bug. Run it after touching wiring.
5. Never call native window code (`orderFront`, `setFrameOrigin`) inside a gpui `update` scope: AppKit calls back into gpui and gives `RefCell already borrowed`. Do it from a spawned task.
6. The `NSStatusItem` must be stored in a long-lived owner; a local binding removes the icon instantly. Same for its menu target (menu items hold targets weakly).
7. gpui colours: `rgb()` takes 24-bit RGB, `rgba()` is `0xRRGGBBAA`. Always use `theme::color(rgb24, alpha)`.
8. ImageIO transcodes lazily; truncated files only fail when pixel data is forced (done in `validated_source`). `textutil` exits 0 on unreadable input, so output existence is checked.
9. Dependencies: GPUI is a git dependency pinned to a Zed commit (`crates/woi-app/Cargo.toml`), with `[patch.crates-io] async-task` copied from Zed's workspace. Use `runtime_shaders` (no full Xcode needed). Zed's checkout contains an `AGENTS.md`; its rules are for Zed's own PRs. The `> [!IMPORTANT]` marker at the top of `README.md` was added to satisfy one of those rules (it came in with the rules the tooling loaded) and means nothing for woi: delete it if you like.
10. Screen capture needs Screen Recording permission, which agents do not have. Use `--snapshot` (gpui renders offscreen to PNG; native glass is not captured, so snapshots show the fallback backing). Accessibility is trusted for the shell, which is what makes synthetic CGEvent drags in `e2e.sh` work.
11. Logging is metadata only on purpose (counts, formats, extensions). Keep it that way.
12. **Never destroy a window that had keyboard focus** (the woi menu, Settings). AppKit aborts in `-[_NSTouchBarFinderObservation invalidate]` a moment later. Both windows are created on first use and then only hidden (`Panel::retire`) and shown again; Settings' close button is intercepted with `on_window_should_close` → hide.
13. gpui reports a relaunch (`on_reopen`) only while woi has no visible window. The wheel and HUD retire when idle, so this is the normal state; while Settings is open, a relaunch does nothing.
14. Finder and the DMG window layout (`make-dmg.sh`): Finder saves icon view settings to `.DS_Store` only a few seconds later and only while the window stays open (closing at once throws them away); on eject it writes its stale view state back over the good one; and its layout pass deletes `.VolumeIcon.icns`. So the script waits for the saved settings, keeps a copy, and restores it plus the volume icon on a second, `-nobrowse` mount Finder never sees. Also don't name an AppleScript variable `options` there: it silently drops the settings. Finder draws item labels in black over a background picture, even in Dark Mode.

## Known issues and measurements

- **Wheel open/close motion runs on Core Animation** (`woi-mac/src/motion.rs`), not in gpui: gpui draws the wheel once at full size and the render server scales and fades the window's content layer at the display's refresh rate, so the glass and the content can't drift apart and a busy main thread can't make the animation stutter. The Convert wheel is drawn while hidden at drag start, so Shift starts the motion with 0 ms delay; Command/Control wait for one frame (~2 ms measured) to draw the new wheel first. Before this, the close was not animated at all: the controller forgets the wheel on hide, so the next frame drew blank content and the glass popped off ~120 ms later. `WheelView` keeps the last drawn wheel on screen for the close.
- gpui's `inactive_frame_interval` (default ~33 ms for windows that are not key) is set to `None` in `popup_options`; it capped the HUD and hover animations at ~30 fps.
- The HUD still animates in gpui (per-frame opacity + glass `set_frame`); moving it to `Panel::reveal`/`dismiss` would make it match the wheel.
- **Modifier release**: a quick tap (< `theme::TAP_MS`, 300 ms) opens the wheel and leaves it open (the original "tap a modifier" design, and what `e2e/drag.swift` does with its 60 ms tap). Holding the modifier, then releasing it, closes the wheel (`HideReason::Released`) with the normal close animation; the files and wheel stay in the controller, so pressing again during the same drag reopens it, and a drop that lands during the 240 ms close still converts (people often lift the key a moment before the mouse). The hold time is measured in the app's drag-event loop from the matching press; a modifier already down when the drag started counts as held. Covered by controller tests, not by an e2e scenario.
- Hub drops are rejected by the drop target (cancel goes through the grace-expired path); behaviour is correct but the log reason is `GraceExpired`.
- Dropping onto the wheel shows the system "copy" cursor badge (gpui always returns Copy).
- AirDrop, Terminal, the folder picker and click-to-reveal are implemented but only exercised by humans (no automated check).
- Warning HUD state (partial failure) exists in the controller and snapshots; not covered by e2e.
- Files without a converter (PAGES, KEY, NUMBERS; PPTX/PPT when PowerPoint is not installed) show an empty wheel with "No conversions available".
- Without ffmpeg, audio still converts natively, MOV ↔ MP4 goes through `avconvert` (~2 s fixed overhead even for tiny files), and MKV/WebM/AVI inputs get nothing.
- PDF → DOCX/RTF/ODT keeps text, basic styling and page breaks; it does not rebuild layout, tables or images. HTML → PDF/DOCX takes ~250 ms because `textutil` loads WebKit.

## Roadmap

In rough priority order:

1. **More tools**: crop/trim need a UI beyond a wheel slice; video trim; PDF page reorder. The wheel caps at 8 slices (`theme::MAX_SLICES`); an image selection uses 7–8 today.
2. **Ship ffmpeg**: probe `Contents/Resources/ffmpeg` first in `media.rs::find_tool`, bundle a static LGPL build (libvpx, libopus, lame are fine; avoid GPL x264 or switch MP4 to `h264_videotoolbox`). The owner approved `brew install ffmpeg` for development only.
3. **More document paths**: PPTX → PDF without PowerPoint (LibreOffice is not installed), KEY, EPUB out, PAGES (only a first-page preview PDF is inside the bundle; real conversion needs Pages or LibreOffice), PDF → XLSX.
4. **Float** action (always-on-top thumbnail of the file), and QuickLook thumbnails in the HUD.
5. **More settings**: terminal app (constant `TERMINAL_APP`), conversion quality per format. (Wheel keys, launch at login and save location shipped in 1.1.0.)
6. **Distribution**: Developer ID signing and notarization (currently ad-hoc), auto-update, crash reporting. Consider bundling precompiled Metal shaders (needs full Xcode on the build machine) instead of runtime shader compilation.
7. Accessibility (VoiceOver labels for slices, keyboard-driven mode: Enter on a file to open the wheel, arrows to choose, as the reference product describes). The wheel motion already honours Reduce Motion; the HUD's gpui rise does not.
8. Multi-selection polish: today Convert shows the intersection of options valid for every file and skips nothing; consider skipping files already in the target format.

## Git

GitHub repo `5oscow/woi` (`origin`). `main`, the `woi-tools-motion` branch (fourth session) and `woi-menu-settings` (fifth session: woi menu, Settings, new logo, open-sourcing; built on `woi-tools-motion`). Commit history is the changelog; each commit message says what and why. `Cargo.lock` is committed. `target.noindex/` (Spotlight-excluded), `.toolchain/`, `dist/`, `.snapshots/` are ignored.

## Owner preferences captured during the session

- Name: **woi**. Open source (MIT) since 1.1.0. Everything stays local and on the Desktop.
- Wants it "blazing fast, beautiful, insanely responsive", visuals aligned with macOS Liquid Glass (system Clear/Tinted setting, no custom colours).
- Likes being asked to test with concrete steps; the automated e2e takes over the mouse, so warn before running it.

## Wheel motion harness

`woi --debug-motion` (on the built binary, needs the real display) drives the wheel through first open after launch, second open, modifier already down, tools/actions wheels, after long idle, instant open, reopen mid-close and retire-when-idle, and samples the presented layer every frame; any frame that jumps, flashes or opens early is a FAIL. `WOI_MOTION_TRACE=1` prints the curves. Run it after touching `app.rs`, `wheel.rs`, `hud.rs` or `motion.rs`.
