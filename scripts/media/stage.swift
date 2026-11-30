// Stage for README screenshots and the demo video (scripts/media/capture.sh).
//
//   stage backdrop                 full-screen dusk backdrop over every other
//                                  app's windows until killed
//   stage art <out.png> <variant>  render a demo picture (0: coast, 1: hills)
//   stage pdf <out.pdf>            render a one-page demo itinerary
//   stage drag <x> <y> [options]   a real drag from (x, y) with eased, human
//                                  paced mouse motion:
//       --mod shift|command|control   key tapped once the drag is moving
//       --slice I --slices N          slice to hover (0 = top, clockwise)
//       --hold S                      seconds to hover before letting go
//       --shot PATH --rect x,y,w,h    screenshot while hovering
//       --pull DX,DY                  how far to pull the file out first
//       --cancel                      after hovering, let go outside the wheel
//   stage move <x> <y>             glide the pointer to (x, y)
//
// Coordinates are global points with a top-left origin (CGEvent space).

import AppKit

let args = Array(CommandLine.arguments.dropFirst())

func hex(_ value: UInt32, _ alpha: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: CGFloat((value >> 16) & 0xFF) / 255, green: CGFloat((value >> 8) & 0xFF) / 255,
            blue: CGFloat(value & 0xFF) / 255, alpha: alpha)
}

// MARK: pictures

func bitmap(_ size: CGSize, _ draw: (CGContext) -> Void) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    let context = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.current = context
    draw(context.cgContext)
    NSGraphicsContext.restoreGraphicsState()
    return rep
}

/// Dusk: deep indigo sky, a warm glow low on the horizon, soft colour fields,
/// fine grain. Blurred so glass picks up colour without busy detail.
func backdropImage(_ size: CGSize) -> NSImage {
    let fields = bitmap(size) { cg in
        hex(0x17123A).setFill()
        CGRect(origin: .zero, size: size).fill()
        let blobs: [(CGFloat, CGFloat, CGFloat, UInt32, CGFloat)] = [
            (0.18, 0.80, 0.55, 0x3B2C8F, 0.95),
            (0.78, 0.86, 0.50, 0x24418F, 0.90),
            (0.52, 0.10, 0.62, 0xE07A5F, 0.85),
            (0.20, 0.02, 0.40, 0xF2B36A, 0.70),
            (0.90, 0.20, 0.42, 0x8F4FB8, 0.80),
            (0.50, 0.50, 0.35, 0x5B4FC9, 0.55),
        ]
        for (x, y, r, color, alpha) in blobs {
            let radius = r * size.width
            let center = CGPoint(x: x * size.width, y: y * size.height)
            NSGradient(colors: [hex(color, alpha), hex(color, 0)])!
                .draw(fromCenter: center, radius: 0, toCenter: center, radius: radius, options: [])
        }
    }
    let blurred = CIImage(bitmapImageRep: fields)!.clampedToExtent()
        .applyingGaussianBlur(sigma: 60).cropped(to: CGRect(origin: .zero, size: size))
    let out = bitmap(size) { cg in
        let ci = CIContext(cgContext: cg, options: nil)
        ci.draw(blurred, in: CGRect(origin: .zero, size: size), from: blurred.extent)
        var seed: UInt64 = 0x9E3779B97F4A7C15
        for _ in 0..<Int(size.width * size.height * 0.25) {
            seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17
            let x = CGFloat(seed % 100_000) / 100_000 * size.width
            let y = CGFloat((seed >> 20) % 100_000) / 100_000 * size.height
            hex((seed >> 40) & 1 == 0 ? 0xFFFFFF : 0x000000, 0.035).setFill()
            CGRect(x: x, y: y, width: 1, height: 1).fill()
        }
    }
    let image = NSImage(size: size)
    image.addRepresentation(out)
    return image
}

