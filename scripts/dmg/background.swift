// Renders the woi disk-image window background.
// usage: background <out.png> <scale> <version>
//
// A sheet of warm notebook paper: dot grid and fine grain, the installer
// icon circled by hand in marker, a scribbled note and arrow, and a strip of
// lavender washi tape under the icon where Finder draws the "Install woi"
// label (Finder draws that label in black over a background picture, in
// Light and Dark Mode alike). Every hand-drawn wobble comes from a
// fixed seed, so builds are reproducible.
//
// Canvas is 640 x 400 points, top-left origin; the icon sits centred at
// (320, 168).

import AppKit

let args = CommandLine.arguments
let scale = CGFloat(Double(args[2])!)
let version = args[3]
let size = CGSize(width: 640, height: 400)
let iconCenter = CGPoint(x: 320, y: 168)

let paper: UInt32 = 0xF6F2E9
let ink: UInt32 = 0x221C55
let marker: UInt32 = 0x5E50D8
let tape: UInt32 = 0xB2A8FF

func hex(_ value: UInt32, _ alpha: CGFloat = 1) -> NSColor {
    NSColor(
        srgbRed: CGFloat((value >> 16) & 0xFF) / 255,
        green: CGFloat((value >> 8) & 0xFF) / 255,
        blue: CGFloat(value & 0xFF) / 255,
        alpha: alpha)
}

/// Deterministic randomness (xorshift).
struct Seeded {
    var state: UInt64
    mutating func next() -> CGFloat {
        state ^= state << 13
        state ^= state >> 7
        state ^= state << 17
        return CGFloat(state % 1_000_000) / 1_000_000
    }
    mutating func range(_ low: CGFloat, _ high: CGFloat) -> CGFloat { low + (high - low) * next() }
}
var random = Seeded(state: 0x5EED_0F_301)

let rep = NSBitmapImageRep(
    bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale),
    pixelsHigh: Int(size.height * scale), bitsPerSample: 8, samplesPerPixel: 4,
    hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0,
    bitsPerPixel: 0)!
rep.size = size
NSGraphicsContext.saveGraphicsState()
let context = NSGraphicsContext(bitmapImageRep: rep)!
NSGraphicsContext.current = context
let cg = context.cgContext
cg.translateBy(x: 0, y: size.height)
cg.scaleBy(x: 1, y: -1)

// MARK: paper

hex(paper).setFill()
NSRect(origin: .zero, size: size).fill()
// light falls from the top left; the far corner sits a touch in shadow
NSGradient(colors: [hex(0xFFFFFF, 0.55), hex(0xFFFFFF, 0)])!
    .draw(fromCenter: CGPoint(x: 120, y: 40), radius: 0,
          toCenter: CGPoint(x: 120, y: 40), radius: 520, options: [])
NSGradient(colors: [hex(0x8A7A5A, 0), hex(0x8A7A5A, 0.10)])!
    .draw(fromCenter: CGPoint(x: 300, y: 180), radius: 260,
          toCenter: CGPoint(x: 300, y: 180), radius: 560, options: [])

// dot grid
hex(ink, 0.11).setFill()
for x in stride(from: CGFloat(16), to: size.width, by: 16) {
    for y in stride(from: CGFloat(16), to: size.height, by: 16) {
        NSBezierPath(ovalIn: CGRect(x: x - 0.7, y: y - 0.7, width: 1.4, height: 1.4)).fill()
    }
}

// grain: fine light and dark specks
let specks = Int(size.width * size.height * 0.9)
for _ in 0..<specks {
    let x = random.range(0, size.width)
    let y = random.range(0, size.height)
    let dark = random.next() < 0.5
    hex(dark ? 0x5A4B32 : 0xFFFFFF, random.range(0.02, dark ? 0.07 : 0.10)).setFill()
    CGRect(x: x, y: y, width: 0.6, height: 0.6).fill()
}

// MARK: marker strokes

