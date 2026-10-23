//! GPUI glue: owns the engine, drag monitor, wheel window + panel, executes effects.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    ActivationPolicy, App, AsyncApp, Bounds, Context, Point, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use woi_core::{Engine, Format};
use woi_mac::{
    DragEvent, DragMonitor, Modifier, Panel, ScreenPoint, airdrop, choose_folder,
    copy_paths_to_clipboard, open_terminal, terminal_directory,
};

use crate::controller::{ActionOutcome, Controller, Effect, Input, TransferVerb, WheelKind};
use crate::hud::{HUD_HEIGHT, HUD_WIDTH, HudView};
use crate::theme::{self};
use crate::wheel::FileAction;
use crate::wheel::WheelView;

pub fn cursor_screen_point(cx: &App) -> ScreenPoint {
    let cocoa = objc2_app_kit::NSEvent::mouseLocation();
    let primary_height = cx
        .primary_display()
        .map(|display| display.bounds().size.height)
        .unwrap_or(px(0.));
    ScreenPoint {
        x: cocoa.x,
        y: primary_height.as_f32() as f64 - cocoa.y,
    }
}

fn open_wheel_window(
    cx: &mut App,
    controller: Rc<RefCell<Controller>>,
    sink: Rc<dyn Fn(Vec<crate::controller::Effect>)>,
) -> Result<(gpui::WindowHandle<WheelView>, Rc<Panel>), String> {
    let warm_controller = Rc::clone(&controller);
    let bounds = Bounds::centered_at(
        Point::new(px(200.), px(200.)),
        size(px(theme::WINDOW_SIZE), px(theme::WINDOW_SIZE)),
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
            |_window, cx| {
                let sink = sink.clone();
                cx.new(|_cx| {
                    let mut view = WheelView::new(controller);
                    view.effect_sink = Some(sink);
                    view
                })
            },
        )
        .map_err(|error| format!("open_window: {error}"))?;
    let panel = handle
        .update(cx, |_view, window, _cx| {
            window.window_handle().ok().and_then(|handle| {
                if let RawWindowHandle::AppKit(raw) = handle.as_raw() {
                    unsafe { Panel::from_ns_view(raw.ns_view) }
                } else {
                    None
                }
            })
        })
        .ok()
        .flatten()
        .ok_or_else(|| "could not get NSView for panel".to_string())?;
    let panel = Rc::new(panel);
    {
        let panel = Rc::clone(&panel);
        cx.spawn({
            let controller = Rc::clone(&warm_controller);
            async move |cx: &mut AsyncApp| {
                panel.configure_overlay();
                panel.park();
                let t0 = std::time::Instant::now();
                // warm the renderer with real wheel content while parked (alpha 0)
                cx.update(|cx| {
                    let mut c = controller.borrow_mut();
                    c.update(crate::controller::Input::DragStarted {
                        files: vec![std::path::PathBuf::from("/tmp/woi-warm.png")],
                        cursor: woi_mac::ScreenPoint { x: 0.0, y: 0.0 },
                    });
                    c.update(crate::controller::Input::ModifierPressed {
                        modifier: woi_mac::Modifier::Shift,
                        cursor: woi_mac::ScreenPoint { x: 0.0, y: 0.0 },
                    });
                    if let Err(error) = handle.update(cx, |_view, _w, cx| cx.notify()) {
                        log::debug!("warm-up notify failed: {error}");
                    }
                });
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                cx.update(|cx| {
                    controller
                        .borrow_mut()
                        .update(crate::controller::Input::ModifierPressed {
                            modifier: woi_mac::Modifier::Control,
                            cursor: woi_mac::ScreenPoint { x: 0.0, y: 0.0 },
                        });
                    if let Err(error) = handle.update(cx, |_view, _w, cx| cx.notify()) {
                        log::debug!("warm-up notify failed: {error}");
                    }
                });
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                cx.update(|cx| {
                    controller
                        .borrow_mut()
                        .update(crate::controller::Input::DragEnded);
                    if let Err(error) = handle.update(cx, |_view, _w, cx| cx.notify()) {
                        log::debug!("warm-up notify failed: {error}");
                    }
                });
                log::info!("warm-up done in {}ms", t0.elapsed().as_millis());
                let glass = woi_mac::GlassBackdrop::install(
                    &panel,
                    woi_mac::ScreenRect {
                        x: 0.0,
                        y: 0.0,
                        width: theme::WINDOW_SIZE as f64,
                        height: theme::WINDOW_SIZE as f64,
                    },
                    theme::DISC_RADIUS as f64,
                );
                cx.update(|cx| {
                    if let Err(error) = handle.update(cx, |view, _w, cx| {
                        view.glass = glass.map(std::rc::Rc::new);
                        cx.notify();
                    }) {
                        log::debug!("wheel glass attach failed: {error}");
                    }
                });
            }
        })
        .detach();
    }
    Ok((handle, panel))
}

