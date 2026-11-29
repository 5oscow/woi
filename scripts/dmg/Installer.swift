// "Install woi": the double-click installer inside the woi disk image.
//
// It carries woi.app in its own Resources. Double-clicking it quits a running
// woi, puts the new copy in /Applications (asking for an administrator
// password only if the folder is not writable), opens woi with its menu
// showing, and ejects the disk image. No window of its own: the woi menu
// appearing in the middle of the screen is the "done" signal; errors show
// an alert.

import AppKit
import Darwin

let woiBundleID = "app.woi.woi"
let destination = URL(fileURLWithPath: "/Applications/woi.app")

final class Installer: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        guard let payload = Bundle.main.url(forResource: "woi", withExtension: "app") else {
            fail("This installer is damaged: woi.app is missing from it.")
            return
        }
        quitRunningWoi {
            do {
                try self.install(payload)
            } catch {
                self.fail(error.localizedDescription)
                return
            }
            self.launchWoi()
        }
    }

    /// Ask any running woi to quit; force it after three seconds.
    private func quitRunningWoi(then next: @escaping () -> Void) {
        let running = NSRunningApplication.runningApplications(withBundleIdentifier: woiBundleID)
        if running.isEmpty {
            next()
            return
        }
        running.forEach { $0.terminate() }
        let deadline = Date().addingTimeInterval(3)
        Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { timer in
            let alive = running.filter { !$0.isTerminated }
            if alive.isEmpty || Date() > deadline {
                alive.forEach { $0.forceTerminate() }
                timer.invalidate()
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.2, execute: next)
            }
        }
    }

    private func install(_ payload: URL) throws {
        let fm = FileManager.default
        do {
            if fm.fileExists(atPath: destination.path) {
                try fm.removeItem(at: destination)
            }
            try fm.copyItem(at: payload, to: destination)
        } catch let error as CocoaError where error.code == .fileWriteNoPermission
            || error.code == .fileWriteVolumeReadOnly
            || (error.underlying as? POSIXError)?.code == .EACCES
            || (error.underlying as? POSIXError)?.code == .EPERM
        {
            try installAsAdministrator(payload)
        }
        clearQuarantine(destination)
    }

    /// /Applications is not writable for this user: macOS asks for an
    /// administrator's name and password in its own dialog.
    private func installAsAdministrator(_ payload: URL) throws {
        func quoted(_ path: String) -> String {
            "'" + path.replacingOccurrences(of: "'", with: "'\\''") + "'"
        }
        let command = "/bin/rm -rf \(quoted(destination.path)) && "
            + "/usr/bin/ditto \(quoted(payload.path)) \(quoted(destination.path)) && "
            + "/usr/bin/xattr -dr com.apple.quarantine \(quoted(destination.path))"
        let escaped = command
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "\"", with: "\\\"")
        let script = NSAppleScript(
            source: "do shell script \"\(escaped)\" with administrator privileges")
        var info: NSDictionary?
        script?.executeAndReturnError(&info)
        if let info {
            let message = info[NSAppleScript.errorMessage] as? String ?? "Unknown error"
            throw NSError(domain: "woi", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "woi could not be copied into Applications. \(message)",
            ])
        }
    }

    /// The copy keeps the download's quarantine flag; the person already
    /// chose to open this installer, so the installed woi opens without a
    /// second Gatekeeper prompt.
    private func clearQuarantine(_ root: URL) {
        let name = "com.apple.quarantine"
        removexattr(root.path, name, XATTR_NOFOLLOW)
        let items = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil)
        while let item = items?.nextObject() as? URL {
            removexattr(item.path, name, XATTR_NOFOLLOW)
        }
    }

    /// Open woi (it starts in the menu bar), then open it once more so the
    /// woi menu appears in the middle of the screen.
    private func launchWoi() {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        NSWorkspace.shared.openApplication(at: destination, configuration: configuration) {
            app, error in
            DispatchQueue.main.async {
                if let error {
                    self.fail("woi is installed but did not open: \(error.localizedDescription)")
                    return
                }
                self.whenLaunched(app) {
                    NSWorkspace.shared.openApplication(at: destination, configuration: configuration) {
                        _, _ in
                        DispatchQueue.main.async { self.finish() }
                    }
                }
            }
        }
    }

    private func whenLaunched(_ app: NSRunningApplication?, then next: @escaping () -> Void) {
        let deadline = Date().addingTimeInterval(10)
        Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { timer in
            if app?.isFinishedLaunching ?? true || Date() > deadline {
                timer.invalidate()
                // let woi finish setting up its menu-bar item and windows
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.8, execute: next)
            }
        }
    }

    /// Eject the disk image this installer runs from (after it has quit),
    /// then quit.
    private func finish() {
        let volume = Bundle.main.bundleURL.deletingLastPathComponent()
        let readOnly = (try? volume.resourceValues(forKeys: [.volumeIsReadOnlyKey]))?
            .volumeIsReadOnly ?? false
        if volume.path.hasPrefix("/Volumes/"), readOnly {
            let eject = Process()
            eject.executableURL = URL(fileURLWithPath: "/bin/sh")
            eject.arguments = ["-c", "sleep 1.5; /usr/bin/hdiutil detach \"$0\" -quiet", volume.path]
            try? eject.run()
        }
        NSApp.terminate(nil)
    }

    private func fail(_ message: String) {
        NSApp.activate(ignoringOtherApps: true)
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "woi could not be installed"
        alert.informativeText = message
        alert.runModal()
        NSApp.terminate(nil)
    }
}

let app = NSApplication.shared
let delegate = Installer()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