/// A felt-tip stroke along `points`: pressure varies, ends taper.
func brush(_ points: [CGPoint], width: CGFloat, color: NSColor) {
    guard points.count > 2 else { return }
    let phase = random.range(0, 6)
    var left: [CGPoint] = []
    var right: [CGPoint] = []
    for (i, p) in points.enumerated() {
        let a = points[max(i - 1, 0)]
        let b = points[min(i + 1, points.count - 1)]
        let (dx, dy) = (b.x - a.x, b.y - a.y)
        let length = max(hypot(dx, dy), 0.001)
        let normal = CGPoint(x: -dy / length, y: dx / length)
        let t = CGFloat(i) / CGFloat(points.count - 1)
        let taper = pow(min(1, t / 0.06, (1 - t) / 0.12), 0.7)
        let pressure = 0.82 + 0.18 * sin(t * 9 + phase)
        let half = width / 2 * max(taper, 0.2) * pressure
        left.append(CGPoint(x: p.x + normal.x * half, y: p.y + normal.y * half))
        right.append(CGPoint(x: p.x - normal.x * half, y: p.y - normal.y * half))
    }
    let path = NSBezierPath()
    path.move(to: left[0])
    left.dropFirst().forEach { path.line(to: $0) }
    right.reversed().forEach { path.line(to: $0) }
    path.close()
    color.setFill()
    path.fill()
}

func cubic(_ p0: CGPoint, _ p1: CGPoint, _ p2: CGPoint, _ p3: CGPoint, steps: Int = 80,
           wobble: CGFloat = 0.8) -> [CGPoint] {
    let phase = random.range(0, 6)
    return (0...steps).map { step in
        let t = CGFloat(step) / CGFloat(steps)
        let u = 1 - t
        let x = u * u * u * p0.x + 3 * u * u * t * p1.x + 3 * u * t * t * p2.x + t * t * t * p3.x
        let y = u * u * u * p0.y + 3 * u * u * t * p1.y + 3 * u * t * t * p2.y + t * t * t * p3.y
        return CGPoint(x: x + wobble * sin(t * 11 + phase), y: y + wobble * cos(t * 13 + phase))
    }
}

// the loop around the icon: one quick pass that overshoots its start and
// drifts outward, the way a hand circles something
do {
    let start: CGFloat = -2.35
    let sweep: CGFloat = .pi * 2 + 0.38
    let tilt: CGFloat = -0.10
    let (p1, p2) = (random.range(0, 6), random.range(0, 6))
    let loop = (0...260).map { step -> CGPoint in
        let t = CGFloat(step) / 260
        let angle = start + sweep * t
        let r = 101 + 3.2 * sin(2 * angle + p1) + 1.6 * sin(5 * angle + p2) + 9 * t
        let (x, y) = (r * 1.07 * cos(angle), r * 0.95 * sin(angle))
        return CGPoint(x: iconCenter.x + x * cos(tilt) - y * sin(tilt),
                       y: iconCenter.y + x * sin(tilt) + y * cos(tilt))
    }
    brush(loop, width: 4.2, color: hex(marker, 0.88))
}

// the note and its arrow
func text(_ string: String, font: NSFont, color: NSColor, at origin: CGPoint,
          rotation: CGFloat = 0, tracking: CGFloat = 0, centered: Bool = false,
          rightAligned: Bool = false) {
    let line = NSAttributedString(string: string, attributes: [
        .font: font, .foregroundColor: color, .kern: tracking,
    ])
    let bounds = line.size()
    cg.saveGState()
    cg.translateBy(x: origin.x, y: origin.y)
    cg.rotate(by: rotation * .pi / 180)
    cg.scaleBy(x: 1, y: -1)
    let x = centered ? -bounds.width / 2 : rightAligned ? -bounds.width : 0
    line.draw(at: CGPoint(x: x, y: -bounds.height))
    cg.restoreGState()
}

let hand = NSFont(name: "BradleyHandITCTT-Bold", size: 22) ?? .systemFont(ofSize: 20)
text("double-click me!", font: hand, color: hex(marker, 0.95), at: CGPoint(x: 510, y: 66),
     rotation: -6, centered: true)
let arrow = cubic(CGPoint(x: 488, y: 101), CGPoint(x: 494, y: 128),
                  CGPoint(x: 470, y: 144), CGPoint(x: 438, y: 136))
