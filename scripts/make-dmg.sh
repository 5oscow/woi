#!/bin/bash
# Builds dist/woi-<version>.dmg: a disk image with the woi logo as its icon
# whose window holds a single "Install woi" item on a hand-drawn paper
# background (scripts/dmg/background.swift).
# Double-clicking it installs woi into /Applications and opens it (see
# scripts/dmg/Installer.swift). Needs Xcode's swiftc and SetFile, and lets
# Finder lay out the window (macOS may ask once to allow controlling Finder).
#
# Signing: see scripts/signing.sh (Developer ID when the keychain has one).
# --notarize also sends the finished image to Apple's notary service and
# staples the ticket, using the notarytool keychain profile named by
# WOI_NOTARY_PROFILE (default "woi-notary"); it needs a Developer ID.
set -euo pipefail

NOTARIZE=0
for arg in "$@"; do
    case "$arg" in
        --notarize) NOTARIZE=1 ;;
        *) echo "usage: $0 [--notarize]" >&2; exit 2 ;;
    esac
done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VOLUME="woi"
INSTALLER="Install woi.app"
MOUNT="/Volumes/$VOLUME"
WORK="$(mktemp -d)"
ATTACHED=0
cleanup() {
    [ "$ATTACHED" = 1 ] && { hdiutil detach "$MOUNT" -quiet 2>/dev/null || true; }
    rm -rf "$WORK"
}
trap cleanup EXIT

source "$ROOT/scripts/signing.sh"
if [ "$NOTARIZE" = 1 ] && [ "$WOI_SIGN_IDENTITY" = "-" ]; then
    echo "--notarize needs a Developer ID Application certificate in the keychain" >&2
    exit 1
fi

"$ROOT/scripts/bundle.sh" --release
VERSION="$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$ROOT/dist/woi.app/Contents/Info.plist")"
DMG="$ROOT/dist/woi-$VERSION.dmg"

if [ -d "$MOUNT" ]; then
    echo "a volume named \"$VOLUME\" is mounted; eject it first" >&2
    exit 1
fi

# the installer app, carrying woi.app
swiftc -O "$ROOT/scripts/dmg/Installer.swift" -o "$WORK/installer"
swiftc -O "$ROOT/scripts/dmg/background.swift" -o "$WORK/background"
STAGE="$WORK/stage"
APP="$STAGE/$INSTALLER"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$STAGE/.background"
cp "$WORK/installer" "$APP/Contents/MacOS/Install woi"
cp "$ROOT/assets/woi.icns" "$APP/Contents/Resources/woi.icns"
ditto "$ROOT/dist/woi.app" "$APP/Contents/Resources/woi.app"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>app.woi.installer</string>
    <key>CFBundleName</key><string>Install woi</string>
    <key>CFBundleDisplayName</key><string>Install woi</string>
    <key>CFBundleExecutable</key><string>Install woi</string>
    <key>CFBundleIconFile</key><string>woi</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${VERSION}</string>
    <key>CFBundleVersion</key><string>${VERSION}</string>
    <key>LSUIElement</key><true/>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSHumanReadableCopyright</key><string>Copyright © 2026 5oscow. MIT License.</string>
</dict>
</plist>
PLIST
sign_code "$APP"
codesign --verify --deep --strict "$APP"

# window background (1x + 2x in one TIFF)
"$WORK/background" "$WORK/bg.png" 1 "$VERSION"
"$WORK/background" "$WORK/bg@2x.png" 2 "$VERSION"
tiffutil -cathidpicheck "$WORK/bg.png" "$WORK/bg@2x.png" -out "$STAGE/.background/background.tiff" 2>/dev/null

# writable image → lay out in Finder → compressed read-only image
hdiutil create -quiet -ov -srcfolder "$STAGE" -volname "$VOLUME" -fs HFS+ \
    -format UDRW "$WORK/rw.dmg"

hdiutil attach -quiet -readwrite -noverify -noautoopen -mountpoint "$MOUNT" "$WORK/rw.dmg"
ATTACHED=1
SetFile -a V "$MOUNT/.background"

