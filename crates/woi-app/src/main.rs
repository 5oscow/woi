//! woi: debug harness + spike. Modes: (default/--spike) transparent drop window,
//! --self-check, --debug-drag, --debug-panel [--debug-panel-autoshow].

use std::time::{Duration, Instant};

use gpui::{
    ActivationPolicy, App, AsyncApp, Bounds, Context, DisplayId, DragMoveEvent, ExternalPaths,
    FocusHandle, KeyDownEvent, Pixels, Point, Render, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, rgba, size,
};
use gpui_platform::application;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use woi_mac::{DragEvent, DragMonitor, Panel, ScreenPoint};

const QUIT_AFTER: Duration = Duration::from_secs(60);

enum Mode {
    Spike,
    SelfCheck,
    DebugDrag,
    DebugPanel { autoshow: bool },
}

fn parse_mode() -> Mode {
    let flags: Vec<String> = std::env::args().skip(1).collect();
    let autoshow = flags.iter().any(|f| f == "--debug-panel-autoshow");
    if flags.iter().any(|f| f == "--self-check") {
        Mode::SelfCheck
    } else if flags.iter().any(|f| f == "--debug-drag") {
        Mode::DebugDrag
    } else if flags.iter().any(|f| f == "--debug-panel") {
        Mode::DebugPanel { autoshow }
    } else {
        Mode::Spike
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("woi=info")).init();
    match parse_mode() {
        Mode::Spike => spike(),
        Mode::SelfCheck => self_check(),
        Mode::DebugDrag => debug_drag(),
        Mode::DebugPanel { autoshow } => debug_panel(autoshow),
    }
}

// =================== spike ===================

const WINDOW_SIZE: f32 = 320.0;
const CIRCLE_SIZE: f32 = 280.0;

struct Spike {
    focus_handle: FocusHandle,
}

impl Spike {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let platform = event.keystroke.modifiers.platform;
        if key == "escape" || (platform && key == "q") {
            println!("quitting on key: {key}");
            cx.quit();
        }
    }

    fn on_drag_move(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        println!("drag move: {:?}", event.event.position);
    }

    fn on_drop(&mut self, paths: &ExternalPaths, _window: &mut Window, _cx: &mut Context<Self>) {
        println!("dropped: {:?}", paths.paths());
    }
}

impl Render for Spike {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(CIRCLE_SIZE))
                    .rounded_full()
                    .bg(rgba(0x000000d9))
                    .border_1()
                    .border_color(rgba(0xffffff1a))
                    .text_color(rgba(0xffffffff))
                    .text_2xl()
                    .child("woi")
                    .drag_over::<ExternalPaths>(|style, _paths, _window, _cx| {
                        style.bg(rgba(0x1f6fb3d9))
                    })
                    .on_drag_move(cx.listener(Self::on_drag_move))
                    .on_drop(cx.listener(Self::on_drop)),
            )
    }
}

fn cursor_position(cx: &App) -> Point<Pixels> {
    let cocoa = objc2_app_kit::NSEvent::mouseLocation();
    let primary_height = cx
        .primary_display()
        .map(|display| display.bounds().size.height)
        .unwrap_or(px(0.));
    point(
        px(cocoa.x as f32),
        px(primary_height.as_f32() - cocoa.y as f32),
    )
}

fn display_at(point: Point<Pixels>, cx: &App) -> Option<DisplayId> {
    cx.displays()
        .into_iter()
        .find(|display| display.bounds().contains(&point))
        .or_else(|| cx.primary_display())
        .map(|display| display.id())
}

fn spike() {
    application().run(|cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let window_size = size(px(WINDOW_SIZE), px(WINDOW_SIZE));
        let cursor = cursor_position(cx);
        let bounds = Bounds::centered_at(cursor, window_size);
        let display_id = display_at(cursor, cx);
        for display in cx.displays() {
            println!("display {:?}: bounds={:?}", display.id(), display.bounds());
        }
        println!("cursor: {cursor:?}, window bounds: {bounds:?}, display: {display_id:?}");
        let handle = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    titlebar: None,
                    window_background: WindowBackgroundAppearance::Transparent,
                    focus: false,
                    show: true,
                    kind: WindowKind::PopUp,
                    is_movable: false,
                    is_resizable: false,
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(Spike::new);
                    let focus_handle = view.read(cx).focus_handle.clone();
                    window.focus(&focus_handle, cx);
                    view
                },
            )
            .expect("failed to open spike window");
        if let Err(error) = handle.update(cx, |_view, window, _cx| {
            println!("window opened: bounds={:?}", window.bounds());
        }) {
            eprintln!("window handle update failed: {error}");
        }
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(QUIT_AFTER).await;
            cx.update(|cx| {
                println!("60s timeout reached, quitting");
                cx.quit();
            });
        })
        .detach();
    });
}

