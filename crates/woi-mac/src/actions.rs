//! File actions: clipboard, Terminal, AirDrop, reveal-in-Finder, folder picker.
//! AppKit functions take a `MainThreadMarker` and must run on the main thread.

use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSPasteboard,
    NSPasteboardTypeString, NSSharingService, NSSharingServiceNameSendViaAirDrop, NSWorkspace,
};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::Error;

const TERMINAL_APP: &str = "Terminal";

/// Newline-joined `text` onto the general pasteboard.
pub fn copy_text_to_clipboard(_mtm: MainThreadMarker, text: &str) -> usize {
    let pasteboard = NSPasteboard::generalPasteboard();
    let string = NSString::from_str(text);
    pasteboard.clearContents();
    pasteboard.setString_forType(&string, unsafe { NSPasteboardTypeString });
    text.len()
}

/// POSIX paths, newline-joined, to the general pasteboard. Returns count.
pub fn copy_paths_to_clipboard(mtm: MainThreadMarker, paths: &[PathBuf]) -> usize {
    let joined = paths
        .iter()
        .map(|path| path.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n");
    copy_text_to_clipboard(mtm, &joined);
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
    let _ = NSModalResponseCancel;
}

/// Menu-bar status item; hold the returned value for the process lifetime.
pub struct StatusItem {
    item: objc2::rc::Retained<objc2_app_kit::NSStatusItem>,
    image_kind: &'static str,
}

impl StatusItem {
    /// Installs a "woi" status item with a quit menu.
    pub fn install(mtm: MainThreadMarker) -> StatusItem {
        use objc2_app_kit::{NSImage, NSMenu, NSMenuItem, NSStatusBar, NSVariableStatusItemLength};
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let mut installed_kind = Some("title");
        if let Some(button) = item.button(mtm) {
            let symbol = NSString::from_str("circle.hexagongrid.fill");
            let fallback = NSString::from_str("square.on.square");
            let description = NSString::from_str("woi");
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &symbol,
                Some(&description),
            )
            .or_else(|| {
                NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &fallback,
                    Some(&description),
                )
            });
            let image_kind = if let Some(image) = image {
                image.setTemplate(true);
                button.setImage(Some(&image));
                if symbol.to_string().contains("hexagongrid") {
                    "circle.hexagongrid.fill"
                } else {
                    "square.on.square"
                }
            } else {
                button.setTitle(&NSString::from_str("woi"));
                "title"
            };
            installed_kind = Some(image_kind);
        }
        let menu = NSMenu::new(mtm);
        let version = NSString::from_str(concat!("woi ", env!("CARGO_PKG_VERSION")));
        let title_item = NSMenuItem::new(mtm);
        title_item.setTitle(&version);
        title_item.setEnabled(false);
        menu.addItem(&title_item);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let quit = NSMenuItem::new(mtm);
        quit.setTitle(&NSString::from_str("Quit woi"));
        quit.setKeyEquivalent(&NSString::from_str("q"));
        unsafe { quit.setAction(Some(objc2::sel!(terminate:))) };
        menu.addItem(&quit);
        item.setMenu(Some(&menu));
        StatusItem {
            item,
            image_kind: installed_kind.unwrap_or("title"),
        }
    }

    /// Whether the item is still inserted in the status bar.
    pub fn is_installed(&self) -> bool {
        self.item.isVisible()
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

    /// Which image/title fallback was applied ("circle.hexagongrid.fill",
    /// "square.on.square", or "title").
    pub fn image_kind(&self) -> &'static str {
        self.image_kind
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
