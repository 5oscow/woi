// woi e2e drag driver: real NSDraggingSource + synthetic CGEvents.
// Usage: woi-e2e-drag <file> [--mod shift|command|control] [--slice I] [--slices N] [--cancel hub]
import Cocoa

var filePath = ""
var modKey: CGKeyCode = 0x38           // shift
var modFlag: CGEventFlags = .maskShift
var slice = 0
var slices = 6
var cancelHub = false
var outside = false

let argv = Array(CommandLine.arguments.dropFirst())
var i = 0
func take() -> String? { i += 1; return i < argv.count ? argv[i] : nil }
while i < argv.count {
    switch argv[i] {
    case "--mod":
        switch take() {
        case "command": modKey = 0x37; modFlag = .maskCommand
        case "control": modKey = 0x3B; modFlag = .maskControl
        default: modKey = 0x38; modFlag = .maskShift
        }
    case "--slice": slice = Int(take() ?? "0") ?? 0
    case "--slices": slices = Int(take() ?? "6") ?? 6
    case "--cancel": _ = take(); cancelHub = true
    case "--outside": outside = true
    default: filePath = argv[i]
    }
    i += 1
}

class DragView: NSView, NSDraggingSource {
    var fileURL: URL!
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    func draggingSession(_ session: NSDraggingSession,
                         sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        return [.copy, .move]
    }
    override func mouseDown(with event: NSEvent) {
        print("MOUSEDOWN")
        let item = NSDraggingItem(pasteboardWriter: fileURL as NSURL)
        let image = NSImage(size: NSSize(width: 48, height: 48))
        image.lockFocus()
        NSColor.systemBlue.withAlphaComponent(0.6).setFill()
        NSBezierPath(roundedRect: NSRect(x: 4, y: 4, width: 40, height: 40), xRadius: 8, yRadius: 8).fill()
        image.unlockFocus()
        item.setDraggingFrame(NSRect(x: 0, y: 0, width: 48, height: 48), contents: image)
        beginDraggingSession(with: [item], event: event, source: self)
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 260, height: 200),
                      styleMask: [.titled], backing: .buffered, defer: false)
// CG top-left coords: NSWindow uses bottom-left; screen height needed
let screenH = NSScreen.main?.frame.height ?? 1200
window.setFrameTopLeftPoint(NSPoint(x: 240, y: screenH - 260))
window.title = "woi-e2e-drag"
let dragView = DragView(frame: window.contentView!.bounds)
dragView.fileURL = URL(fileURLWithPath: filePath)
window.contentView = dragView
window.orderFrontRegardless()

func post(_ event: CGEvent?) {
    event?.post(tap: .cghidEventTap)
    usleep(16_000)
}
func move(_ x: CGFloat, _ y: CGFloat, type: CGEventType, buttons: CGEventFlags) {
    let p = CGPoint(x: x, y: y)
    let ev = CGEvent(mouseEventSource: nil, mouseType: type,
                     mouseCursorPosition: p, mouseButton: .left)
    ev?.flags = buttons
    post(ev)
}

DispatchQueue.global().asyncAfter(deadline: .now() + 0.8) {
    let center = window.frame
    let cx = center.midX
    let cy = screenH - center.midY   // CG y is flipped
    // move + press
    move(cx, cy, type: .mouseMoved, buttons: [])
    let down = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown,
                       mouseCursorPosition: CGPoint(x: cx, y: cy), mouseButton: .left)
    post(down)
    usleep(120_000)
    print("DRAG_BEGIN")
    // drag to +(160,+90) in 12 steps
    var x = cx, y = cy
    for i in 1...12 {
        x = cx + 160.0 * CGFloat(i) / 12.0
        y = cy + 90.0 * CGFloat(i) / 12.0
        move(x, y, type: .leftMouseDragged, buttons: [])
    }
    usleep(150_000)
    // tap the modifier
    let kd = CGEvent(keyboardEventSource: nil, virtualKey: modKey, keyDown: true)
    kd?.flags = modFlag
    post(kd)
    usleep(60_000)
    let ku = CGEvent(keyboardEventSource: nil, virtualKey: modKey, keyDown: false)
    ku?.flags = []
    post(ku)
    print("MOD_TAPPED")
    usleep(350_000)
    // target: wheel centre = current cursor; slice centre offset
    if outside {
        for i in 1...10 {
            move(x + 400.0 * CGFloat(i) / 10.0, y, type: .leftMouseDragged, buttons: [])
        }
        x += 400.0
    } else if !cancelHub {
        let a = CGFloat(slice) * 2.0 * .pi / CGFloat(slices)
        let tx = x + 102.0 * sin(a)
        let ty = y - 102.0 * cos(a)
        for i in 1...10 {
            move(x + (tx - x) * CGFloat(i) / 10.0,
                 y + (ty - y) * CGFloat(i) / 10.0,
                 type: .leftMouseDragged, buttons: [])
        }
        x = tx; y = ty
    }
    usleep(120_000)
    let up = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp,
                     mouseCursorPosition: CGPoint(x: x, y: y), mouseButton: .left)
    post(up)
    print("RELEASED")
    usleep(1_000_000)
    print("E2E_DONE")
    exit(0)
}
// hard self-destruct after 15 s
DispatchQueue.global().asyncAfter(deadline: .now() + 15) { exit(0) }
app.run()
