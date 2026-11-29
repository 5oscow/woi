//! woi-mac: macOS platform glue — file-drag detection and overlay panel control.
//! No gpui dependency. All coordinates are CG screen points, top-left origin.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSColor, NSEvent, NSEventMask, NSPasteboard, NSPasteboardNameDrag, NSPopUpMenuWindowLevel,
    NSScreen, NSView, NSWindow, NSWindowAnimationBehavior, NSWindowCollectionBehavior,
};
use objc2_core_graphics::{CGEvent, CGEventSource, CGEventSourceStateID, CGMouseButton};
use objc2_foundation::{NSArray, NSPoint, NSString};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierState {
    pub shift: bool,
    pub command: bool,
    pub control: bool,
    pub option: bool,
}

impl ModifierState {
    pub fn is_down(self, modifier: Modifier) -> bool {
        match modifier {
            Modifier::Shift => self.shift,
            Modifier::Command => self.command,
            Modifier::Control => self.control,
            Modifier::Option => self.option,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Modifier {
    Shift,
    Command,
    Control,
    Option,
}

#[derive(Clone, Debug, Default)]
pub struct InputSample {
    pub primary_button_down: bool,
    pub cursor: ScreenPoint,
    pub modifiers: ModifierState,
    pub drag_pasteboard_change_count: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Unavailable(&'static str),
    #[error("AirDrop sharing service unavailable")]
    AirDropUnavailable,
}

mod actions;
pub use actions::*;
mod glass;
pub use glass::*;
mod motion;
pub use motion::DISMISS_MS;
mod prefs;
pub use prefs::*;

const SHIFT_MASK: u64 = 1 << 17;
const CONTROL_MASK: u64 = 1 << 18;
const OPTION_MASK: u64 = 1 << 19;
const COMMAND_MASK: u64 = 1 << 20;

/// Sample global input state: left button, cursor position, modifier flags and
/// the drag pasteboard's change counter. Thread-safe (CoreGraphics + NSPasteboard).
pub fn sample_input() -> InputSample {
    let state = CGEventSourceStateID(0); // kCGEventSourceStateCombinedSessionState
    let button_down = CGEventSource::button_state(state, CGMouseButton(0));
    let cursor = CGEvent::new(None)
        .map(|event| {
            let point = CGEvent::location(Some(&event));
            ScreenPoint {
                x: point.x,
                y: point.y,
            }
        })
        .unwrap_or_default();
    let flags = CGEventSource::flags_state(state);
    let modifiers = ModifierState {
        shift: flags.0 & SHIFT_MASK != 0,
        control: flags.0 & CONTROL_MASK != 0,
        option: flags.0 & OPTION_MASK != 0,
        command: flags.0 & COMMAND_MASK != 0,
    };
    let change_count = drag_pasteboard().changeCount() as i64;
    InputSample {
        primary_button_down: button_down,
        cursor,
        modifiers,
        drag_pasteboard_change_count: change_count,
    }
}

fn drag_pasteboard() -> objc2::rc::Retained<NSPasteboard> {
    unsafe { NSPasteboard::pasteboardWithName(NSPasteboardNameDrag) }
}

/// File paths from the drag pasteboard: `NSFilenamesPboardType` first, then
/// each item's `public.file-url` (percent-decoded via NSURL.path), deduplicated.
pub fn read_drag_pasteboard_files() -> Vec<PathBuf> {
    let pasteboard = drag_pasteboard();
    let type_name = NSString::from_str("NSFilenamesPboardType");
    if let Some(list) = pasteboard.propertyListForType(&type_name) {
        let files = unsafe { objc2::rc::Retained::cast_unchecked::<NSArray<NSString>>(list) };
        let paths: Vec<PathBuf> = files
            .iter()
            .map(|name| PathBuf::from(name.to_string()))
            .collect();
        if !paths.is_empty() {
            return paths;
        }
    }
    let url_type = NSString::from_str("public.file-url");
    let mut paths = Vec::new();
    if let Some(items) = pasteboard.pasteboardItems() {
        for item in items.iter() {
            if let Some(url_string) = item.stringForType(&url_type)
                && let Some(path) = file_url_path(&url_string.to_string())
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        }
    }
    paths
}

/// `file:///path%20with%20spaces` -> `/path with spaces` (percent-decoded).
fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let after_host = match rest.find('/') {
        Some(index) => &rest[index..],
        None => return Some(PathBuf::from("/")),
    };
    let path = after_host.to_string();
    let mut decoded = Vec::with_capacity(path.len());
    let bytes = path.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                decoded.push((hi * 16 + lo) as u8);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(decoded).ok().map(PathBuf::from)
}

// ==== drag.rs: pure tracker logic ====

#[derive(Clone, Debug, PartialEq)]
pub enum DragEvent {
    Started {
        files: Vec<PathBuf>,
        cursor: ScreenPoint,
    },
    ModifierPressed {
        modifier: Modifier,
        cursor: ScreenPoint,
    },
    ModifierReleased {
        modifier: Modifier,
    },
    Ended {
        cursor: ScreenPoint,
    },
}

enum State {
    Idle,
    Armed {
        baseline_count: i64,
        baseline_cursor: ScreenPoint,
        empty_reads: u32,
    },
    Dragging {
        previous: ModifierState,
    },
    Ignored,
}

/// Detects a file drag by watching the drag pasteboard's changeCount while the
/// primary button is held. Pure logic — no OS calls.
struct DragTracker {
    state: State,
}

/// Any movement counts once the source app has started a drag session.
const DRAG_START_DISTANCE: f64 = 1.0;
/// The pasteboard's change count can tick before the source has written the
/// file URLs; keep re-reading for ~250 ms (4 ms polls) before deciding the
/// drag carries no files.
const EMPTY_READ_RETRIES: u32 = 60;
const MODIFIER_ORDER: [Modifier; 4] = [
    Modifier::Shift,
    Modifier::Command,
    Modifier::Control,
    Modifier::Option,
];

impl Default for DragTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl DragTracker {
    pub fn new() -> Self {
        DragTracker { state: State::Idle }
    }

    /// Called on each global mouse-down: remembers the pasteboard baseline.
    pub fn arm(&mut self, sample: &InputSample) {
        self.state = State::Armed {
            baseline_count: sample.drag_pasteboard_change_count,
            baseline_cursor: sample.cursor,
            empty_reads: 0,
        };
    }

    pub fn is_armed(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    pub fn update(
        &mut self,
        sample: &InputSample,
        read_files: impl FnOnce() -> Vec<PathBuf>,
    ) -> Vec<DragEvent> {
        match &mut self.state {
            State::Idle => Vec::new(),
            State::Armed {
                baseline_count,
                baseline_cursor,
                empty_reads,
            } => {
                if !sample.primary_button_down {
                    self.state = State::Idle;
                    return Vec::new();
                }
                let moved = (sample.cursor.x - baseline_cursor.x)
                    .hypot(sample.cursor.y - baseline_cursor.y);
                if sample.drag_pasteboard_change_count != *baseline_count
                    && moved >= DRAG_START_DISTANCE
                {
                    let files = read_files();
                    if files.is_empty() {
                        *empty_reads += 1;
                        if *empty_reads > EMPTY_READ_RETRIES {
                            self.state = State::Ignored;
                        }
                        Vec::new()
                    } else {
                        self.state = State::Dragging {
                            previous: sample.modifiers,
                        };
                        let mut events = vec![DragEvent::Started {
                            files,
                            cursor: sample.cursor,
                        }];
                        // a wheel modifier already down (pressed before or
                        // while the drag began) opens the wheel right away
                        for modifier in MODIFIER_ORDER {
                            if sample.modifiers.is_down(modifier) {
                                events.push(DragEvent::ModifierPressed {
                                    modifier,
                                    cursor: sample.cursor,
                                });
                            }
                        }
                        events
                    }
                } else {
                    Vec::new()
                }
            }
            State::Dragging { previous } => {
                if !sample.primary_button_down {
                    self.state = State::Idle;
                    return vec![DragEvent::Ended {
                        cursor: sample.cursor,
                    }];
                }
                let mut events = Vec::new();
                for modifier in MODIFIER_ORDER {
                    let (now, was) = (
                        sample.modifiers.is_down(modifier),
                        previous.is_down(modifier),
                    );
                    if now && !was {
                        events.push(DragEvent::ModifierPressed {
                            modifier,
                            cursor: sample.cursor,
                        });
                    } else if was && !now {
                        events.push(DragEvent::ModifierReleased { modifier });
                    }
                }
                *previous = sample.modifiers;
                events
            }
            State::Ignored => {
                if !sample.primary_button_down {
                    self.state = State::Idle;
                }
                Vec::new()
            }
        }
    }
}

// ==== monitor.rs: global monitor + poll thread ====

fn lock_shared(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Shared {
    stop: bool,
    pending_arm: Option<InputSample>,
    poll_mode: bool,
}

pub struct DragMonitor {
    monitor: Option<objc2::rc::Retained<objc2_foundation::NSObject>>,
    shared: Arc<(Mutex<Shared>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl DragMonitor {
    /// Call on the main thread. Installs a global mouse-down monitor as the
    /// arming trigger; a parked worker thread polls input state while a drag
    /// is in flight. `WOI_FORCE_POLL=1` or a failed monitor install falls back
    /// to a 30 Hz self-arming poller.
    pub fn start(sender: async_channel::Sender<DragEvent>) -> Result<DragMonitor, Error> {
        let shared = Arc::new((
            Mutex::new(Shared {
                stop: false,
                pending_arm: None,
                poll_mode: false,
            }),
            Condvar::new(),
        ));
        let (sender, tracker_shared) = (sender, Arc::clone(&shared));
        let thread = std::thread::spawn(move || poll_loop(sender, tracker_shared));

        let force_poll = std::env::var_os("WOI_FORCE_POLL").is_some();
        let monitor = if force_poll {
            log::warn!("WOI_FORCE_POLL set: self-arming poller mode");
            lock_shared(&shared.0).poll_mode = true;
            None
        } else {
            let block = RcBlock::new({
                let shared = Arc::clone(&shared);
                move |_event: NonNull<NSEvent>| {
                    let sample = sample_input();
                    let mut guard = lock_shared(&shared.0);
                    guard.pending_arm = Some(sample);
                    shared.1.notify_one();
                }
            });
            let monitor = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(
                NSEventMask::LeftMouseDown,
                &block,
            );
            if monitor.is_none() {
                log::error!("global mouse monitor unavailable; falling back to 30 Hz poller");
                lock_shared(&shared.0).poll_mode = true;
            }
            monitor.map(|m| unsafe {
                objc2::rc::Retained::cast_unchecked::<objc2_foundation::NSObject>(m)
            })
        };
        Ok(DragMonitor {
            monitor,
            shared,
            thread: Some(thread),
        })
    }
}

fn poll_loop(sender: async_channel::Sender<DragEvent>, shared: Arc<(Mutex<Shared>, Condvar)>) {
    let mut tracker = DragTracker::new();
    let mut previous_button_down = false;
    loop {
        {
            let mut guard = lock_shared(&shared.0);
            if guard.stop {
                return;
            }
            if let Some(sample) = guard.pending_arm.take() {
                tracker.arm(&sample);
            }
            if !guard.poll_mode && !tracker.is_armed() {
                let guard_wait = shared.1.wait(guard);
                drop(guard_wait);
                continue;
            }
        }
        let sample = sample_input();
        if lock_shared(&shared.0).poll_mode {
            if sample.primary_button_down && !previous_button_down && !tracker.is_armed() {
                tracker.arm(&sample);
            }
            previous_button_down = sample.primary_button_down;
        }
        for event in tracker.update(&sample, read_drag_pasteboard_files) {
            if let Err(error) = sender.try_send(event) {
                log::debug!("drag event dropped: {error}");
            }
        }
        std::thread::sleep(if tracker.is_armed() {
            Duration::from_millis(4)
        } else {
            Duration::from_millis(33)
        });
    }
}

impl Drop for DragMonitor {
    fn drop(&mut self) {
        {
            let mut guard = lock_shared(&self.shared.0);
            guard.stop = true;
            self.shared.1.notify_all();
        }
        if let Some(monitor) = self.monitor.take() {
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
        if let Some(thread) = self.thread.take()
            && let Err(payload) = thread.join()
        {
            log::warn!("drag monitor thread panicked: {payload:?}");
        }
    }
}

// ==== panel.rs: overlay NSPanel control (main thread only) ====

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// !Send: wraps the NSWindow (NSPanel) backing a gpui window.
pub struct Panel {
    window: objc2::rc::Retained<NSWindow>,
    /// Content is held hidden by `conceal`: the next motion starts from 0
    /// whatever the presentation layer reports.
    concealed: std::cell::Cell<bool>,
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Panel {
    /// `view` is the AppKit NSView pointer from a raw-window-handle.
    ///
    /// # Safety
    /// `view` must point to a live NSView that currently belongs to a window.
    pub unsafe fn from_ns_view(view: NonNull<c_void>) -> Option<Panel> {
        let view = unsafe { &*(view.as_ptr() as *const NSView) };
        view.window().map(|window| Panel {
            window,
            concealed: std::cell::Cell::new(false),
            _not_send: std::marker::PhantomData,
        })
    }

    pub fn configure_overlay(&self) {
        self.window.setOpaque(false);
        self.window.setBackgroundColor(Some(&NSColor::clearColor()));
        self.window.setHasShadow(false);
        self.window.setHidesOnDeactivate(false);
        self.window.setCanHide(false);
        self.window.setIgnoresMouseEvents(false);
        self.window
            .setAnimationBehavior(NSWindowAnimationBehavior::None);
        self.window.setLevel(NSPopUpMenuWindowLevel + 1);
        self.window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
    }

    /// The soft drop shadow macOS draws under the window's visible content
    /// (the same one the woi menu has).
    pub fn set_shadow(&self, shadow: bool) {
        self.window.setHasShadow(shadow);
    }

    /// Position the window fully inside the screen containing `desired_center`
    /// and order it front. Returns the actual wheel center (CG coordinates).
    pub fn show_centered_at(&self, desired_center: ScreenPoint) -> ScreenPoint {
        let frame = self.window.frame();
        let size = (frame.size.width, frame.size.height);
        let screen = screen_rects()
            .into_iter()
            .find(|rect| {
                desired_center.x >= rect.x
                    && desired_center.x < rect.x + rect.width
                    && desired_center.y >= rect.y
                    && desired_center.y < rect.y + rect.height
            })
            .unwrap_or(ScreenRect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1200.0,
            });
        let center = clamp_to_screen(desired_center, size, screen);
        let primary_height = primary_screen_height();
        self.window.setAlphaValue(1.0);
        self.window.setIgnoresMouseEvents(false);
        self.window.setFrameOrigin(NSPoint::new(
            center.x - size.0 / 2.0,
            primary_height - center.y - size.1 / 2.0,
        ));
        self.window.orderFrontRegardless();
        center
    }

    /// Keep the window ordered-in but invisible and click-through. (An
    /// off-screen origin is clamped back on-screen by AppKit, so alpha is the
    /// only workable park strategy.)
    pub fn park(&self) {
        self.window.setAlphaValue(0.0);
        self.window.setIgnoresMouseEvents(true);
        self.conceal();
        self.window.orderFrontRegardless();
    }

    /// Show at `center`, ordering the window in if it was retired.
    pub fn show_moved(&self, center: ScreenPoint) {
        let frame = self.window.frame();
        let primary_height = primary_screen_height();
        self.window.setAlphaValue(1.0);
        self.window.setIgnoresMouseEvents(false);
        self.window.setFrameOrigin(NSPoint::new(
            center.x - frame.size.width / 2.0,
            primary_height - center.y - frame.size.height / 2.0,
        ));
        if !self.window.isVisible() {
            self.window.orderFrontRegardless();
        }
    }

    /// Take the window off screen entirely. A parked window still counts as
    /// visible, so gpui keeps its display link ticking; a retired one costs
    /// nothing while idle. `park` brings it back.
    pub fn retire(&self) {
        self.window.orderOut(None);
    }

    /// Pixels per point of the screen the window is on.
    pub fn backing_scale(&self) -> f64 {
        self.window.backingScaleFactor()
    }

    /// Ordered in (parked or shown), as opposed to retired.
    pub fn is_ordered_in(&self) -> bool {
        self.window.isVisible()
    }

    /// Parked-position inverse of `show_moved`.
    pub fn hide_moved(&self) {
        self.window.setAlphaValue(0.0);
        self.window.setIgnoresMouseEvents(true);
    }

    /// True when the panel is actually shown to the user (alpha > 0.5 and
    /// not click-through) — the park state has alpha 0 + ignoresMouseEvents.
    pub fn is_shown(&self) -> bool {
        self.window.alphaValue() > 0.5 && !self.window.ignoresMouseEvents()
    }

    /// Set up a borderless, focusable menu window: transparent (a glass
    /// backdrop draws the surface), floating above normal windows, on every
    /// Space.
    pub fn configure_menu(&self) {
        self.window.setOpaque(false);
        self.window.setBackgroundColor(Some(&NSColor::clearColor()));
        self.window.setHasShadow(true);
        self.window.setHidesOnDeactivate(false);
        self.window.setLevel(NSPopUpMenuWindowLevel - 1);
        self.window.setCollectionBehavior(
            NSWindowCollectionBehavior::MoveToActiveSpace
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
    }

    /// Put the window in the exact center of the screen under the mouse
    /// pointer (the whole screen, not just the area below the menu bar),
    /// make it key and bring it front.
    pub fn show_dead_center(&self) {
        let cursor = sample_input().cursor;
        let screens = screen_rects();
        let screen = screens
            .iter()
            .find(|rect| {
                cursor.x >= rect.x
                    && cursor.x < rect.x + rect.width
                    && cursor.y >= rect.y
                    && cursor.y < rect.y + rect.height
            })
            .or(screens.first())
            .copied()
            .unwrap_or(ScreenRect {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1200.0,
            });
        let frame = self.window.frame();
        let (left, top) = dead_center_origin(screen, (frame.size.width, frame.size.height));
        self.window.setAlphaValue(1.0);
        self.window.setIgnoresMouseEvents(false);
        self.window.setFrameOrigin(NSPoint::new(
            left,
            primary_screen_height() - top - frame.size.height,
        ));
        self.window.makeKeyAndOrderFront(None);
        self.window.orderFrontRegardless();
    }

    /// Make an already visible window key and bring it to the front.
    pub fn bring_front(&self) {
        self.window.makeKeyAndOrderFront(None);
        self.window.orderFrontRegardless();
    }

    /// The underlying NSWindow (main thread only).
    pub fn window(&self) -> objc2::rc::Retained<NSWindow> {
        self.window.clone()
    }
}

fn primary_screen_height() -> f64 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 1200.0;
    };
    NSScreen::screens(mtm)
        .firstObject()
        .map(|s| s.frame().size.height)
        .unwrap_or(1200.0)
}

/// All NSScreen frames converted to CG top-left screen coordinates.
pub fn screen_rects() -> Vec<ScreenRect> {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("screen_rects called off the main thread");
        return Vec::new();
    };
    let screens = NSScreen::screens(mtm);
    let primary_height = screens
        .firstObject()
        .map(|s| s.frame().size.height)
        .unwrap_or(0.0);
    screens
        .iter()
        .map(|screen| {
            let frame = screen.frame();
            ScreenRect {
                x: frame.origin.x,
                y: primary_height - frame.origin.y - frame.size.height,
                width: frame.size.width,
                height: frame.size.height,
            }
        })
        .collect()
}

/// Top-left origin (CG coordinates) that puts a window of `size` exactly in
/// the middle of `screen`, rounded to whole points so it renders crisply.
pub fn dead_center_origin(screen: ScreenRect, size: (f64, f64)) -> (f64, f64) {
    (
        (screen.x + (screen.width - size.0) / 2.0).round(),
        (screen.y + (screen.height - size.1) / 2.0).round(),
    )
}

/// Clamp a wheel center so the window stays fully inside `screen`;
/// oversized windows center on the screen instead.
pub fn clamp_to_screen(center: ScreenPoint, size: (f64, f64), screen: ScreenRect) -> ScreenPoint {
    let clamp_axis = |c: f64, s: f64, lo: f64, hi: f64| {
        if s >= hi - lo {
            (lo + hi) / 2.0
        } else {
            c.clamp(lo + s / 2.0, hi - s / 2.0)
        }
    };
    ScreenPoint {
        x: clamp_axis(center.x, size.0, screen.x, screen.x + screen.width),
        y: clamp_axis(center.y, size.1, screen.y, screen.y + screen.height),
    }
}

// ==== tests ====

#[cfg(test)]
mod tests {
    use super::*;

    fn drag_sample(
        down: bool,
        count: i64,
        x: f64,
        y: f64,
        modifiers: ModifierState,
    ) -> InputSample {
        InputSample {
            primary_button_down: down,
            cursor: ScreenPoint { x, y },
            modifiers,
            drag_pasteboard_change_count: count,
        }
    }

    fn files() -> Vec<PathBuf> {
        vec![PathBuf::from("/tmp/a.txt")]
    }

    fn no_files() -> Vec<PathBuf> {
        Vec::new()
    }

    #[test]
    fn plain_click_no_events() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(
            true,
            0,
            100.0,
            100.0,
            ModifierState::default(),
        ));
        assert!(tracker.is_armed());
        assert!(
            tracker
                .update(
                    &drag_sample(true, 0, 101.0, 101.0, ModifierState::default()),
                    files
                )
                .is_empty()
        );
        assert!(
            tracker
                .update(
                    &drag_sample(false, 0, 101.0, 101.0, ModifierState::default()),
                    files
                )
                .is_empty()
        );
        assert!(!tracker.is_armed());
    }

    #[test]
    fn window_drag_no_change_count() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        let events = tracker.update(
            &drag_sample(true, 5, 500.0, 500.0, ModifierState::default()),
            files,
        );
        assert!(events.is_empty());
        assert!(tracker.is_armed());
    }

    #[test]
    fn file_drag_fires_started() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        let events = tracker.update(
            &drag_sample(true, 6, 50.0, 0.0, ModifierState::default()),
            files,
        );
        assert!(
            matches!(events.as_slice(), [DragEvent::Started { files, .. }] if files.len() == 1)
        );
    }

    #[test]
    fn drag_without_files_becomes_ignored() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        for _ in 0..=EMPTY_READ_RETRIES {
            let events = tracker.update(
                &drag_sample(true, 6, 50.0, 0.0, ModifierState::default()),
                no_files,
            );
            assert!(events.is_empty());
        }
        assert!(
            tracker
                .update(
                    &drag_sample(true, 6, 60.0, 0.0, ModifierState::default()),
                    files
                )
                .is_empty()
        );
        assert!(
            tracker
                .update(
                    &drag_sample(false, 6, 60.0, 0.0, ModifierState::default()),
                    files
                )
                .is_empty()
        );
        assert!(!tracker.is_armed());
    }

    #[test]
    fn one_pixel_starts() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        assert!(
            tracker
                .update(
                    &drag_sample(true, 6, 0.5, 0.0, ModifierState::default()),
                    files
                )
                .is_empty()
        );
        assert!(tracker.is_armed());
        let events = tracker.update(
            &drag_sample(true, 6, 1.0, 0.0, ModifierState::default()),
            files,
        );
        assert!(matches!(events.as_slice(), [DragEvent::Started { .. }]));
    }