struct Shell {
    controller: Rc<RefCell<Controller>>,
    wheel: gpui::WindowHandle<WheelView>,
    hud: gpui::WindowHandle<HudView>,
    wheel_panel: Rc<Panel>,
    hud_panel: Rc<Panel>,
    engine: std::sync::Arc<Engine>,
    app_tx: async_channel::Sender<AppMessage>,
    // kept only for its Drop (removes the item when the app exits)
    #[allow(dead_code)]
    status_item: Option<woi_mac::StatusItem>,
    mod_detect_at: std::rc::Rc<std::cell::Cell<Option<std::time::Instant>>>,
}

enum AppMessage {
    Ctrl(Input),
    Effects(Vec<crate::controller::Effect>),
    Transfer {
        copy: bool,
        files: Vec<PathBuf>,
        destination: PathBuf,
    },
}

fn open_hud_window(
    cx: &mut App,
    controller: Rc<RefCell<Controller>>,
    sink: Rc<dyn Fn(Vec<crate::controller::Effect>)>,
) -> Result<(gpui::WindowHandle<HudView>, Rc<Panel>), String> {
    let bounds = Bounds::centered_at(
        Point::new(px(200.), px(200.)),
        size(px(HUD_WIDTH), px(HUD_HEIGHT)),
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
            |_window, cx| {
                let sink = sink.clone();
                cx.new(|_cx| {
                    let mut view = HudView::new(controller);
                    view.effect_sink = Some(sink);
                    view
                })
            },
        )
        .map_err(|error| format!("open_window: {error}"))?;
    let panel = handle
        .update(cx, |_view, window, _cx| {
            window.window_handle().ok().and_then(|handle| {
                if let RawWindowHandle::AppKit(raw) = handle.as_raw() {
                    unsafe { Panel::from_ns_view(raw.ns_view) }
                } else {
                    None
                }
            })
        })
        .ok()
        .flatten()
        .ok_or_else(|| "could not get NSView for HUD panel".to_string())?;
    let panel = Rc::new(panel);
    {
        let panel = Rc::clone(&panel);
        cx.spawn(async move |cx: &mut AsyncApp| {
            panel.configure_overlay();
            panel.park();
            let glass = woi_mac::GlassBackdrop::install(
                &panel,
                woi_mac::ScreenRect {
                    x: ((HUD_WIDTH - 300.0) / 2.0) as f64,
                    y: ((HUD_HEIGHT - 64.0) / 2.0) as f64,
                    width: 300.0,
                    height: 64.0,
                },
                32.0,
            );
            cx.update(|cx| {
                if let Err(error) = handle.update(cx, |view, _w, cx| {
                    view.glass = glass.map(std::rc::Rc::new);
                    cx.notify();
                }) {
                    log::debug!("hud glass attach failed: {error}");
                }
            });
        })
        .detach();
    }
    Ok((handle, panel))
}

fn dispatch(shell: &Rc<Shell>, input: Input, cx: &mut AsyncApp) {
    match &input {
        Input::DragStarted { files, .. } => {
            let formats: Vec<_> = files
                .iter()
                .filter_map(|f| woi_core::detect(f).map(|f| f.label()))
                .collect();
            let unknown_ext: Vec<String> = files
                .iter()
                .filter(|f| woi_core::detect(f).is_none() && !f.is_dir())
                .filter_map(|f| {
                    f.extension()
                        .map(|ext| ext.to_string_lossy().to_lowercase())
                })
                .collect();
            let dirs = files.iter().filter(|f| f.is_dir()).count();
            log::info!(
                "drag started: {} file(s), formats={formats:?} unknown_ext={unknown_ext:?} dirs={dirs}",
                files.len()
            );
        }
        Input::ModifierPressed { modifier, .. } => {
            shell.mod_detect_at.set(Some(std::time::Instant::now()));
            log::info!("modifier pressed: {modifier:?}");
        }
        Input::Dropped { paths, offset } => {
            log::info!(
                "drop: {} path(s) at ({:.0},{:.0})",
                paths.len(),
                offset.0,
                offset.1
            );
        }
        Input::JobFinished { job, result } => {
            log::info!(
                "job {job} finished: {}",
                if result.is_ok() { "ok" } else { "failed" }
            );
        }
        Input::ActionFinished(outcome) => {
            log::info!("action outcome: {}", outcome_kind(outcome));
        }
        Input::DragEnded => log::info!("drag ended"),
        _ => {}
    }
    let effects = shell.controller.borrow_mut().update(input);
    execute_effects(shell, effects, cx);
}