/// A flat landscape illustration: layered hills or coastline under a sky.
func artImage(_ variant: Int) -> NSBitmapImageRep {
    let size = CGSize(width: 1600, height: 1200)
    return bitmap(size) { cg in
        let skies: [[UInt32]] = [[0xFFD9A8, 0xF59E7C, 0x7C6BD6], [0xCDE7F5, 0x9CC8E8, 0x4D7FC0]]
        let sky = skies[variant % 2]
        NSGradient(colors: sky.map { hex($0) })!.draw(in: CGRect(origin: .zero, size: size), angle: -90)
        hex(variant == 0 ? 0xFFF2D6 : 0xFFFBEA, 0.95).setFill()
        let sun = variant == 0 ? CGPoint(x: 1050, y: 560) : CGPoint(x: 420, y: 880)
        NSBezierPath(ovalIn: CGRect(x: sun.x - 110, y: sun.y - 110, width: 220, height: 220)).fill()
        let layers: [[UInt32]] = [[0xC46A7A, 0x8E4F86, 0x4E3A78, 0x2A2350],
                                  [0x8CC0A0, 0x5E9C7C, 0x3E7560, 0x24493F]]
        for (index, color) in layers[variant % 2].enumerated() {
            let base = 520 - CGFloat(index) * 130
            let path = NSBezierPath()
            path.move(to: CGPoint(x: 0, y: 0))
            var x: CGFloat = 0
            path.line(to: CGPoint(x: 0, y: base))
            while x <= size.width {
                let y = base + 70 * sin(x / (260 + CGFloat(index) * 70) + CGFloat(index) * 1.7)
                    + 28 * sin(x / 90 + CGFloat(index))
                path.line(to: CGPoint(x: x, y: y))
                x += 20
            }
            path.line(to: CGPoint(x: size.width, y: 0))
            path.close()
            hex(color).setFill()
            path.fill()
        }
    }
}

func itineraryPDF(_ url: URL) {
    var box = CGRect(x: 0, y: 0, width: 595, height: 842)
    let pdf = CGContext(url as CFURL, mediaBox: &box, nil)!
    pdf.beginPDFPage(nil)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: pdf, flipped: false)
    hex(0xF6F2E9).setFill()
    box.fill()
    func line(_ text: String, _ y: CGFloat, _ size: CGFloat, _ weight: NSFont.Weight, _ color: UInt32) {
        NSAttributedString(string: text, attributes: [
            .font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: hex(color),
        ]).draw(at: CGPoint(x: 56, y: y))
    }
    hex(0x5E50D8).setFill()
    CGRect(x: 56, y: 740, width: 60, height: 6).fill()
    line("Lisbon", 690, 40, .bold, 0x221C55)
    line("Five days, one carry-on", 662, 16, .regular, 0x6B6690)
    let days = ["Mon  Alfama, tram 28, sunset at the miradouro",
                "Tue  Belém, pastéis, the river walk",
                "Wed  Day trip to Sintra",
                "Thu  LX Factory, Time Out Market",
                "Fri  Cascais beach, flight home 21:40"]
    for (i, day) in days.enumerated() {
        line(day, 580 - CGFloat(i) * 40, 15, .medium, 0x221C55)
    }
    NSGraphicsContext.restoreGraphicsState()
    pdf.endPDFPage()
    pdf.closePDF()
}

// MARK: pointer

let screenHeight = NSScreen.screens.first!.frame.height

func post(_ event: CGEvent?) { event?.post(tap: .cghidEventTap) }

var pointer: CGPoint = {
    let p = NSEvent.mouseLocation
    return CGPoint(x: p.x, y: screenHeight - p.y)
}()