// =================== self-check ===================

fn self_check() {
    let ok = std::rc::Rc::new(std::cell::Cell::new(true));
    let ok_inner = std::rc::Rc::clone(&ok);
    application().run(move |cx: &mut App| {
        let ok = ok_inner;
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let sample = woi_mac::sample_input();
        println!(
            "sample_input: button={} cursor=({:.1},{:.1}) modifiers={:?} change_count={}",
            sample.primary_button_down,
            sample.cursor.x,
            sample.cursor.y,
            sample.modifiers,
            sample.drag_pasteboard_change_count
        );
        println!(
            "pasteboard files now: {:?}",
            woi_mac::read_drag_pasteboard_files()
        );

        let (tx, rx) = async_channel::unbounded();
        let monitor = DragMonitor::start(tx);
        match &monitor {
            Ok(m) => println!(
                "drag monitor installed: global_monitor={:?}",
                m.has_global_monitor()
            ),
            Err(error) => {
                ok.set(false);
                println!("drag monitor FAILED: {error}");
            }
        }
        drop(monitor);
        drop(rx);

        let bounds = Bounds::centered_at(point(px(0.), px(0.)), size(px(360.), px(360.)));
        let handle = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                window_background: WindowBackgroundAppearance::Transparent,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                ..Default::default()
            },
            |_window, cx| cx.new(Spike::new),
        );
        match handle {
            Ok(handle) => {
                let result = handle.update(cx, |_view, window, _cx| {
                    window.window_handle().ok().and_then(|h| {
                        if let RawWindowHandle::AppKit(raw) = h.as_raw() {
                            unsafe { Panel::from_ns_view(raw.ns_view) }
                        } else {
                            None
                        }
                    })
                });
                match result.ok().flatten() {
                    Some(panel) => {
                        panel.configure_overlay();
                        println!(
                            "panel configured: level={} collection_behavior={:?} visible={}",
                            panel.level(),
                            panel.collection_behavior(),
                            panel.is_visible()
                        );
                    }
                    None => {
                        ok.set(false);
                        println!("panel: could not obtain NSView/window");
                    }
                }
            }
            Err(error) => {
                ok.set(false);
                println!("hidden window FAILED: {error}");
            }
        }
        println!("screen_rects: {:?}", woi_mac::screen_rects());
        cx.quit();
    });
    std::process::exit(if ok.get() { 0 } else { 1 });
}

// =================== debug-drag ===================

fn debug_drag() {
    application().run(|cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let started = Instant::now();
        let (tx, rx) = async_channel::unbounded::<DragEvent>();
        let monitor = DragMonitor::start(tx).expect("drag monitor failed to start");
        println!("woi --debug-drag: drag a file from Finder and tap modifiers (Ctrl-C to quit)");
        cx.spawn(async move |cx: &mut AsyncApp| {
            let _monitor = monitor;
            while let Ok(event) = rx.recv().await {
                println!("[{:>6} ms] {event:?}", started.elapsed().as_millis());
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

// =================== debug-panel ===================

const PANEL_SIZE: f32 = 360.0;

struct PanelView {
    focus_handle: FocusHandle,
    files: Vec<String>,
    modifier: Option<&'static str>,
    pending_frame: Option<Instant>,
}

impl PanelView {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            files: Vec::new(),
            modifier: None,
            pending_frame: None,
        }
    }

    fn on_drag_move(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        println!("drag move: {:?}", event.event.position);
    }

    fn on_drop(&mut self, paths: &ExternalPaths, _window: &mut Window, _cx: &mut Context<Self>) {
        println!("drop: {:?}", paths.paths());
    }
}

impl Render for PanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(instant) = self.pending_frame.take() {
            println!("show -> first frame: {} ms", instant.elapsed().as_millis());
        }
        let file_names = self.files.join(", ");
        let modifier = self.modifier.unwrap_or("-");
        div()
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size(px(PANEL_SIZE - 40.))
                    .rounded_full()
                    .bg(rgba(0x000000d9))
                    .border_1()
                    .border_color(rgba(0xffffff1a))
                    .text_color(rgba(0xffffffff))
                    .child(div().text_2xl().child("woi"))
                    .child(div().text_sm().child(format!("mod: {modifier}")))
                    .child(div().text_xs().child(file_names))
                    .drag_over::<ExternalPaths>(|style, _paths, _window, _cx| {
                        style.bg(rgba(0x1f6fb3d9))
                    })
                    .on_drag_move(cx.listener(Self::on_drag_move))
                    .on_drop(cx.listener(Self::on_drop)),
            )
    }
}