fn execute_effects(shell: &Rc<Shell>, effects: Vec<Effect>, cx: &mut AsyncApp) {
    for effect in effects {
        match effect {
            Effect::ShowWheel { kind, cursor } => {
                let detect_ms = shell
                    .mod_detect_at
                    .take()
                    .map(|at| at.elapsed().as_millis());
                shell
                    .wheel
                    .update(cx, |view, _w, cx| {
                        view.perf_detect_ms = detect_ms;
                        view.perf_open_at = Some(std::time::Instant::now());
                        cx.notify();
                    })
                    .ok();
                let actual = shell.wheel_panel.show_centered_at(cursor);
                let slices = shell
                    .controller
                    .borrow()
                    .wheel()
                    .map(|w| w.slices.len())
                    .unwrap_or(0);
                log::info!(
                    "wheel shown ({kind:?}) slices={slices} at ({:.0},{:.0}) clamped ({:.0},{:.0})",
                    cursor.x,
                    cursor.y,
                    actual.x,
                    actual.y
                );
                if let Err(error) = shell.wheel.update(cx, |view, _window, cx| {
                    view.reopen();
                    cx.notify();
                }) {
                    log::debug!("wheel view update failed: {error}");
                }
            }
            Effect::UpdateWheel => {
                if let Err(error) = shell.wheel.update(cx, |_view, _window, cx| cx.notify()) {
                    log::debug!("wheel notify failed: {error}");
                }
            }
            Effect::HideWheel { reason } => {
                log::info!("wheel hidden (reason={reason:?})");
                if let Err(error) = shell.wheel.update(cx, |view, _window, cx| {
                    view.begin_close();
                    cx.notify();
                }) {
                    log::debug!("wheel close failed: {error}");
                }
                let panel = Rc::clone(&shell.wheel_panel);
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(theme::CLOSE_MS + 20))
                        .await;
                    cx.update(|_cx| panel.hide_moved());
                })
                .detach();
            }
            Effect::StartGraceTimer(duration) => {
                let tx = shell.app_tx.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor().timer(duration).await;
                    if let Err(error) = tx.send(AppMessage::Ctrl(Input::GraceExpired)).await {
                        log::debug!("grace send failed: {error}");
                    }
                    cx.update(|_cx| {});
                })
                .detach();
            }
            Effect::ShowHud { cursor } => {
                log::info!("hud shown at ({:.0},{:.0})", cursor.x, cursor.y);
                let centered = clamp_hud(cursor);
                shell.hud_panel.show_moved(centered);
                if let Err(error) = shell.hud.update(cx, |view, _window, cx| {
                    view.reopen();
                    cx.notify();
                }) {
                    log::debug!("hud view update failed: {error}");
                }
            }
            Effect::UpdateHud => {
                if let Err(error) = shell.hud.update(cx, |_view, _window, cx| cx.notify()) {
                    log::debug!("hud notify failed: {error}");
                }
            }
            Effect::HideHud => {
                log::info!("hud hidden");
                if let Err(error) = shell.hud.update(cx, |view, _window, cx| {
                    view.begin_close();
                    cx.notify();
                }) {
                    log::debug!("hud close failed: {error}");
                }
                let panel = Rc::clone(&shell.hud_panel);
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(140))
                        .await;
                    cx.update(|_cx| panel.hide_moved());
                })
                .detach();
            }
            Effect::StartProgressTimer {
                generation,
                duration,
            } => {
                let tx = shell.app_tx.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor().timer(duration).await;
                    if let Err(error) = tx
                        .send(AppMessage::Ctrl(Input::ProgressReveal { generation }))
                        .await
                    {
                        log::debug!("progress reveal send failed: {error}");
                    }
                    cx.update(|_cx| {});
                })
                .detach();
            }
            Effect::StartHudTimer {
                generation,
                duration,
            } => {
                let tx = shell.app_tx.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor().timer(duration).await;
                    if let Err(error) = tx
                        .send(AppMessage::Ctrl(Input::HudTimeout { generation }))
                        .await
                    {
                        log::debug!("hud timer send failed: {error}");
                    }
                    cx.update(|_cx| {});
                })
                .detach();
            }
            Effect::RevealInFinder(paths) => {
                if let Some(mtm) = objc2::MainThreadMarker::new() {
                    woi_mac::reveal_in_finder(mtm, &paths);
                }
            }
            Effect::RunConvert {
                files,
                to,
                first_job,
            } => {
                let from: Vec<_> = files
                    .iter()
                    .filter_map(|file| woi_core::detect(file).map(|file| file.label()))
                    .collect();
                log::info!(
                    "RunConvert: {} file(s) {from:?} -> {}",
                    files.len(),
                    to.label()
                );
                for (index, file) in files.into_iter().enumerate() {
                    let job = woi_core::Job {
                        input: file.clone(),
                        to,
                        output_dir: None,
                    };
                    let started = Instant::now();
                    let job_id = first_job + index as u64;
                    let progress = shell.engine.spawn(job).progress;
                    let tx = shell.app_tx.clone();
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        let mut terminal = None;
                        while let Ok(update) = progress.recv().await {
                            match update {
                                woi_core::Progress::Fraction(fraction) => {
                                    let _ = tx
                                        .send(AppMessage::Ctrl(Input::JobProgress {
                                            job: job_id,
                                            fraction,
                                        }))
                                        .await;
                                }
                                woi_core::Progress::Done(path) => {
                                    terminal = Some(Ok(path));
                                }
                                woi_core::Progress::Failed(reason) => {
                                    terminal = Some(Err(reason));
                                }
                                woi_core::Progress::Cancelled => {
                                    terminal = Some(Err("cancelled".to_string()));
                                }
                            }
                        }
                        match &terminal {
                            Some(Ok(path)) => log::info!(
                                "converted {} -> {} ({}) in {} ms",
                                file.display(),
                                to.label(),
                                path.display(),
                                started.elapsed().as_millis()
                            ),
                            Some(Err(reason)) => log::warn!(
                                "conversion failed {} -> {}: {reason}",
                                file.display(),
                                to.label()
                            ),
                            None => log::warn!("job ended without terminal message"),
                        }
                        let result = terminal.unwrap_or_else(|| Err("no result".to_string()));
                        if let Err(error) = tx
                            .send(AppMessage::Ctrl(Input::JobFinished {
                                job: job_id,
                                result,
                            }))
                            .await
                        {
                            log::debug!("job finished send failed: {error}");
                        }
                        cx.update(|_cx| {});
                    })
                    .detach();
                }
            }
            Effect::RunAction { action, files } => {
                run_action(action, files, shell, cx);
            }
        }
    }
}