/// Glide along a gentle arc with ease-in-out timing, ~120 events per second.
func glide(to target: CGPoint, seconds: Double, dragging: Bool) {
    let start = pointer
    let steps = max(Int(seconds * 120), 2)
    let bend = CGPoint(x: (target.y - start.y) * 0.08, y: (start.x - target.x) * 0.08)
    for step in 1...steps {
        let t = Double(step) / Double(steps)
        let e = CGFloat(t < 0.5 ? 4 * t * t * t : 1 - pow(-2 * t + 2, 3) / 2)
        let arc = CGFloat(sin(Double.pi * t))
        let p = CGPoint(x: start.x + (target.x - start.x) * e + bend.x * arc,
                        y: start.y + (target.y - start.y) * e + bend.y * arc)
        let event = CGEvent(mouseEventSource: nil, mouseType: dragging ? .leftMouseDragged : .mouseMoved,
                            mouseCursorPosition: p, mouseButton: .left)
        post(event)
        pointer = p
        usleep(useconds_t(seconds / Double(steps) * 1_000_000))
    }
}

func button(_ down: Bool) {
    post(CGEvent(mouseEventSource: nil, mouseType: down ? .leftMouseDown : .leftMouseUp,
                 mouseCursorPosition: pointer, mouseButton: .left))
}

func tap(_ name: String) {
    let (key, flag): (CGKeyCode, CGEventFlags) = switch name {
    case "command": (0x37, .maskCommand)
    case "control": (0x3B, .maskControl)
    default: (0x38, .maskShift)
    }
    let down = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: true)
    down?.flags = flag
    post(down)
    usleep(90_000)
    let up = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: false)
    up?.flags = []
    post(up)
}

func option(_ name: String) -> String? {
    guard let i = args.firstIndex(of: name), i + 1 < args.count else { return nil }
    return args[i + 1]
}

func screenshot(_ path: String, _ rect: String) {
    let shot = Process()
    shot.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    shot.arguments = ["-x", "-C", "-R", rect, path]
    try? shot.run()
    shot.waitUntilExit()
}

// MARK: commands

switch args.first {
case "art":
    try! artImage(Int(args[2])!).representation(using: .png, properties: [:])!
        .write(to: URL(fileURLWithPath: args[1]))
case "pdf":
    itineraryPDF(URL(fileURLWithPath: args[1]))
case "move":
    glide(to: CGPoint(x: Double(args[1])!, y: Double(args[2])!), seconds: 0.7, dragging: false)
case "drag":
    let from = CGPoint(x: Double(args[1])!, y: Double(args[2])!)
    glide(to: from, seconds: 0.8, dragging: false)
    usleep(250_000)
    button(true)
    usleep(150_000)
    // pull the file out, then let the hand settle before tapping the key
    let pull = (option("--pull") ?? "230,40").split(separator: ",").map { Double($0)! }
    glide(to: CGPoint(x: from.x + pull[0], y: from.y + pull[1]), seconds: 0.85, dragging: true)
    usleep(300_000)
    tap(option("--mod") ?? "shift")
    usleep(450_000)
    let center = pointer
    let slice = Double(option("--slice") ?? "0")!
    let slices = Double(option("--slices") ?? "6")!
    let angle = slice * 2 * .pi / slices
    glide(to: CGPoint(x: center.x + 104 * sin(angle), y: center.y - 104 * cos(angle)),
          seconds: 0.55, dragging: true)
    if let path = option("--shot"), let rect = option("--rect") {
        usleep(350_000)
        screenshot(path, rect)
    }
    usleep(useconds_t((Double(option("--hold") ?? "0.6")!) * 1_000_000))
    if args.contains("--cancel") {
        glide(to: CGPoint(x: center.x + 380, y: center.y + 140), seconds: 0.6, dragging: true)
        usleep(200_000)
    }
    button(false)
case "backdrop":
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let frame = NSScreen.screens.first!.frame
    let window = NSWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
    window.level = .normal
    window.collectionBehavior = [.canJoinAllSpaces, .stationary]
    window.isOpaque = true
    let view = NSImageView(frame: NSRect(origin: .zero, size: frame.size))
    view.image = backdropImage(frame.size)
    view.imageScaling = .scaleAxesIndependently
    window.contentView = view
    window.ignoresMouseEvents = true
    window.orderFrontRegardless()
    app.run()
default:
    FileHandle.standardError.write("usage: see the header of scripts/media/stage.swift\n".data(using: .utf8)!)
    exit(2)
}