fn debug_panel(autoshow: bool) {
    application().run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);

        let bounds = Bounds::centered_at(
            point(px(200.), px(200.)),
            size(px(PANEL_SIZE), px(PANEL_SIZE)),
        );
        let handle = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: None,
                    window_background: WindowBackgroundAppearance::Transparent,
                    focus: false,
                    show: false,
                    kind: WindowKind::PopUp,
                    is_movable: false,
                    is_resizable: false,
                    ..Default::default()
                },
                |_window, cx| cx.new(PanelView::new),
            )
            .expect("failed to open overlay window");

        let panel = handle
            .update(cx, |_view, window, _cx| {
                window.window_handle().ok().and_then(|h| {
                    if let RawWindowHandle::AppKit(raw) = h.as_raw() {
                        unsafe { Panel::from_ns_view(raw.ns_view) }
                    } else {
                        None
                    }
                })
            })
            .ok()
            .flatten()
            .expect("could not get NSView for panel");
        panel.configure_overlay();
        println!("panel ready: level={} hidden", panel.level());

        let (tx, rx) = async_channel::unbounded::<DragEvent>();
        let monitor = DragMonitor::start(tx).expect("drag monitor failed to start");

        let view_handle = handle;
        let panel_view = std::rc::Rc::new(std::cell::RefCell::new(Some(panel)));
        let started = Instant::now();

        cx.spawn({
            let panel_view = std::rc::Rc::clone(&panel_view);
            async move |cx: &mut AsyncApp| {
                let _monitor = monitor;
                while let Ok(event) = rx.recv().await {
                    let ms = started.elapsed().as_millis();
                    println!("[{ms:>6} ms] {event:?}");
                    match &event {
                        DragEvent::Started { files, .. } => {
                            let names: Vec<String> = files
                                .iter()
                                .filter_map(|p| {
                                    p.file_name().map(|n| n.to_string_lossy().into_owned())
                                })
                                .collect();
                            if let Err(error) = view_handle.update(cx, |view, _window, cx| {
                                view.files = names;
                                cx.notify();
                            }) {
                                log::debug!("panel view update failed: {error}");
                            }
                        }
                        DragEvent::ModifierPressed { modifier, cursor } => {
                            let label = match modifier {
                                woi_mac::Modifier::Shift => "Shift",
                                woi_mac::Modifier::Command => "Command",
                                woi_mac::Modifier::Control => "Control",
                                woi_mac::Modifier::Option => "Option",
                            };
                            let shown_at = Instant::now();
                            if let Some(panel) = panel_view.borrow().as_ref() {
                                let actual = panel.show_centered_at(ScreenPoint {
                                    x: cursor.x,
                                    y: cursor.y,
                                });
                                println!(
                                    "panel shown centered at ({:.0},{:.0})",
                                    actual.x, actual.y
                                );
                            }
                            if let Err(error) = view_handle.update(cx, |view, _window, cx| {
                                view.modifier = Some(label);
                                view.pending_frame = Some(shown_at);
                                cx.notify();
                            }) {
                                log::debug!("panel view update failed: {error}");
                            }
                        }
                        DragEvent::Ended { .. } => {
                            if let Some(panel) = panel_view.borrow().as_ref() {
                                panel.hide();
                                println!("panel hidden");
                            }
                        }
                    }
                }
            }
        })
        .detach();

        if autoshow {
            let panel_view = std::rc::Rc::clone(&panel_view);
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let shown_at = Instant::now();
                cx.update(|cx| {
                    let cursor = cursor_position(cx);
                    if let Some(panel) = panel_view.borrow().as_ref() {
                        let actual = panel.show_centered_at(ScreenPoint {
                            x: cursor.x.as_f32() as f64,
                            y: cursor.y.as_f32() as f64,
                        });
                        println!("autoshow at ({:.0},{:.0})", actual.x, actual.y);
                    }
                });
                if let Err(error) = view_handle.update(cx, |view, _window, cx| {
                    view.pending_frame = Some(shown_at);
                    cx.notify();
                }) {
                    log::debug!("panel view update failed: {error}");
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
                cx.update(|_cx| {
                    if let Some(panel) = panel_view.borrow().as_ref() {
                        panel.hide();
                        println!("autoshow hidden");
                    }
                });
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
}
