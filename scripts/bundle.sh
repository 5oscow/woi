#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/env.sh"

PROFILE="release"
for arg in "$@"; do
    case "$arg" in
        --release) PROFILE="release" ;;
        --debug) PROFILE="debug" ;;
        *) echo "usage: $0 [--release|--debug]" >&2; exit 2 ;;
    esac
done

APP="$ROOT/dist/woi.app"

if [ "$PROFILE" = "release" ]; then
    cargo build --release -p woi-app
else
    cargo build -p woi-app
fi

VERSION="$(sed -n '/\[workspace.package\]/,/\[/s/^ *version *= *"\([^"]*\)".*/\1/p' "$ROOT/Cargo.toml" | head -1)"
[ -n "$VERSION" ] || { echo "no [workspace.package] version in Cargo.toml"; exit 1; }

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/assets/woi.icns" "$APP/Contents/Resources/woi.icns"
cp "$ROOT/target.noindex/$PROFILE/woi" "$APP/Contents/MacOS/woi"
chmod +x "$APP/Contents/MacOS/woi"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>app.woi.woi</string>
    <key>CFBundleName</key><string>woi</string>
    <key>CFBundleDisplayName</key><string>woi</string>
    <key>CFBundleExecutable</key><string>woi</string>
    <key>CFBundleIconFile</key><string>woi</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${VERSION}</string>
    <key>CFBundleVersion</key><string>${VERSION}</string>
    <key>LSUIElement</key><true/>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppleEventsUsageDescription</key><string>woi asks Microsoft PowerPoint to save slides as PDF.</string>
    <key>NSPrincipalClass</key><string>NSApplication</string>
    <key>NSHumanReadableCopyright</key><string>Copyright © 2026 5oscow. MIT License.</string>
</dict>
</plist>
PLIST

codesign --force --sign - --timestamp=none "$APP"
codesign --verify --deep --strict "$APP"
echo "built $APP (version $VERSION, $PROFILE)"