brush(arrow, width: 2.8, color: hex(marker, 0.9))
do {
    let tip = arrow.last!
    let back = arrow[arrow.count - 8]
    let heading = atan2(back.y - tip.y, back.x - tip.x)
    for side: CGFloat in [-0.55, 0.5] {
        let end = CGPoint(x: tip.x + 13 * cos(heading + side), y: tip.y + 13 * sin(heading + side))
        brush(cubic(end, end, tip, tip, steps: 20, wobble: 0.3), width: 2.8,
              color: hex(marker, 0.9))
    }
}

// MARK: washi tape under the label

do {
    let (w, h): (CGFloat, CGFloat) = (132, 25)
    cg.saveGState()
    cg.translateBy(x: iconCenter.x + 1, y: 248)
    cg.rotate(by: -2.2 * .pi / 180)
    let strip = NSBezierPath()
    // torn ends: small irregular teeth
    strip.move(to: CGPoint(x: -w / 2, y: -h / 2))
    strip.line(to: CGPoint(x: w / 2, y: -h / 2))
    var y = -h / 2
    while y < h / 2 {
        y = min(y + random.range(2.5, 4.5), h / 2)
        strip.line(to: CGPoint(x: w / 2 + random.range(-2.2, 2.2), y: y))
    }
    strip.line(to: CGPoint(x: -w / 2, y: h / 2))
    y = h / 2
    while y > -h / 2 {
        y = max(y - random.range(2.5, 4.5), -h / 2)
        strip.line(to: CGPoint(x: -w / 2 + random.range(-2.2, 2.2), y: y))
    }
    strip.close()
    cg.setShadow(offset: CGSize(width: 0, height: 1), blur: 2, color: hex(0x3A2E10, 0.18).cgColor)
    hex(tape, 0.94).setFill()
    strip.fill()
    cg.setShadow(offset: .zero, blur: 0, color: nil)
    // the tape's own weave and sheen
    strip.setClip()
    for _ in 0..<14 {
        let x = random.range(-w / 2, w / 2)
        hex(0xFFFFFF, random.range(0.05, 0.12)).setFill()
        CGRect(x: x, y: -h / 2, width: random.range(1, 4), height: h).fill()
    }
    hex(0xFFFFFF, 0.14).setFill()
    CGRect(x: -w / 2, y: -h / 2, width: w, height: 2).fill()
    cg.restoreGState()
}

// MARK: type

let serifDescriptor = NSFont.systemFont(ofSize: 23, weight: .semibold).fontDescriptor
    .withDesign(.serif)!
let serif = NSFont(descriptor: serifDescriptor, size: 23)!
text("Double-click to install.", font: serif, color: hex(ink), at: CGPoint(x: 320, y: 296),
     centered: true)
// a quick underline under "Double-click"
do {
    let headline = NSAttributedString(string: "Double-click to install.",
                                      attributes: [.font: serif])
    let word = NSAttributedString(string: "Double-click", attributes: [.font: serif])
    let x0 = 320 - headline.size().width / 2
    let x1 = x0 + word.size().width
    brush(cubic(CGPoint(x: x0 - 2, y: 330), CGPoint(x: x0 + 40, y: 333),
                CGPoint(x: x1 - 50, y: 327), CGPoint(x: x1 + 4, y: 331), wobble: 0.5),
          width: 2.6, color: hex(marker, 0.75))
}
text("woi copies itself into Applications and opens. This disk ejects itself after.",
     font: .systemFont(ofSize: 12, weight: .regular), color: hex(ink, 0.62),
     at: CGPoint(x: 320, y: 342), centered: true)

let mono = NSFont.monospacedSystemFont(ofSize: 9.5, weight: .medium)
text("WOI  ·  VERSION \(version)", font: mono, color: hex(ink, 0.5), at: CGPoint(x: 28, y: 22),
     tracking: 1.4)
text("FREE & OPEN SOURCE  ·  MIT", font: mono, color: hex(ink, 0.5),
     at: CGPoint(x: 612, y: 22), tracking: 1.4, rightAligned: true)
text("A WHEEL FOR YOUR FILES", font: mono, color: hex(ink, 0.5), at: CGPoint(x: 320, y: 376),
     tracking: 1.4, centered: true)
hex(ink, 0.18).setFill()
CGRect(x: 28, y: 42, width: 584, height: 0.75).fill()
CGRect(x: 28, y: 366, width: 584, height: 0.75).fill()

NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!
    .write(to: URL(fileURLWithPath: args[1]))