    #[test]
    fn shift_held_at_start_opens_once() {
        let mut tracker = DragTracker::new();
        let mods = ModifierState {
            shift: true,
            ..Default::default()
        };
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, mods));
        let events = tracker.update(&drag_sample(true, 6, 50.0, 0.0, mods), files);
        assert!(matches!(
            events.as_slice(),
            [
                DragEvent::Started { .. },
                DragEvent::ModifierPressed {
                    modifier: Modifier::Shift,
                    ..
                }
            ]
        ));
        assert!(
            tracker
                .update(&drag_sample(true, 6, 60.0, 0.0, mods), files)
                .is_empty()
        );
    }

    #[test]
    fn files_written_late_still_start() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        let sample = drag_sample(true, 6, 10.0, 0.0, ModifierState::default());
        for _ in 0..5 {
            assert!(tracker.update(&sample, Vec::new).is_empty());
        }
        let events = tracker.update(&sample, files);
        assert!(matches!(events.as_slice(), [DragEvent::Started { .. }]));
    }

    #[test]
    fn start_held_modifier_repress_emits() {
        let mut tracker = DragTracker::new();
        let mods = ModifierState {
            shift: true,
            ..Default::default()
        };
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, mods));
        tracker.update(&drag_sample(true, 6, 50.0, 0.0, mods), files);
        // release shift mid-drag, then press again -> must emit
        tracker.update(
            &drag_sample(true, 6, 60.0, 0.0, ModifierState::default()),
            files,
        );
        let events = tracker.update(&drag_sample(true, 6, 60.0, 0.0, mods), files);
        assert!(matches!(
            events.as_slice(),
            [DragEvent::ModifierPressed {
                modifier: Modifier::Shift,
                ..
            }]
        ));
    }

    #[test]
    fn file_url_parsing() {
        assert_eq!(
            file_url_path("file:///tmp/a%20b.png"),
            Some(PathBuf::from("/tmp/a b.png"))
        );
        assert_eq!(
            file_url_path("file:///p%C3%A9tala.png"),
            Some(PathBuf::from("/pétala.png"))
        );
        assert_eq!(file_url_path("https://x/y"), None);
    }

    #[test]
    fn modifier_tap_mid_drag() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        tracker.update(
            &drag_sample(true, 6, 50.0, 0.0, ModifierState::default()),
            files,
        );
        let mods = ModifierState {
            shift: true,
            ..Default::default()
        };
        let events = tracker.update(&drag_sample(true, 6, 60.0, 0.0, mods), files);
        assert!(matches!(
            events.as_slice(),
            [DragEvent::ModifierPressed {
                modifier: Modifier::Shift,
                ..
            }]
        ));
        let events = tracker.update(
            &drag_sample(true, 6, 60.0, 0.0, ModifierState::default()),
            files,
        );
        assert!(matches!(
            events.as_slice(),
            [DragEvent::ModifierReleased {
                modifier: Modifier::Shift
            }]
        ));
    }

    #[test]
    fn two_modifiers_in_order() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        tracker.update(
            &drag_sample(true, 6, 50.0, 0.0, ModifierState::default()),
            files,
        );
        let mods = ModifierState {
            control: true,
            shift: true,
            ..Default::default()
        };
        let events = tracker.update(&drag_sample(true, 6, 60.0, 0.0, mods), files);
        assert!(matches!(
            events.as_slice(),
            [
                DragEvent::ModifierPressed {
                    modifier: Modifier::Shift,
                    ..
                },
                DragEvent::ModifierPressed {
                    modifier: Modifier::Control,
                    ..
                }
            ]
        ));
    }

    #[test]
    fn press_release_press_emits_twice() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        tracker.update(
            &drag_sample(true, 6, 50.0, 0.0, ModifierState::default()),
            files,
        );
        let mods = ModifierState {
            option: true,
            ..Default::default()
        };
        assert_eq!(
            tracker
                .update(&drag_sample(true, 6, 60.0, 0.0, mods), files)
                .len(),
            1
        );
        tracker.update(
            &drag_sample(true, 6, 60.0, 0.0, ModifierState::default()),
            files,
        );
        assert_eq!(
            tracker
                .update(&drag_sample(true, 6, 60.0, 0.0, mods), files)
                .len(),
            1
        );
    }

    #[test]
    fn release_while_dragging_emits_ended() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        tracker.update(
            &drag_sample(true, 6, 50.0, 0.0, ModifierState::default()),
            files,
        );
        let events = tracker.update(
            &drag_sample(false, 6, 60.0, 10.0, ModifierState::default()),
            files,
        );
        assert!(matches!(events.as_slice(), [DragEvent::Ended { .. }]));
        assert!(!tracker.is_armed());
    }

    #[test]
    fn release_before_detection_disarms() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        assert!(
            tracker
                .update(
                    &drag_sample(false, 5, 0.0, 0.0, ModifierState::default()),
                    files
                )
                .is_empty()
        );
        assert!(!tracker.is_armed());
    }

    #[test]
    fn second_drag_rearms() {
        let mut tracker = DragTracker::new();
        tracker.arm(&drag_sample(true, 5, 0.0, 0.0, ModifierState::default()));
        tracker.update(
            &drag_sample(true, 6, 50.0, 0.0, ModifierState::default()),
            files,
        );
        tracker.update(
            &drag_sample(false, 6, 60.0, 0.0, ModifierState::default()),
            files,
        );
        tracker.arm(&drag_sample(true, 6, 0.0, 0.0, ModifierState::default()));
        let events = tracker.update(
            &drag_sample(true, 7, 50.0, 0.0, ModifierState::default()),
            files,
        );
        assert!(matches!(events.as_slice(), [DragEvent::Started { .. }]));
    }

    #[test]
    fn dead_center_on_primary_and_secondary_screens() {
        let primary = ScreenRect {
            x: 0.0,
            y: 0.0,
            width: 1512.0,
            height: 982.0,
        };
        assert_eq!(dead_center_origin(primary, (560.0, 400.0)), (476.0, 291.0));
        // a second display to the left, offset vertically
        let left = ScreenRect {
            x: -1920.0,
            y: -200.0,
            width: 1920.0,
            height: 1080.0,
        };
        let (x, y) = dead_center_origin(left, (560.0, 400.0));
        assert_eq!((x + 280.0, y + 200.0), (-960.0, 340.0));
    }

    #[test]
    fn clamp_basic_and_edges() {
        let screen = ScreenRect {
            x: 0.0,
            y: 0.0,
            width: 1000.0,
            height: 800.0,
        };
        let center = clamp_to_screen(ScreenPoint { x: 500.0, y: 400.0 }, (360.0, 360.0), screen);
        assert_eq!(center, ScreenPoint { x: 500.0, y: 400.0 });
        // corner: window must stay inside
        let center = clamp_to_screen(ScreenPoint { x: 10.0, y: 790.0 }, (360.0, 360.0), screen);
        assert_eq!(center, ScreenPoint { x: 180.0, y: 620.0 });
        // larger than screen -> centered
        let center = clamp_to_screen(ScreenPoint { x: 0.0, y: 0.0 }, (2000.0, 2000.0), screen);
        assert_eq!(center, ScreenPoint { x: 500.0, y: 400.0 });
        // offset screen
        let screen2 = ScreenRect {
            x: 100.0,
            y: 50.0,
            width: 500.0,
            height: 400.0,
        };
        let center = clamp_to_screen(ScreenPoint { x: 120.0, y: 60.0 }, (100.0, 100.0), screen2);
        assert_eq!(center, ScreenPoint { x: 150.0, y: 100.0 });
    }
}