fn clamp_hud(cursor: ScreenPoint) -> ScreenPoint {
    let size = (HUD_WIDTH as f64, HUD_HEIGHT as f64);
    let center = ScreenPoint {
        x: cursor.x,
        y: cursor.y - 120.0,
    };
    let screens = woi_mac::screen_rects();
    let screen = screens
        .iter()
        .find(|screen| {
            cursor.x >= screen.x
                && cursor.x <= screen.x + screen.width
                && cursor.y >= screen.y
                && cursor.y <= screen.y + screen.height
        })
        .or(screens.first());
    match screen {
        Some(screen) => woi_mac::clamp_to_screen(center, size, *screen),
        None => center,
    }
}

fn run_action(action: FileAction, files: Vec<PathBuf>, shell: &Rc<Shell>, cx: &mut AsyncApp) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        log::warn!("action dropped: not on main thread");
        return;
    };
    if files.is_empty() {
        log::warn!("action with no files");
        return;
    }
    let outcome = match action {
        FileAction::CopyPath => {
            let count = copy_paths_to_clipboard(mtm, &files);
            ActionOutcome::CopiedPaths(count)
        }
        FileAction::Terminal => {
            let Some(first) = files.first() else {
                log::warn!("action with no files");
                return;
            };
            let dir = terminal_directory(first);
            match open_terminal(mtm, &dir) {
                Ok(()) => ActionOutcome::Silent,
                Err(error) => ActionOutcome::Failed(error.to_string()),
            }
        }
        FileAction::AirDrop => match airdrop(mtm, &files) {
            Ok(()) => ActionOutcome::Silent,
            Err(error) => ActionOutcome::Failed(error.to_string()),
        },
        FileAction::Copy | FileAction::Move => {
            let copy = matches!(action, FileAction::Copy);
            let verb = if copy { "copy" } else { "move" };
            let prompt = if copy { "Copy" } else { "Move" };
            let message = format!("Choose where to {verb} {} item(s)", files.len());
            let initial = files
                .first()
                .and_then(|path| path.parent().map(PathBuf::from));
            let tx = shell.app_tx.clone();
            choose_folder(
                mtm,
                prompt,
                &message,
                initial.as_deref(),
                move |chosen| match chosen {
                    Some(destination) => {
                        if let Err(error) = tx.send_blocking(AppMessage::Transfer {
                            copy,
                            files: files.clone(),
                            destination,
                        }) {
                            log::debug!("transfer send failed: {error}");
                        }
                    }
                    None => log::info!("{verb} cancelled"),
                },
            );
            return;
        }
    };
    dispatch(shell, Input::ActionFinished(outcome), cx);
}

