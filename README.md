<p align="center"><img src="assets/woi-icon.png" width="128" alt="woi"></p>

<h1 align="center">woi</h1>

<p align="center"><b>Drag a file, tap a key, drop it on a slice.</b></p>

<p align="center">
  <a href="https://github.com/5oscow/woi-releases/releases/latest"><b>Download for Mac</b></a>
  &nbsp;·&nbsp; macOS 13+ on Apple Silicon &nbsp;·&nbsp; free and open source
</p>

<p align="center">
  <img src="docs/media/demo.gif" width="860" alt="In Finder, a PDF is dragged out and ⌘ tapped: the Tools wheel opens and the PDF is rotated. Then a photo is dragged out and Shift tapped: the Convert wheel opens and the photo is saved as a JPEG next to the original.">
  <br><sub><a href="docs/media/demo.mp4">Watch the demo in full quality (MP4)</a></sub>
</p>

woi is a tiny macOS utility that converts, compresses and moves files with a radial
wheel that appears right under your cursor while you drag. No windows, no Dock icon,
no uploads: everything happens on your Mac.

- **Fully local and private.** woi never connects to the internet. No accounts, no
  telemetry, no analytics. Its log keeps counts and formats only, never file names
  or paths.
- **Near-zero footprint.** When you're not dragging, woi sleeps: no CPU use and about
  50 MB of memory.
- **Never overwrites.** Results are saved next to the original as a new file.

Requires a Mac with Apple Silicon running macOS 13 Ventura or later.

---

## Install

1. Download `woi-<version>.dmg` from the [latest release](https://github.com/5oscow/woi-releases/releases/latest)
   and open it.
2. Double-click **Install woi**. It puts woi in your **Applications** folder (replacing
   an older copy), opens it with the woi menu showing, and ejects the disk image.
3. macOS asks whether to open "Install woi" because it came from the internet; click
   **Open**. woi is signed with a Developer ID and notarized by Apple, so that's the only
   prompt.
4. The woi wheel icon appears in your menu bar. That's it, woi is running.

<p align="center"><img src="docs/media/installer.png" width="560" alt="The woi disk image window: the woi icon circled in marker with a handwritten note saying double-click me, labelled Install woi, above the words Double-click to install."></p>

**Start woi automatically:** open woi's **Settings** and turn on **Launch at login**
(off by default).

**Quit woi:** click the wheel icon in the menu bar → **Quit woi**.

---

## The woi menu

Open woi again while it's already running (double-click it in Applications, or use
Spotlight or Launchpad), or choose **Open woi** from the menu-bar icon. The woi menu
appears in the dead center of your screen: it shows the three wheels and which key opens
each one, with buttons for **Settings** and **Quit woi**.

**Drag a file onto one of its cards** to open that wheel without pressing any key.
**Esc** or clicking anywhere else closes the menu.

<p align="center"><img src="docs/media/menu.png" width="620" alt="The woi menu: a glass panel with the woi logo and three cards, Convert (Shift), Tools (Command) and Actions (Control), with Settings and Quit woi buttons."></p>

## Settings

Open it from the menu-bar icon (**Settings…**, ⌘,) or from the woi menu. Changes apply
right away.

- **Launch at login**: start woi when you log in. Off until you turn it on.
- **Wheel keys**: pick which key (⇧ Shift, ⌘ Command, ⌃ Control or ⌥ Option) opens
  Convert, Tools and Actions. Choosing a key another wheel already uses swaps the two.
- **Save location**: save results next to the original file (the default), or always in
  one folder you choose, such as Downloads. If that folder goes missing, woi goes back
  to saving next to the original.

<p align="center"><img src="docs/media/settings.png" width="420" alt="woi Settings: Launch at login switch, a key picker for each wheel, and the save location choice."></p>

