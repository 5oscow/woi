//! File actions: clipboard, Terminal, AirDrop, reveal-in-Finder, folder picker.
//! AppKit functions take a `MainThreadMarker` and must run on the main thread.

use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSModalResponseOK, NSOpenPanel, NSPasteboard, NSPasteboardTypeString,
    NSSharingService, NSSharingServiceNameSendViaAirDrop, NSWorkspace,
};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::Error;

const TERMINAL_APP: &str = "Terminal";

/// POSIX paths, newline-joined, to the general pasteboard. Returns count.
pub fn copy_paths_to_clipboard(_mtm: MainThreadMarker, paths: &[PathBuf]) -> usize {
    let joined = paths
        .iter()
        .map(|path| path.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n");
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    pasteboard.setString_forType(&NSString::from_str(&joined), unsafe {
        NSPasteboardTypeString
    });
    paths.len()
}

/// Directory to open a terminal at: the dir itself, or the file's parent.
pub fn terminal_directory(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()
            .map(Path::to_path_buf)
            .unwrap_or(path.to_path_buf())
    }
}

/// `/usr/bin/open -a Terminal <dir>`.
pub fn open_terminal(_mtm: MainThreadMarker, dir: &Path) -> Result<(), Error> {
    let status = std::process::Command::new("/usr/bin/open")
        .args(["-a", TERMINAL_APP])
        .arg(dir)
        .status()
        .map_err(Error::Io)?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Unavailable("open(1) failed"))
    }
}

/// Reveal files in Finder.
pub fn reveal_in_finder(_mtm: MainThreadMarker, paths: &[PathBuf]) {
    let urls: Vec<objc2::rc::Retained<NSURL>> = paths
        .iter()
        .map(|path| {
            let string = NSString::from_str(&path.to_string_lossy());
            NSURL::fileURLWithPath(&string)
        })
        .collect();
    let array = NSArray::from_retained_slice(&urls);
    NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&array);
}

/// Open a URL (e.g. a System Settings pane) with its default handler.
pub fn open_url(_mtm: MainThreadMarker, url: &str) {
    if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// AirDrop sharing; needs the app activated for the picker to appear.
pub fn airdrop(mtm: MainThreadMarker, paths: &[PathBuf]) -> Result<(), Error> {
    let name = unsafe { NSSharingServiceNameSendViaAirDrop };
    let service = NSSharingService::sharingServiceNamed(name).ok_or(Error::AirDropUnavailable)?;
    let urls: Vec<objc2::rc::Retained<NSURL>> = paths
        .iter()
        .map(|path| {
            let string = NSString::from_str(&path.to_string_lossy());
            NSURL::fileURLWithPath(&string)
        })
        .collect();
    let items = NSArray::from_retained_slice(&urls);
    let items: objc2::rc::Retained<NSArray<objc2::runtime::AnyObject>> =
        unsafe { objc2::rc::Retained::cast_unchecked(items) };
    if unsafe { service.canPerformWithItems(Some(&items)) } {
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
        unsafe { service.performWithItems(&items) };
        Ok(())
    } else {
        Err(Error::Unavailable("AirDrop cannot handle these items"))
    }
}

/// Non-blocking folder picker; `on_done` fires on the main thread with the
/// chosen path or `None` on cancel.
pub fn choose_folder(
    mtm: MainThreadMarker,
    prompt: &str,
    message: &str,
    initial: Option<&Path>,
    on_done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setCanCreateDirectories(true);
    panel.setShowsHiddenFiles(false);
    panel.setPrompt(Some(&NSString::from_str(prompt)));
    panel.setMessage(Some(&NSString::from_str(message)));
    if let Some(dir) = initial {
        let string = NSString::from_str(&dir.to_string_lossy());
        let url = NSURL::fileURLWithPath(&string);
        panel.setDirectoryURL(Some(&url));
    }
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    let on_done = std::cell::RefCell::new(Some(on_done));
    let kept_panel = panel.clone();
    let handler = RcBlock::new(move |response: isize| {
        let panel = &kept_panel;
        let Some(on_done) = on_done.borrow_mut().take() else {
            return;
        };
        let result = if response == NSModalResponseOK {
            panel
                .URLs()
                .firstObject()
                .and_then(|url| url.path().map(|path| PathBuf::from(path.to_string())))
        } else {
            None
        };
        on_done(result);
    });
    panel.beginWithCompletionHandler(&handler);
}

const MENU_BAR_ICON: &[u8] = include_bytes!("../../../assets/woi-menubar.svg");

/// What a menu-bar item asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    OpenHome,
    OpenSettings,
}