fn effect_sink(
    tx: &async_channel::Sender<AppMessage>,
) -> Rc<dyn Fn(Vec<crate::controller::Effect>)> {
    let tx = tx.clone();
    Rc::new(move |effects| {
        log::info!("effect sink: forwarding {} effect(s)", effects.len());
        if let Err(error) = tx.try_send(AppMessage::Effects(effects)) {
            log::warn!("effect sink send failed: {error}");
        }
    })
}

fn outcome_kind(outcome: &crate::controller::ActionOutcome) -> &'static str {
    use crate::controller::ActionOutcome;
    match outcome {
        ActionOutcome::CopiedPaths(_) => "copied-paths",
        ActionOutcome::Transferred { .. } => "transferred",
        ActionOutcome::Failed(_) => "failed",
        ActionOutcome::Silent => "silent",
    }
}

fn install_status_item() -> Option<woi_mac::StatusItem> {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        log::warn!("status item skipped: not on main thread");
        return None;
    };
    let item = woi_mac::StatusItem::install(mtm);
    match item.frame() {
        Some((x, y, width, height)) => {
            log::info!(
                "status item: installed frame=({x:.0},{y:.0},{width:.0},{height:.0}) image={}",
                item.image_kind()
            );
            if width <= 0.0 {
                log::warn!("status item has zero width — likely not visible");
            }
        }
        None => log::warn!("status item: installed but no button window frame"),
    }
    Some(item)
}

pub fn run_resident() {
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|loc| format!("{}:{}", loc.file(), loc.line()))
            .unwrap_or_else(|| "unknown".into());
        log::error!("PANIC at {location}: {info}");
    }));
    application().run(|cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let engine = Engine::new();
        let outputs = {
            let engine = engine.clone();
            move |format: Format| engine.outputs_for(format)
        };
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        let (app_tx, app_rx) = async_channel::unbounded::<AppMessage>();
        let sink = effect_sink(&app_tx);
        let Ok((wheel, wheel_panel)) =
            open_wheel_window(cx, Rc::clone(&controller), Rc::clone(&sink))
        else {
            log::error!("wheel window failed");
            cx.quit();
            return;
        };
        let Ok((hud, hud_panel)) = open_hud_window(cx, Rc::clone(&controller), Rc::clone(&sink))
        else {
            log::error!("hud window failed");
            cx.quit();
            return;
        };
        let (drag_tx, drag_rx) = async_channel::unbounded::<DragEvent>();
        let monitor = match DragMonitor::start(drag_tx) {
            Ok(monitor) => monitor,
            Err(error) => {
                log::error!("drag monitor failed: {error}");
                cx.quit();
                return;
            }
        };
        let status_item = install_status_item();
        let shell = Rc::new(Shell {
            controller,
            wheel,
            hud,
            wheel_panel,
            hud_panel,
            engine,
            app_tx,
            status_item,
            mod_detect_at: std::rc::Rc::new(std::cell::Cell::new(None)),
        });
        let drag_tx = shell.app_tx.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let _monitor = monitor;
            while let Ok(event) = drag_rx.recv().await {
                let input = match event {
                    DragEvent::Started { files, cursor } => Input::DragStarted { files, cursor },
                    DragEvent::ModifierPressed { modifier, cursor } => {
                        Input::ModifierPressed { modifier, cursor }
                    }
                    DragEvent::Ended { .. } => Input::DragEnded,
                };
                if let Err(error) = drag_tx.send(AppMessage::Ctrl(input)).await {
                    log::debug!("drag forward failed: {error}");
                }
                cx.update(|_cx| {});
            }
        })
        .detach();
        let shell_for_dispatch = Rc::clone(&shell);
        log::info!("woi ready (v{})", env!("CARGO_PKG_VERSION"));
        if let Some(secs) = std::env::var("WOI_EXIT_AFTER_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor()
                    .timer(Duration::from_secs(secs))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
        cx.spawn({
            async move |cx: &mut AsyncApp| {
                loop {
                    let Ok(message) = app_rx.recv().await else {
                        break;
                    };
                    match message {
                        AppMessage::Ctrl(input) => dispatch(&shell_for_dispatch, input, cx),
                        AppMessage::Effects(effects) => {
                            log::info!("effects received: {}", effects.len());
                            execute_effects(&shell_for_dispatch, effects, cx)
                        }
                        AppMessage::Transfer {
                            copy,
                            files,
                            destination,
                        } => {
                            let tx = shell.app_tx.clone();
                            cx.background_spawn(async move {
                                let mut ok = 0usize;
                                let mut failed = Vec::new();
                                for file in &files {
                                    let result = if copy {
                                        woi_core::copy_into(file, &destination)
                                    } else {
                                        woi_core::move_into(file, &destination)
                                    };
                                    match result {
                                        Ok(_) => ok += 1,
                                        Err(error) => {
                                            failed.push((file.clone(), error.to_string()));
                                        }
                                    }
                                }
                                let outcome = ActionOutcome::Transferred {
                                    verb: if copy {
                                        TransferVerb::Copied
                                    } else {
                                        TransferVerb::Moved
                                    },
                                    ok,
                                    failed,
                                    destination,
                                };
                                if let Err(error) = tx
                                    .send(AppMessage::Ctrl(Input::ActionFinished(outcome)))
                                    .await
                                {
                                    log::debug!("action outcome send failed: {error}");
                                }
                            })
                            .detach();
                        }
                    }
                }
            }
        })
        .detach();
    });
}