woi needs **no special permissions** to see your drags. macOS only asks once, the first
time you convert a PowerPoint deck (see [Optional extras](#optional-extras)).

---

## How to use

### The basics

1. **Start dragging** a file (or several) from Finder, your desktop, or almost any app.
2. While still holding the mouse button, **tap a modifier key**:

   | Key | Wheel | What it's for |
   |---|---|---|
   | **Shift** ⇧ | **Convert** | Change the file into another format |
   | **Command** ⌘ | **Tools** | Compress, resize, rotate, cut out, merge, zip… |
   | **Control** ⌃ | **Actions** | Copy path, copy or move somewhere, Terminal, AirDrop |

   These are the default keys; you can change them in [Settings](#settings).

   <table>
     <tr>
       <td><img src="docs/media/convert.png" alt="Convert wheel open over Finder while dragging Alfama.heic, hovering JPG: the center reads Convert to JPG."></td>
       <td><img src="docs/media/tools.png" alt="Tools wheel for Itinerary.pdf with Compress, Rotate, Split and Zip, hovering Rotate: the center reads Rotate 90° right."></td>
       <td><img src="docs/media/actions.png" alt="Actions wheel for Sintra.heic with Copy path, Copy, Move, Terminal and AirDrop."></td>
     </tr>
     <tr>
       <td align="center"><b>Convert</b> (Shift)</td>
       <td align="center"><b>Tools</b> (⌘)</td>
       <td align="center"><b>Actions</b> (⌃)</td>
     </tr>
   </table>

3. The wheel appears around your cursor. Move onto a slice; the center of the wheel
   tells you what that slice will do.
4. **Let go of the mouse on the slice.** A small pill shows progress, then the result.
   **Click the pill** to reveal the new file in Finder.

### Opening and closing the wheel

- **Tap** the key (press and release quickly) and the wheel **stays open** for the rest of
  the drag. Use both hands, take your time.
- **Hold** the key, and the wheel stays open only **while you hold it**. Release the key to
  close it. Press it again during the same drag to bring it back.
- Already holding the key when you start dragging? The wheel opens straight away.
- **Changed your mind?** Drop on the **center** of the wheel, or drop anywhere outside
  it. Nothing happens to your file.
- You can switch wheels mid-drag: tap Shift, then ⌘, to swap Convert for Tools.

### Where results go

- New files are saved **next to the original** (or in the folder you picked in
  [Settings](#settings)), e.g. `photo.heic` → `photo.jpg`,
  `photo compressed.jpg`, `photo cutout.png`.
- woi **never overwrites**. If the name is taken, it adds a number: `photo 2.jpg`.
- If the folder is read-only, results go to your **Downloads** folder instead.
- Tools that produce several files (Split, PDF → images, multi-sheet spreadsheets)
  make a folder such as `report pages/`.

### Several files at once

Drag a whole selection. The wheel shows only what applies to **all** of them, and every
file is processed in parallel. Some tools exist only for groups:

- several images → **Make PDF** (one PDF, one page per image)
- several PDFs → **Merge**
- anything, folders included → **Zip** (one archive)

---

## Convert wheel (Shift)

| You drag | You can make |
|---|---|
| **Photos**: JPEG, PNG, HEIC, WebP, TIFF, AVIF, BMP, ICO | each other, PDF |
| **Camera RAW, Photoshop PSD, JPEG XL** | JPEG, PNG, HEIC, TIFF, WebP, AVIF, PDF |
| **SVG** | PNG, JPEG, PDF, WebP, ICO, HEIC, TIFF, AVIF |
| **GIF** | MP4, WebM, PNG, JPEG, WebP, HEIC, TIFF, PDF |
| **PDF** | Word (DOCX), JPEG / PNG (one per page), TXT, RTF |
| **Word, RTF, ODT, DOC** | PDF, DOCX, TXT, HTML, RTF, ODT, DOC |
| **Markdown, TXT, HTML** | PDF, DOCX, TXT, RTF, HTML, Markdown |
| **EPUB** | PDF, DOCX, TXT, RTF |
| **PowerPoint (PPTX, PPT)** | PDF *(needs PowerPoint)* |
| **Excel, XLS, ODS** | XLSX, PDF, CSV, TSV, HTML |
| **CSV, TSV** | XLSX, PDF, TSV/CSV |
| **Subtitles**: SRT, VTT | each other, TXT |
| **Archives**: ZIP, TAR, TAR.GZ, TAR.XZ, TAR.BZ2, 7Z, RAR | ZIP, TAR.GZ, TAR |
| **Video**: MP4, MOV | each other, GIF, MP3, M4A, WAV, WebM*, MKV* |
| **Video**: MKV, WebM, AVI, WMV, MPEG, FLV, 3GP, M4V | MP4, MOV, GIF, MP3, M4A, WebM, MKV, WAV *(needs ffmpeg)* |
| **Audio**: MP3, M4A, WAV, FLAC, AIFF, AAC, OGG, Opus, WMA | M4A, WAV, FLAC, AIFF, MP3*, OGG*, Opus* |

\* needs ffmpeg, see [Optional extras](#optional-extras). The wheel only ever shows what
works on your Mac right now.

Notes:
- Photo rotation from your camera is applied, so nothing comes out sideways.
- Transparent images turned into JPEG or BMP get a white background.
- ICO output is snapped to a standard icon size.

## Tools wheel (⌘)

| Tool | Works on | What it does |
|---|---|---|
| **Cutout** | images | Removes the background, saves a transparent PNG (macOS 14+) |
| **Compress** | every image format, PDF, video | Makes the file smaller (see below) |
| **Half Size** | images | Resizes to 50% |
| **Rotate** | images, PDF | Rotates 90° to the right |
| **Flip** | images | Mirrors horizontally |
| **Clean** | images | Removes location and all other metadata |
| **Split** | PDF | One PDF per page |
| **Mute** | video | Removes the audio track *(needs ffmpeg)* |
| **Extract** | archives | Unpacks next to the archive |
| **Zip** | anything, folders too | Makes a ZIP |
| **Make PDF** | several images | Combines them into one PDF |
| **Merge** | several PDFs | Joins them into one PDF |

**How Compress works per format:**

| Format | Method |
|---|---|
| JPEG, HEIC, WebP, AVIF, TIFF | Re-encoded at a lower quality |
| PNG | Reduced to at most 256 colors with smooth dithering; stays a PNG with transparency |
| GIF | Reduced colors per frame; animation kept |
| BMP | Turned into a lossless PNG |
| ICO | Icon images stored as PNG inside the ICO |
| TIFF (lossless use) | LZW compression |
| SVG | Saved as compressed SVGZ |
| RAW, PSD, JPEG XL | Saved as a HEIC copy |
| PDF | Images inside are re-compressed |
| Video | Re-encoded to H.264 MP4 (MP4, MOV, M4V built in; other video needs ffmpeg) |

If the result wouldn't be at least 5% smaller, woi says **"already as small as it gets"**
and leaves no extra file.

## Actions wheel (⌃)

| Action | What it does |
|---|---|
| **Copy Path** | Copies the full path(s) to the clipboard |
| **Copy** | Asks for a folder, copies the file(s) there |
| **Move** | Asks for a folder, moves the file(s) there |
| **Terminal** | Opens Terminal in the file's folder |
| **AirDrop** | Opens the AirDrop sheet with the file(s) |

---

## Optional extras

woi works out of the box. Two free or common add-ons unlock more:

- **ffmpeg** adds MP3/OGG/Opus audio, WebM/MKV video, video → GIF, many more video input
  formats, and the Mute tool. Install it with [Homebrew](https://brew.sh):
  ```sh
  brew install ffmpeg
  ```
  woi finds it automatically, no restart needed. Without it, audio still converts to
  M4A/WAV/FLAC/AIFF and MP4 ↔ MOV still works, using macOS's own tools.
- **Microsoft PowerPoint** lets woi turn PPTX/PPT into PDF. The first time, macOS asks
  whether woi may control PowerPoint; click **OK**. woi closes PowerPoint again afterwards
  if it opened it.

Not supported yet: Pages, Keynote and Numbers files (the wheel says "No conversions
available").

---

## Troubleshooting

| Problem | Fix |
|---|---|
| "woi can't be opened" | Download the DMG again from the [latest release](https://github.com/5oscow/woi-releases/releases/latest): release builds are signed and notarized. A build you made yourself without a Developer ID needs `xattr -dr com.apple.quarantine /Applications/woi.app`. |
| No wheel appears | Check the wheel icon is in the menu bar. Tap the key *while* the mouse button is still down and the file is moving. |
| The wheel is empty / "No conversions available" | That format isn't supported, or needs ffmpeg/PowerPoint. |
| "already as small as it gets" | The file was already well compressed. Nothing was changed. |
| PowerPoint conversion fails | Open PowerPoint once and close any welcome screen, then try again. Allow woi under System Settings → Privacy & Security → Automation. |
| Want to see what happened | The log is at `~/Library/Logs/woi/woi.log` (no file names are ever recorded). |

**Uninstall:** turn off Launch at login in Settings if you turned it on, quit woi, then
drag `woi.app` to the Trash. Optionally delete `~/Library/Logs/woi` and run
`defaults delete app.woi.woi` to remove its settings. woi stores nothing else.

---

## Building from source

woi is open source under the [MIT License](LICENSE). Contributions are welcome: open an
issue or a pull request. Release builds are published at
[5oscow/woi-releases](https://github.com/5oscow/woi-releases).

Built in Rust on [GPUI](https://github.com/zed-industries/zed) (pinned git revision, see
`crates/woi-app/Cargo.toml`). Project state, architecture and roadmap:
[HANDOFF.md](HANDOFF.md).

You need an Apple Silicon Mac on macOS 13+, the Xcode Command Line Tools and
[rustup](https://rustup.rs) (`rust-toolchain.toml` picks the Rust version). Full Xcode is
not needed: GPUI's `runtime_shaders` compiles Metal shaders at runtime.

```sh
git clone https://github.com/5oscow/woi.git && cd woi
source env.sh              # optional: uses a self-contained .toolchain/ if you made one
cargo test --workspace
scripts/bundle.sh          # release build → dist/woi.app (ad-hoc signed)
open dist/woi.app
scripts/make-dmg.sh        # release build → dist/woi-<version>.dmg (the installer)
```

`cargo run -p woi-app` runs the same resident app during development.

Dev flags on the `woi` binary:

```sh
woi --debug-resident-drop <file> [--slice N] [--kind convert|tools|actions]
                                          # drive one drop through the real app
woi --debug-motion                        # frame-by-frame check of wheel open/close
woi --snapshot .snapshots                 # requires --features snapshot
```

Both scripts sign with the first "Developer ID Application" certificate in your keychain
(hardened runtime), or ad-hoc without one. `make-dmg.sh --notarize` also notarizes and
staples the disk image, using a `notarytool` keychain profile named `woi-notary`.

Scripts: `bundle.sh` (app bundle), `make-dmg.sh` + `dmg/` (installer disk image),
`media/capture.sh` (README screenshots and demo; takes over the screen),
`conversion-matrix.sh` (every offered conversion),
`e2e.sh` (real drags; takes over the mouse), `make-icon.py` + `make-icns.sh` (logo
assets).

Layout:

- `crates/woi-core`: conversion engine and tools (no gpui)
- `crates/woi-mac`: macOS glue via objc2 (no gpui)
- `crates/woi-app`: the `woi` binary (gpui UI, controller, wiring)
- `crates/woi-cli`: `woi-cli` for converting from the terminal

## License

[MIT](LICENSE) © 2026 5oscow
