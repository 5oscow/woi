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

use crate::controller::{Controller, Effect, Input, WheelKind};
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
) -> Result<(gpui::WindowHandle<WheelView>, Panel), String> {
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
            |_window, cx| cx.new(|_cx| WheelView::new(controller)),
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
    panel.configure_overlay();
    panel.park();
    Ok((handle, panel))
}

fn execute_effects(
    effects: Vec<Effect>,
    handle: &gpui::WindowHandle<WheelView>,
    panel: &Rc<Panel>,
    engine: &std::sync::Arc<Engine>,
    cx: &mut AsyncApp,
) {
    for effect in effects {
        match effect {
            Effect::ShowWheel { cursor, .. } => {
                let _ = panel.show_centered_at(cursor);
                if let Err(error) = handle.update(cx, |view, _window, cx| {
                    view.reopen();
                    cx.notify();
                }) {
                    log::debug!("wheel view update failed: {error}");
                }
            }
            Effect::UpdateWheel => {
                if let Err(error) = handle.update(cx, |_view, _window, cx| cx.notify()) {
                    log::debug!("wheel notify failed: {error}");
                }
            }
            Effect::HideWheel => {
                if let Err(error) = handle.update(cx, |view, _window, cx| {
                    view.begin_close();
                    cx.notify();
                }) {
                    log::debug!("wheel close failed: {error}");
                }
                let panel = Rc::clone(panel);
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(theme::CLOSE_MS + 20))
                        .await;
                    cx.update(|_cx| panel.hide_moved());
                })
                .detach();
            }
            Effect::StartGraceTimer(duration) => {
                let handle = *handle;
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor().timer(duration).await;
                    if let Err(error) = handle.update(cx, |view, _window, cx| {
                        let effects = view.dispatch_input(Input::GraceExpired, cx);
                        for effect in &effects {
                            if matches!(effect, Effect::HideWheel) {
                                view.begin_close();
                            }
                        }
                        cx.notify();
                    }) {
                        log::debug!("grace expired dispatch failed: {error}");
                    }
                })
                .detach();
            }
            Effect::RunConvert { files, to } => {
                for file in files {
                    let job = woi_core::Job {
                        input: file.clone(),
                        to,
                        output_dir: None,
                    };
                    let started = Instant::now();
                    let progress = engine.spawn(job).progress;
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        let mut outcome = None;
                        while let Ok(update) = progress.recv().await {
                            if let woi_core::Progress::Done(path) = &update {
                                outcome = Some(Ok(path.clone()));
                            } else if let woi_core::Progress::Failed(reason) = &update {
                                outcome = Some(Err(reason.clone()));
                            } else if matches!(update, woi_core::Progress::Cancelled) {
                                outcome = Some(Err("cancelled".to_string()));
                            }
                        }
                        match outcome {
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
                        cx.update(|_cx| {});
                    })
                    .detach();
                }
            }
            Effect::RunAction { action, files } => {
                run_action(action, files, cx);
            }
        }
    }
}

#[allow(dead_code)] // fields are consumed by the HUD task that lands next
#[derive(Debug)]
pub enum ActionOutcome {
    CopiedPaths(usize),
    Done {
        verb: &'static str,
        ok: usize,
        failed: Vec<(PathBuf, String)>,
        destination: PathBuf,
    },
    Failed(String),
    Dismissed,
}

fn run_action(action: FileAction, files: Vec<PathBuf>, _cx: &mut AsyncApp) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        log::warn!("action dropped: not on main thread");
        return;
    };
    let outcome = match action {
        FileAction::CopyPath => {
            let count = copy_paths_to_clipboard(mtm, &files);
            log::info!("copied {count} paths to clipboard");
            ActionOutcome::CopiedPaths(count)
        }
        FileAction::Terminal => {
            let dir = terminal_directory(&files[0]);
            match open_terminal(mtm, &dir) {
                Ok(()) => ActionOutcome::Done {
                    verb: "opened",
                    ok: files.len(),
                    failed: Vec::new(),
                    destination: dir,
                },
                Err(error) => ActionOutcome::Failed(error.to_string()),
            }
        }
        FileAction::AirDrop => match airdrop(mtm, &files) {
            Ok(()) => ActionOutcome::Done {
                verb: "shared",
                ok: files.len(),
                failed: Vec::new(),
                destination: PathBuf::new(),
            },
            Err(error) => ActionOutcome::Failed(error.to_string()),
        },
        FileAction::Copy | FileAction::Move => {
            let verb = if matches!(action, FileAction::Copy) {
                "copy"
            } else {
                "move"
            };
            let prompt = if matches!(action, FileAction::Copy) {
                "Copy"
            } else {
                "Move"
            };
            let message = format!("Choose where to {verb} {} item(s)", files.len());
            let initial = files[0].parent().map(PathBuf::from);
            choose_folder(
                mtm,
                prompt,
                &message,
                initial.as_deref(),
                move |chosen| match chosen {
                    Some(destination) => {
                        let is_copy = verb == "copy";
                        let mut ok = 0usize;
                        let mut failed = Vec::new();
                        for file in &files {
                            let result = if is_copy {
                                woi_core::copy_into(file, &destination)
                            } else {
                                woi_core::move_into(file, &destination)
                            };
                            match result {
                                Ok(_) => ok += 1,
                                Err(error) => {
                                    log::warn!("{verb} failed for {}: {error}", file.display());
                                    failed.push((file.clone(), error.to_string()));
                                }
                            }
                        }
                        log::info!("{verb}d {ok} files to {}", destination.display());
                    }
                    None => log::info!("{verb} cancelled"),
                },
            );
            return;
        }
    };
    log::info!("action outcome: {outcome:?}");
}

pub fn run_resident() {
    application().run(|cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let engine = Engine::new();
        let outputs = {
            let engine = engine.clone();
            move |format: Format| engine.outputs_for(format)
        };
        let controller = Rc::new(RefCell::new(Controller::new(std::sync::Arc::new(outputs))));
        let (handle, panel) = match open_wheel_window(cx, Rc::clone(&controller)) {
            Ok(pair) => pair,
            Err(error) => {
                log::error!("{error}");
                cx.quit();
                return;
            }
        };
        let (tx, rx) = async_channel::unbounded::<DragEvent>();
        let monitor = match DragMonitor::start(tx) {
            Ok(monitor) => monitor,
            Err(error) => {
                log::error!("drag monitor failed: {error}");
                cx.quit();
                return;
            }
        };
        let panel = Rc::new(panel);
        cx.spawn({
            let controller = Rc::clone(&controller);
            let panel = Rc::clone(&panel);
            async move |cx: &mut AsyncApp| {
                let _monitor = monitor;
                while let Ok(event) = rx.recv().await {
                    let input = match &event {
                        DragEvent::Started { files, cursor } => Input::DragStarted {
                            files: files.clone(),
                            cursor: *cursor,
                        },
                        DragEvent::ModifierPressed { modifier, cursor } => Input::ModifierPressed {
                            modifier: *modifier,
                            cursor: *cursor,
                        },
                        DragEvent::Ended { .. } => Input::DragEnded,
                    };
                    let effects = controller.borrow_mut().update(input);
                    execute_effects(effects, &handle, &panel, &engine, cx);
                }
            }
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
        let (handle, panel) = match open_wheel_window(cx, Rc::clone(&controller)) {
            Ok(pair) => pair,
            Err(error) => {
                log::error!("{error}");
                cx.quit();
                return;
            }
        };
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
        let panel = Rc::new(panel);
        let engine_for_effects = engine.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            execute_effects(effects, &handle, &panel, &engine_for_effects, cx);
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