pub fn debug_resident_show() {
    application().run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let engine = Engine::new();
        let outputs = {
            let engine = engine.clone();
            move |format: Format| engine.outputs_for(format)
        };
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        let Ok((wheel, wheel_panel)) =
            open_wheel_window(cx, Rc::clone(&controller), Rc::new(|_effects| {}))
        else {
            log::error!("wheel window failed");
            cx.quit();
            return;
        };
        let Ok((hud, hud_panel)) =
            open_hud_window(cx, Rc::clone(&controller), Rc::new(|_effects| {}))
        else {
            log::error!("hud window failed");
            cx.quit();
            return;
        };
        let (app_tx, _app_rx) = async_channel::unbounded::<AppMessage>();
        let shell = Rc::new(Shell {
            controller: Rc::clone(&controller),
            wheel,
            hud,
            wheel_panel,
            hud_panel,
            engine,
            app_tx,
            status_item: None,
            mod_detect_at: std::rc::Rc::new(std::cell::Cell::new(None)),
        });
        // feed a real drag started + modifier so the controller has a wheel
        let files = vec![std::env::temp_dir().join("woi-debug-show.png")];
        std::fs::write(&files[0], b"x").ok();
        // schedule show -> hide via the real effect path
        cx.spawn({
            let shell = Rc::clone(&shell);
            async move |cx: &mut AsyncApp| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let cursor = cx.update(|cx| cursor_screen_point(cx));
                dispatch(&shell, Input::DragStarted { files, cursor }, cx);
                dispatch(
                    &shell,
                    Input::ModifierPressed {
                        modifier: woi_mac::Modifier::Shift,
                        cursor,
                    },
                    cx,
                );
                execute_effects(
                    &shell,
                    vec![Effect::ShowWheel {
                        kind: WheelKind::Convert,
                        cursor,
                    }],
                    cx,
                );
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                execute_effects(
                    &shell,
                    vec![Effect::HideWheel {
                        reason: crate::controller::HideReason::Cancel,
                    }],
                    cx,
                );
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}

pub fn debug_resident_drop(input: PathBuf, kind: WheelKind, slice: usize) {
    let success = std::rc::Rc::new(std::cell::Cell::new(false));
    let success_for_run = std::rc::Rc::clone(&success);
    application().run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let engine = Engine::new();
        let outputs = {
            let engine = engine.clone();
            move |format: Format| engine.outputs_for(format)
        };
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        let (app_tx, app_rx) = async_channel::unbounded::<AppMessage>();
        let sink = effect_sink(&app_tx);
        let Ok((wheel, wheel_panel)) =
            open_wheel_window(cx, Rc::clone(&controller), Rc::clone(&sink))
        else {
            log::error!("wheel window failed");
            cx.quit();
            return;
        };
        let Ok((hud, hud_panel)) = open_hud_window(cx, Rc::clone(&controller), Rc::clone(&sink))
        else {
            log::error!("hud window failed");
            cx.quit();
            return;
        };
        let shell = Rc::new(Shell {
            controller: Rc::clone(&controller),
            wheel,
            hud,
            wheel_panel,
            hud_panel,
            engine,
            app_tx: app_tx.clone(),
            status_item: None,
            mod_detect_at: std::rc::Rc::new(std::cell::Cell::new(None)),
        });
        let shell_for_loop = Rc::clone(&shell);
        cx.spawn(async move |cx: &mut AsyncApp| {
            loop {
                let Ok(message) = app_rx.recv().await else {
                    break;
                };
                match message {
                    AppMessage::Ctrl(input) => dispatch(&shell_for_loop, input, cx),
                    AppMessage::Effects(effects) => execute_effects(&shell_for_loop, effects, cx),
                    AppMessage::Transfer { .. } => {}
                }
            }
        })
        .detach();
        let success = success_for_run;
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let cursor = cx.update(|_cx| {
                let sample = woi_mac::sample_input();
                ScreenPoint {
                    x: sample.cursor.x,
                    y: sample.cursor.y,
                }
            });
            dispatch(
                &shell,
                Input::DragStarted {
                    files: vec![input.clone()],
                    cursor,
                },
                cx,
            );
            let modifier = match kind {
                WheelKind::Convert => woi_mac::Modifier::Shift,
                WheelKind::Tools => woi_mac::Modifier::Command,
                WheelKind::Actions => woi_mac::Modifier::Control,
            };
            dispatch(&shell, Input::ModifierPressed { modifier, cursor }, cx);
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            // invoke the real drop path on slice `slice`
            cx.update(|cx| {
                let count = controller
                    .borrow()
                    .wheel()
                    .map(|wheel| wheel.slices.len())
                    .unwrap_or(0);
                if count == 0 {
                    log::error!("harness: no slices");
                    return;
                }
                let per = std::f32::consts::TAU / count as f32;
                let radius = (theme::INNER_RADIUS + theme::OUTER_RADIUS) / 2.0;
                let angle = per * slice.min(count - 1) as f32;
                let offset = (radius * angle.sin(), -radius * angle.cos());
                if let Err(error) = shell.wheel.update(cx, |view, _window, cx| {
                    view.drop_at(vec![input.clone()], offset, cx);
                }) {
                    log::error!("harness drop failed: {error}");
                }
            });
            // poll for a terminal HUD state (max 10 s)
            let mut result = "timeout";
            for _ in 0..50 {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let kind = controller.borrow().hud().map(|state| match state {
                    crate::controller::HudState::Progress { .. } => "progress",
                    crate::controller::HudState::Success { .. } => "success",
                    crate::controller::HudState::Warning { .. } => "warning",
                    crate::controller::HudState::Error { .. } => "error",
                });
                if matches!(kind, Some("success" | "warning" | "error")) {
                    result = kind.unwrap_or("unknown");
                    break;
                }
            }
            println!("result: {result}");
            if result == "success" {
                success.set(true);
            }
            // newest sibling with a different extension
            if let Some(parent) = input.parent()
                && let Ok(mut entries) = std::fs::read_dir(parent).map(|it| {
                    it.filter_map(|entry| entry.ok())
                        .filter(|entry| {
                            entry.path() != input && entry.path().extension() != input.extension()
                        })
                        .collect::<Vec<_>>()
                })
            {
                entries.sort_by_key(|entry| {
                    entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                });
                if let Some(newest) = entries.last() {
                    println!("converted: {}", newest.path().display());
                }
            }
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let wheel_parked = !shell.wheel_panel.is_shown();
            let hud_visible = shell.hud_panel.is_shown();
            println!("wheel parked={wheel_parked} hud_visible={hud_visible}");
            if !wheel_parked {
                success.set(false);
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    std::process::exit(if success.get() { 0 } else { 1 });
}

pub fn run_demo_hud(preset: &str) {
    let preset = preset.to_string();
    application().run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let engine = Engine::new();
        let outputs = {
            let engine = engine.clone();
            move |format: Format| engine.outputs_for(format)
        };
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        let Ok((hud, hud_panel)) =
            open_hud_window(cx, Rc::clone(&controller), Rc::new(|_effects| {}))
        else {
            log::error!("hud window failed");
            cx.quit();
            return;
        };
        // fabricate state through real inputs
        match preset.as_str() {
            "progress" => {
                controller.borrow_mut().update(Input::DragStarted {
                    files: vec![PathBuf::from("/tmp/photo.heic")],
                    cursor: ScreenPoint::default(),
                });
                controller.borrow_mut().update(Input::ModifierPressed {
                    modifier: woi_mac::Modifier::Shift,
                    cursor: ScreenPoint::default(),
                });
                controller.borrow_mut().update(Input::Dropped {
                    paths: vec![PathBuf::from("/tmp/photo.heic")],
                    offset: (0.0, -101.0),
                });
                controller.borrow_mut().update(Input::JobProgress {
                    job: 1,
                    fraction: 0.42,
                });
            }
            "multi" => {
                controller.borrow_mut().update(Input::ActionFinished(
                    crate::controller::ActionOutcome::Transferred {
                        verb: crate::controller::TransferVerb::Moved,
                        ok: 3,
                        failed: Vec::new(),
                        destination: PathBuf::from("/Users/x/Documents"),
                    },
                ));
            }
            "error" => {
                controller.borrow_mut().update(Input::ActionFinished(
                    crate::controller::ActionOutcome::Failed(
                        "decode failed: truncated input".to_string(),
                    ),
                ));
            }
            _ => {
                controller.borrow_mut().update(Input::DragStarted {
                    files: vec![PathBuf::from("/tmp/photo.heic")],
                    cursor: ScreenPoint::default(),
                });
                controller.borrow_mut().update(Input::ModifierPressed {
                    modifier: woi_mac::Modifier::Shift,
                    cursor: ScreenPoint::default(),
                });
                controller.borrow_mut().update(Input::Dropped {
                    paths: vec![PathBuf::from("/tmp/photo.heic")],
                    offset: (0.0, -101.0),
                });
                controller.borrow_mut().update(Input::JobFinished {
                    job: 1,
                    result: Ok(PathBuf::from("/tmp/photo.webp")),
                });
            }
        }
        let cursor = cursor_screen_point(cx);
        let centered = clamp_hud(cursor);
        hud_panel.show_moved(centered);
        let _ = hud.update(cx, |view, _window, cx| {
            view.reopen();
            cx.notify();
        });
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

pub fn run_demo(kind: WheelKind, files: Vec<PathBuf>) {
    application().run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let engine = Engine::new();
        let outputs = {
            let engine = engine.clone();
            move |format: Format| engine.outputs_for(format)
        };
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        let (app_tx, app_rx) = async_channel::unbounded::<AppMessage>();
        let sink = effect_sink(&app_tx);
        let Ok((handle, wheel_panel)) =
            open_wheel_window(cx, Rc::clone(&controller), Rc::clone(&sink))
        else {
            log::error!("wheel window failed");
            cx.quit();
            return;
        };
        let Ok((hud, hud_panel)) = open_hud_window(cx, Rc::clone(&controller), Rc::clone(&sink))
        else {
            log::error!("hud window failed");
            cx.quit();
            return;
        };
        let shell = Rc::new(Shell {
            controller: Rc::clone(&controller),
            wheel: handle,
            hud,
            wheel_panel,
            hud_panel,
            engine: engine.clone(),
            app_tx,
            status_item: None,
            mod_detect_at: std::rc::Rc::new(std::cell::Cell::new(None)),
        });
        let shell_for_loop = Rc::clone(&shell);
        cx.spawn({
            async move |cx: &mut AsyncApp| {
                while let Ok(message) = app_rx.recv().await {
                    match message {
                        AppMessage::Ctrl(input) => dispatch(&shell_for_loop, input, cx),
                        AppMessage::Effects(effects) => {
                            execute_effects(&shell_for_loop, effects, cx)
                        }
                        AppMessage::Transfer { .. } => {}
                    }
                }
            }
        })
        .detach();
        let cursor = cursor_screen_point(cx);
        {
            let mut controller_mut = controller.borrow_mut();
            controller_mut.update(Input::DragStarted {
                files: files.clone(),
                cursor,
            });
        }
        let modifier = match kind {
            WheelKind::Convert => Modifier::Shift,
            WheelKind::Tools => Modifier::Command,
            WheelKind::Actions => Modifier::Control,
        };
        let effects = controller
            .borrow_mut()
            .update(Input::ModifierPressed { modifier, cursor });
        cx.spawn({
            async move |cx: &mut AsyncApp| {
                execute_effects(&shell, effects, cx);
            }
        })
        .detach();
        // demo hub-click quits
        if let Err(error) = handle.update(cx, |view, _window, cx| {
            view.demo_quit = Some(Box::new(|cx: &mut Context<WheelView>| cx.quit()));
            cx.notify();
        }) {
            log::debug!("demo quit hook failed: {error}");
        }
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
            cx.update(|cx| cx.quit());
        })
        .detach();
        // keep controller inside view for drops; no monitor needed
        if let Err(error) = handle.update(cx, |view, _window, _cx| {
            view.demo_mode = true;
        }) {
            log::debug!("demo flag failed: {error}");
        }
    });
}