osascript <<APPLESCRIPT
tell application "Finder"
    tell disk "$VOLUME"
        open
        set theWindow to container window
        set current view of theWindow to icon view
        set toolbar visible of theWindow to false
        set statusbar visible of theWindow to false
        set sidebar width of theWindow to 0
        set bounds of theWindow to {200, 140, 840, 568}
        set viewOptions to icon view options of theWindow
        set arrangement of viewOptions to not arranged
        set icon size of viewOptions to 128
        set text size of viewOptions to 13
        set label position of viewOptions to bottom
        set background picture of viewOptions to file ".background:background.tiff"
        set position of item "$INSTALLER" of theWindow to {320, 168}
        update without registering applications
        -- Finder writes these to .DS_Store a moment later, and only while
        -- the window stays open; closing early throws them away
        delay 4
        close
    end tell
end tell
APPLESCRIPT

# wait until Finder has saved the icon view settings (background picture,
# 128 pt icons) to .DS_Store
saved() {
    /usr/bin/python3 -I - "$MOUNT/.DS_Store" <<'PY' 2>/dev/null
import plistlib, sys
data = open(sys.argv[1], "rb").read()
at = data.find(b"icvpblob")
if at < 0:
    sys.exit(1)
size = int.from_bytes(data[at + 8:at + 12], "big")
view = plistlib.loads(data[at + 12:at + 12 + size])
sys.exit(0 if view.get("backgroundType") == 2 and view.get("iconSize") == 128 else 1)
PY
}
for _ in $(seq 1 60); do
    saved && break
    sleep 0.5
done
saved || { echo "Finder did not save the window layout" >&2; exit 1; }

# Finder writes its own stale view state back when the disk ejects, so keep
# the good .DS_Store, then put it back (and add the woi logo as the disk
# icon, which Finder's pass also removes) on a mount Finder never sees
cp "$MOUNT/.DS_Store" "$WORK/DS_Store"
hdiutil detach -quiet "$MOUNT"
hdiutil attach -quiet -readwrite -noverify -noautoopen -nobrowse -mountpoint "$MOUNT" "$WORK/rw.dmg"
cp "$WORK/DS_Store" "$MOUNT/.DS_Store"
cp "$ROOT/assets/woi.icns" "$MOUNT/.VolumeIcon.icns"
SetFile -a V "$MOUNT/.VolumeIcon.icns"
SetFile -a C "$MOUNT"
rm -rf "$MOUNT/.fseventsd" "$MOUNT/.Trashes"
sync
hdiutil detach -quiet "$MOUNT"
ATTACHED=0
rm -f "$DMG"
hdiutil convert -quiet "$WORK/rw.dmg" -format UDZO -imagekey zlib-level=9 -o "$DMG"

if [ "$WOI_SIGN_IDENTITY" != "-" ]; then
    codesign --force --sign "$WOI_SIGN_IDENTITY" --timestamp "$DMG"
fi
if [ "$NOTARIZE" = 1 ]; then
    xcrun notarytool submit "$DMG" --keychain-profile "${WOI_NOTARY_PROFILE:-woi-notary}" --wait
    xcrun stapler staple "$DMG"
    spctl --assess --type open --context context:primary-signature --verbose "$DMG"
fi

# the .dmg file's own Finder icon (local nicety: downloads drop it; the
# mounted disk keeps the woi icon either way)
cat > "$WORK/seticon.swift" <<'SWIFT'
import AppKit
let args = CommandLine.arguments
NSWorkspace.shared.setIcon(NSImage(contentsOfFile: args[1]), forFile: args[2], options: [])
SWIFT
swiftc -O "$WORK/seticon.swift" -o "$WORK/seticon" 2>/dev/null
"$WORK/seticon" "$ROOT/assets/woi.icns" "$DMG"

echo "built $DMG ($(du -h "$DMG" | cut -f1 | tr -d ' '), $(signing_summary)$([ "$NOTARIZE" = 1 ] && echo ", notarized"))"
shasum -a 256 "$DMG"