pub struct MenuTargetIvars {
    on_command: Box<dyn Fn(MenuCommand)>,
}

objc2::define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class adds
    // no Drop-sensitive state beyond its ivars.
    #[unsafe(super(objc2::runtime::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WoiMenuTarget"]
    #[ivars = MenuTargetIvars]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(openHome:))]
        fn open_home(&self, _sender: Option<&objc2::runtime::AnyObject>) {
            (self.ivars().on_command)(MenuCommand::OpenHome);
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&objc2::runtime::AnyObject>) {
            (self.ivars().on_command)(MenuCommand::OpenSettings);
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker, on_command: Box<dyn Fn(MenuCommand)>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(MenuTargetIvars { on_command });
        // SAFETY: plain -[NSObject init] on a freshly allocated instance.
        unsafe { objc2::msg_send![super(this), init] }
    }
}

/// Menu-bar status item; hold the returned value for the process lifetime.
pub struct StatusItem {
    item: Retained<objc2_app_kit::NSStatusItem>,
    /// Menu items hold their target weakly; this keeps it alive.
    _target: Retained<MenuTarget>,
}

impl StatusItem {
    /// Installs the woi status item: Open woi, Settings…, Quit woi.
    pub fn install(mtm: MainThreadMarker, on_command: Box<dyn Fn(MenuCommand)>) -> StatusItem {
        use objc2_app_kit::{NSImage, NSMenu, NSMenuItem, NSStatusBar, NSVariableStatusItemLength};
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            // the wheel o of the woi wordmark, drawn as a template so it
            // follows the menu bar
            let data = objc2_foundation::NSData::with_bytes(MENU_BAR_ICON);
            let image = NSImage::initWithData(objc2::AnyThread::alloc(), &data);
            if let Some(image) = image {
                image.setSize(objc2_foundation::NSSize::new(18.0, 18.0));
                image.setAccessibilityDescription(Some(&NSString::from_str("woi")));
                image.setTemplate(true);
                button.setImage(Some(&image));
            } else {
                button.setTitle(&NSString::from_str("woi"));
            }
        }
        let target = MenuTarget::new(mtm, on_command);
        let menu = NSMenu::new(mtm);
        let add = |title: &str, key: &str, action: objc2::runtime::Sel, targeted: bool| {
            let entry = NSMenuItem::new(mtm);
            entry.setTitle(&NSString::from_str(title));
            entry.setKeyEquivalent(&NSString::from_str(key));
            // SAFETY: the selectors exist on the target (or on NSApplication
            // for terminate:, reached through the responder chain).
            unsafe {
                entry.setAction(Some(action));
                if targeted {
                    entry.setTarget(Some(&target));
                }
            }
            menu.addItem(&entry);
        };
        add("Open woi", "", objc2::sel!(openHome:), true);
        add("Settings…", ",", objc2::sel!(openSettings:), true);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("Quit woi", "q", objc2::sel!(terminate:), false);
        item.setMenu(Some(&menu));
        StatusItem {
            item,
            _target: target,
        }
    }

    /// The button window's frame in screen coordinates (x, y, w, h).
    pub fn frame(&self) -> Option<(f64, f64, f64, f64)> {
        let button = self.item.button(objc2::MainThreadMarker::new()?)?;
        let window = button.window()?;
        let frame = window.frame();
        Some((
            frame.origin.x,
            frame.origin.y,
            frame.size.width,
            frame.size.height,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_dir_rules() {
        assert_eq!(terminal_directory(Path::new("/tmp")), PathBuf::from("/tmp"));
        assert_eq!(
            terminal_directory(Path::new("/tmp/a.txt")),
            PathBuf::from("/tmp")
        );
    }
}
