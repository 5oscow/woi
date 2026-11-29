#!/bin/bash
# Renders assets/woi-icon.svg into assets/woi.icns (and assets/woi-icon.png).
# Uses AppKit's own SVG renderer through a tiny Swift script; needs Xcode's swift.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

cat > "$WORK/render.swift" <<'SWIFT'
import AppKit
let args = CommandLine.arguments
guard let image = NSImage(contentsOfFile: args[1]) else { fatalError("cannot read \(args[1])") }
let size = Int(args[3])!
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
NSGraphicsContext.current?.imageInterpolation = .high
image.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[2]))
SWIFT

swiftc -O "$WORK/render.swift" -o "$WORK/render" 2>/dev/null
"$WORK/render" "$ROOT/assets/woi-icon.svg" "$ROOT/assets/woi-icon.png" 1024

SET="$WORK/woi.iconset"
mkdir -p "$SET"
for size in 16 32 128 256 512; do
    "$WORK/render" "$ROOT/assets/woi-icon.svg" "$SET/icon_${size}x${size}.png" "$size"
    "$WORK/render" "$ROOT/assets/woi-icon.svg" "$SET/icon_${size}x${size}@2x.png" "$((size * 2))"
done
iconutil -c icns "$SET" -o "$ROOT/assets/woi.icns"
echo "wrote assets/woi.icns and assets/woi-icon.png"
