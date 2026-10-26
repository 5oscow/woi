//! Debug harness modes: --self-check, --debug-drag, --debug-panel(+autoshow/loop).

use std::time::{Duration, Instant};

use gpui::{
    ActivationPolicy, App, AsyncApp, Bounds, Context, DragMoveEvent, ExternalPaths, FocusHandle,
    Pixels, Point, Render, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, div, point, prelude::*, px, rgba, size,
};
use gpui_platform::application;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use woi_mac::{DragEvent, DragMonitor, Panel, ScreenPoint, ScreenRect};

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

// =================== self-check ===================

pub fn self_check() {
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
            |_window, cx| cx.new(PanelView::new),
        );
        let panel_for_check = std::rc::Rc::new(std::cell::RefCell::new(None::<Panel>));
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
                        *panel_for_check.borrow_mut() = Some(panel);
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
        // park -> show -> is_shown -> hide regression check (real sequence)
        if let Some(panel) = panel_for_check.borrow().as_ref() {
            let glass = woi_mac::GlassBackdrop::install(
                panel,
                ScreenRect { x: 0.0, y: 0.0, width: 100.0, height: 100.0 },
                16.0,
            );
            println!("glass: kind={:?} installed={}", glass.as_ref().map(|g| g.kind()), glass.is_some());
            panel.park();
            let parked = !panel.is_shown();
            panel.show_centered_at(ScreenPoint { x: 400.0, y: 400.0 });
            let shown = panel.is_shown();
            panel.hide_moved();
            let hidden = !panel.is_shown();
            println!(
                "park/show/hide: parked={parked} shown={shown} hidden={hidden}"
            );
            ok.set(ok.get() && parked && shown && hidden);
        } else {
            println!("park/show/hide: no panel");
            ok.set(false);
        }
        println!("screen_rects: {:?}", woi_mac::screen_rects());
        // status item check: install, wait 0.3s, print frame
        let status_ok = std::rc::Rc::new(std::cell::Cell::new(false));
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            let item = woi_mac::StatusItem::install(mtm);
            let status_ok = std::rc::Rc::clone(&status_ok);
            let ok_for_exit = ok.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                cx.update(|_cx| {
                    match item.frame() {
                        Some((x, y, width, height)) => {
                            println!(
                                "status item: installed={} frame=({x:.0},{y:.0},{width:.0},{height:.0}) image={}",
                                item.is_installed(),
                                item.image_kind()
                            );
                            status_ok.set(width > 0.0);
                            if width <= 0.0 {
                                println!("status item: WARN zero width");
                            }
                        }
                        None => println!("status item: no button window frame"),
                    }
                    ok_for_exit.set(ok_for_exit.get() && status_ok.get());
                });
                cx.update(|cx| cx.quit());
            })
            .detach();
        } else {
            cx.quit();
        }
    });
    std::process::exit(if ok.get() { 0 } else { 1 });
}

// =================== debug-drag ===================

pub fn debug_drag() {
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

pub fn debug_panel(autoshow: bool) {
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
                        DragEvent::ModifierReleased { .. } => {}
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

        let loop_mode = std::env::args().any(|f| f == "--debug-panel-autoshow-loop");
        if loop_mode {
            // Latency harness: WOI_PARK=order|offscreen|alpha selects strategy.
            let park = std::env::var("WOI_PARK").unwrap_or_else(|_| "order".into());
            println!("latency loop: strategy={park}");
            if let Some(panel) = panel_view.borrow().as_ref() {
                match park.as_str() {
                    "offscreen" => panel.park(),
                    "alpha" => panel.park(),
                    _ => {}
                }
            }
            cx.spawn(async move |cx: &mut AsyncApp| {
                let mut samples = Vec::new();
                cx.background_executor().timer(Duration::from_secs(1)).await;
                for cycle in 0..20 {
                    let shown_at = Instant::now();
                    let cursor = cx.update(|cx| cursor_position(cx));
                    cx.update(|_cx| {
                        if let Some(panel) = panel_view.borrow().as_ref() {
                            let point = ScreenPoint {
                                x: cursor.x.as_f32() as f64,
                                y: cursor.y.as_f32() as f64,
                            };
                            match park.as_str() {
                                "offscreen" | "alpha" => panel.show_moved(point),
                                _ => {
                                    let _ = panel.show_centered_at(point);
                                }
                            }
                        }
                    });
                    let frame_ok = view_handle.update(cx, |view, _window, cx| {
                        view.pending_frame = Some(shown_at);
                        cx.notify();
                    });
                    if let Err(error) = frame_ok {
                        log::debug!("panel view update failed: {error}");
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(400))
                        .await;
                    let elapsed = shown_at.elapsed().as_millis();
                    samples.push(elapsed);
                    println!("cycle {cycle}: {elapsed} ms");
                    cx.update(|_cx| {
                        if let Some(panel) = panel_view.borrow().as_ref() {
                            match park.as_str() {
                                "offscreen" | "alpha" => panel.hide_moved(),
                                _ => panel.hide(),
                            }
                        }
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                }
                samples.sort();
                let p50 = samples.get(samples.len() / 2).copied().unwrap_or(0);
                let p95 = samples
                    .get((samples.len() * 95) / 100)
                    .copied()
                    .unwrap_or(0);
                println!("strategy={park} p50={p50} ms p95={p95} ms");
                cx.update(|cx| cx.quit());
            })
            .detach();
        } else if autoshow {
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
