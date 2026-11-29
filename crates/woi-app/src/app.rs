//! GPUI glue: owns the engine, drag monitor, wheel window + panel, executes effects.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    ActivationPolicy, App, AsyncApp, Bounds, Point, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, prelude::*, px, size,
};
use gpui_platform::application;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use woi_core::{Engine, Format};
use woi_mac::{
    DragEvent, DragMonitor, MenuCommand, Modifier, Panel, ScreenPoint, airdrop, choose_folder,
    copy_paths_to_clipboard, open_terminal, terminal_directory,
};

use crate::controller::{
    ActionOutcome, Controller, Effect, HudState, Input, TransferVerb, WheelKind,
};
use crate::home::{HOME_HEIGHT, HOME_RADIUS, HOME_WIDTH, HomeCommand, HomeView};
use crate::hud::{HUD_HEIGHT, HUD_WIDTH, HudView};
use crate::settings::Settings;
use crate::settings_view::{SETTINGS_HEIGHT, SETTINGS_WIDTH, SettingsView};
use crate::theme::{self};
use crate::wheel::FileAction;
use crate::wheel::WheelView;

/// Borderless, click-through popup; `inactive_frame_interval: None` because
/// these panels are never key, and gpui otherwise caps inactive windows at
/// ~30 fps, which made the open animation step.
fn popup_options(width: f32, height: f32) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered_at(
            Point::new(px(200.), px(200.)),
            size(px(width), px(height)),
        ))),
        titlebar: None,
        window_background: WindowBackgroundAppearance::Transparent,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        inactive_frame_interval: None,
        ..Default::default()
    }
}

fn panel_for<V: 'static>(handle: &gpui::WindowHandle<V>, cx: &mut App) -> Option<Rc<Panel>> {
    handle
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
        .map(Rc::new)
}

fn open_wheel_window(
    cx: &mut App,
    controller: Rc<RefCell<Controller>>,
    sink: Rc<dyn Fn(Vec<Effect>)>,
) -> Option<(gpui::WindowHandle<WheelView>, Rc<Panel>)> {
    let warm_controller = Rc::clone(&controller);
    let handle = cx
        .open_window(
            popup_options(theme::WINDOW_SIZE, theme::WINDOW_SIZE),
            |_window, cx| {
                cx.new(|_cx| {
                    let mut view = WheelView::new(controller);
                    view.effect_sink = Some(sink);
                    view
                })
            },
        )
        .map_err(|error| log::error!("wheel window: {error}"))
        .ok()?;
    let panel = panel_for(&handle, cx)?;
    let parked = Rc::clone(&panel);
    handle
        .update(cx, |view, _window, _cx| {
            view.panel = Some(Rc::clone(&panel))
        })
        .ok();
    cx.spawn(async move |cx: &mut AsyncApp| {
        parked.configure_overlay();
        parked.set_shadow(true);
        parked.park();
        parked.conceal();
        let t0 = Instant::now();
        // warm the renderer with real wheel content while parked (alpha 0)
        let origin = ScreenPoint { x: 0.0, y: 0.0 };
        let steps = [
            vec![
                Input::DragStarted {
                    files: vec![PathBuf::from("/tmp/woi-warm.png")],
                },
                Input::ModifierPressed {
                    modifier: Modifier::Shift,
                    cursor: origin,
                },
            ],
            vec![Input::ModifierPressed {
                modifier: Modifier::Control,
                cursor: origin,
            }],
            vec![Input::DragEnded],
        ];
        for (index, inputs) in steps.into_iter().enumerate() {
            if index > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            cx.update(|cx| {
                let mut controller = warm_controller.borrow_mut();
                for input in inputs {
                    controller.update(input);
                }
                drop(controller);
                handle.update(cx, |_view, _w, cx| cx.notify()).ok();
            });
        }
        cx.update(|_cx| warm_controller.borrow_mut().update(Input::GraceExpired));
        log::info!("warm-up done in {}ms", t0.elapsed().as_millis());
        // Fixed at the disc: the content layer's motion scales it with the wheel.
        let inset = (theme::WINDOW_SIZE - 2.0 * theme::DISC_RADIUS) as f64 / 2.0;
        let diameter = 2.0 * theme::DISC_RADIUS as f64;
        // The installed view is retained by its superview; the handle is not needed.
        woi_mac::GlassBackdrop::install(
            &parked,
            woi_mac::ScreenRect {
                x: inset,
                y: inset,
                width: diameter,
                height: diameter,
            },
            theme::DISC_RADIUS as f64,
        );
        // idle until the first drag (see `Panel::retire`)
        if !warm_controller.borrow().is_open() && !parked.is_shown() {
            parked.retire();
        }
    })
    .detach();
    Some((handle, panel))
}

fn open_hud_window(
    cx: &mut App,
    controller: Rc<RefCell<Controller>>,
    sink: Rc<dyn Fn(Vec<Effect>)>,
) -> Option<(gpui::WindowHandle<HudView>, Rc<Panel>)> {
    let handle = cx
        .open_window(popup_options(HUD_WIDTH, HUD_HEIGHT), |_window, cx| {
            cx.new(|_cx| {
                let mut view = HudView::new(controller);
                view.effect_sink = Some(sink);
                view
            })
        })
        .map_err(|error| log::error!("hud window: {error}"))
        .ok()?;
    let panel = panel_for(&handle, cx)?;
    let parked = Rc::clone(&panel);
    cx.spawn(async move |cx: &mut AsyncApp| {
        parked.configure_overlay();
        parked.park();
        let glass = woi_mac::GlassBackdrop::install(
            &parked,
            crate::hud::pill_rect(),
            crate::hud::GLASS_RADIUS as f64,
        );
        cx.update(|cx| {
            handle
                .update(cx, |view, _w, cx| {
                    view.glass = glass.map(Rc::new);
                    cx.notify();
                })
                .ok();
            if !parked.is_shown() {
                parked.retire();
            }
        });
    })
    .detach();
    Some((handle, panel))
}

struct Shell {
    controller: Rc<RefCell<Controller>>,
    wheel: gpui::WindowHandle<WheelView>,
    hud: gpui::WindowHandle<HudView>,
    wheel_panel: Rc<Panel>,
    hud_panel: Rc<Panel>,
    engine: Arc<Engine>,
    app_tx: async_channel::Sender<AppMessage>,
    /// Bumped on every show so a park timer from an earlier close cannot
    /// hide a wheel (or HUD) that was reopened meanwhile.
    wheel_generation: Cell<u64>,
    hud_generation: Cell<u64>,
    /// When the wheel window was last brought back on screen.
    wheel_parked_at: Cell<Option<Instant>>,
    settings: RefCell<Settings>,
    /// The woi menu, created on first use and then only hidden and shown:
    /// destroying a window that had keyboard focus makes AppKit abort
    /// (its Touch Bar observer outlives the window).
    home: RefCell<Option<(gpui::WindowHandle<HomeView>, Rc<Panel>)>>,
    /// The Settings window, kept the same way.
    settings_window: RefCell<Option<(gpui::WindowHandle<SettingsView>, Rc<Panel>)>>,
}

enum AppMessage {
    Ctrl(Input),
    Effects(Vec<Effect>),
    Menu(MenuCommand),
    Home(HomeCommand),
    SettingsChanged(Settings),
    HideSettings,
    Transfer {
        copy: bool,
        files: Vec<PathBuf>,
        destination: PathBuf,
    },
}

/// Engine, controller, both parked panels and the message loop.
fn start_shell(cx: &mut App) -> Option<Rc<Shell>> {
    let engine = Engine::new();
    let outputs = {
        let engine = Arc::clone(&engine);
        move |format: Format| engine.outputs_for(format)
    };
    let tools = {
        let engine = Arc::clone(&engine);
        move |files: &[PathBuf]| engine.tools_for(files)
    };
    let settings = Settings::load();
    let mut controller = Controller::new(Arc::new(outputs)).with_tools(Arc::new(tools));
    controller.set_keys(settings.keys);
    let controller = Rc::new(RefCell::new(controller));
    let (app_tx, app_rx) = async_channel::unbounded::<AppMessage>();
    let sink = effect_sink(&app_tx);
    let (wheel, wheel_panel) = open_wheel_window(cx, Rc::clone(&controller), Rc::clone(&sink))?;
    let (hud, hud_panel) = open_hud_window(cx, Rc::clone(&controller), sink)?;
    let shell = Rc::new(Shell {
        controller,
        wheel,
        hud,
        wheel_panel,
        hud_panel,
        engine,
        app_tx,
        wheel_generation: Cell::new(0),
        hud_generation: Cell::new(0),
        wheel_parked_at: Cell::new(None),
        settings: RefCell::new(settings),
        home: RefCell::new(None),
        settings_window: RefCell::new(None),
    });
    let looped = Rc::clone(&shell);
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(message) = app_rx.recv().await {
            match message {
                AppMessage::Ctrl(input) => dispatch(&looped, input, cx),
                AppMessage::Effects(effects) => execute_effects(&looped, effects, cx),
                AppMessage::Menu(MenuCommand::OpenHome) => open_home(&looped, cx),
                AppMessage::Menu(MenuCommand::OpenSettings) => open_settings(&looped, cx),
                AppMessage::Home(command) => home_command(&looped, command, cx),
                AppMessage::SettingsChanged(settings) => apply_settings(&looped, settings, cx),
                AppMessage::HideSettings => hide_settings(&looped),
                AppMessage::Transfer {
                    copy,
                    files,
                    destination,
                } => transfer(&looped, copy, files, destination, cx),
            }
        }
    })
    .detach();
    Some(shell)
}

fn transfer(shell: &Shell, copy: bool, files: Vec<PathBuf>, destination: PathBuf, cx: &AsyncApp) {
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
                Err(error) => failed.push((file.clone(), error.to_string())),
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
        tx.send(AppMessage::Ctrl(Input::ActionFinished(outcome)))
            .await
            .ok();
    })
    .detach();
}

/// Lowercase extensions only: logging must not touch the disk on the drag path.
fn extensions(files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|file| {
            file.extension().map_or_else(
                || "-".to_string(),
                |ext| ext.to_string_lossy().to_lowercase(),
            )
        })
        .collect()
}

fn dispatch(shell: &Rc<Shell>, input: Input, cx: &mut AsyncApp) {
    match &input {
        Input::DragStarted { files, .. } => {
            log::info!(
                "drag started: {} item(s) {:?}",
                files.len(),
                extensions(files)
            );
            // back on screen (transparent) so the wheel is drawn before any
            // modifier arrives; a closing wheel is left to finish
            if !shell.wheel_panel.is_ordered_in() {
                shell.wheel_panel.park();
                shell.wheel_parked_at.set(Some(Instant::now()));
            }
        }
        Input::ModifierPressed { modifier, .. } => {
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
        Input::ModifierReleased { modifier, held } => {
            log::info!(
                "modifier released: {modifier:?} after {}ms",
                held.as_millis().min(99_999)
            );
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
                // A fresh open always plays from fully hidden; only a close
                // still on screen is reversed from where it is.
                let closing = shell.wheel_panel.is_shown();
                if !closing {
                    shell.wheel_panel.conceal();
                }
                let live = closing
                    || shell
                        .wheel_parked_at
                        .get()
                        .is_some_and(|at| at.elapsed() > Duration::from_millis(50));
                let scale = shell.wheel_panel.backing_scale();
                let actual = shell.wheel_panel.show_centered_at(cursor);
                // moved to a screen with another pixel density: the last
                // frame no longer fits, wait for the redraw
                let live = live && shell.wheel_panel.backing_scale() == scale;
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
                shell.wheel_generation.set(shell.wheel_generation.get() + 1);
                if let Err(error) = shell.wheel.update(cx, |view, _window, cx| {
                    view.reopen(live);
                    cx.notify();
                }) {
                    log::debug!("wheel view update failed: {error}");
                }
                let wheel = shell.wheel;
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    wheel
                        .update(cx, |view, _window, _cx| view.reveal_if_pending())
                        .ok();
                })
                .detach();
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
                let shell = Rc::clone(shell);
                let generation = shell.wheel_generation.get();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(woi_mac::DISMISS_MS + 20))
                        .await;
                    if shell.wheel_generation.get() == generation {
                        cx.update(|_cx| {
                            shell.wheel_panel.hide_moved();
                            retire_if_idle(&shell);
                        });
                    }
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
                shell.hud_generation.set(shell.hud_generation.get() + 1);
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
                let shell = Rc::clone(shell);
                let generation = shell.hud_generation.get();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(140))
                        .await;
                    if shell.hud_generation.get() == generation {
                        cx.update(|_cx| {
                            shell.hud_panel.hide_moved();
                            shell.hud_panel.retire();
                        });
                    }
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
                log::info!(
                    "RunConvert: {} file(s) {:?} -> {}",
                    files.len(),
                    extensions(&files),
                    to.label()
                );
                for (index, file) in files.into_iter().enumerate() {
                    let job = woi_core::Job {
                        input: file,
                        to,
                        output_dir: shell.settings.borrow().output_dir(),
                    };
                    let progress = shell.engine.spawn(job).progress;
                    watch_job(progress, first_job + index as u64, to.label(), shell, cx);
                }
            }
            Effect::RunTool {
                files,
                tool,
                first_job,
            } => {
                log::info!(
                    "RunTool: {} file(s) {:?} -> {:?}",
                    files.len(),
                    extensions(&files),
                    tool
                );
                let jobs: Vec<Vec<PathBuf>> = if tool.combines() {
                    vec![files]
                } else {
                    files.into_iter().map(|file| vec![file]).collect()
                };
                for (index, inputs) in jobs.into_iter().enumerate() {
                    let job = woi_core::ToolJob {
                        tool,
                        inputs,
                        output_dir: shell.settings.borrow().output_dir(),
                    };
                    let progress = shell.engine.spawn_tool(job).progress;
                    watch_job(progress, first_job + index as u64, tool.label(), shell, cx);
                }
            }
            Effect::RunAction { action, files } => {
                run_action(action, files, shell, cx);
            }
        }
    }
}

/// Forward a job's progress and result to the controller as `job_id`.
/// Logs carry only the target and timing, never file names.
fn watch_job(
    progress: async_channel::Receiver<woi_core::Progress>,
    job_id: crate::controller::JobId,
    target: &'static str,
    shell: &Rc<Shell>,
    cx: &mut AsyncApp,
) {
    let started = Instant::now();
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
                woi_core::Progress::Done(path) => terminal = Some(Ok(path)),
                woi_core::Progress::Failed(reason) => terminal = Some(Err(reason)),
                woi_core::Progress::Cancelled => terminal = Some(Err("cancelled".to_string())),
            }
        }
        match &terminal {
            Some(Ok(_)) => log::info!(
                "job {job_id} -> {target} done in {} ms",
                started.elapsed().as_millis()
            ),
            Some(Err(_)) => log::warn!(
                "job {job_id} -> {target} failed after {} ms",
                started.elapsed().as_millis()
            ),
            None => log::warn!("job {job_id} ended without terminal message"),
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

/// Retire the closed wheel once no drag needs it.
fn retire_if_idle(shell: &Shell) {
    if !shell.controller.borrow().is_open() && !shell.wheel_panel.is_shown() {
        shell.wheel_panel.retire();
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

fn effect_sink(tx: &async_channel::Sender<AppMessage>) -> Rc<dyn Fn(Vec<Effect>)> {
    let tx = tx.clone();
    Rc::new(move |effects| {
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

fn install_status_item(menu_tx: async_channel::Sender<AppMessage>) -> Option<woi_mac::StatusItem> {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        log::warn!("status item skipped: not on main thread");
        return None;
    };
    let item = woi_mac::StatusItem::install(
        mtm,
        Box::new(move |command| {
            menu_tx.try_send(AppMessage::Menu(command)).ok();
        }),
    );
    match item.frame() {
        Some((x, y, width, height)) => {
            log::info!("status item: installed frame=({x:.0},{y:.0},{width:.0},{height:.0})");
            if width <= 0.0 {
                log::warn!("status item has zero width — likely not visible");
            }
        }
        None => log::warn!("status item: installed but no button window frame"),
    }
    Some(item)
}

/// Open the woi menu in the dead center of the screen (created on first
/// use, then reused), or bring it back there if it is already showing.
fn open_home(shell: &Rc<Shell>, cx: &mut AsyncApp) {
    let existing = shell.home.borrow().clone();
    let (handle, panel) = match existing {
        Some(existing) => existing,
        None => match create_home(shell, cx) {
            Some(created) => {
                shell.home.replace(Some(created.clone()));
                created
            }
            None => return,
        },
    };
    let keys = shell.settings.borrow().keys;
    handle
        .update(cx, |view, _window, cx| {
            view.keys = keys;
            cx.notify();
        })
        .ok();
    // native window calls stay out of gpui updates (see HANDOFF lesson 5)
    cx.spawn(async move |cx: &mut AsyncApp| {
        panel.show_dead_center();
        handle
            .update(cx, |view, window, cx| {
                window.focus(&view.focus_handle(), cx)
            })
            .ok();
    })
    .detach();
    log::info!("menu opened");
}

fn create_home(
    shell: &Rc<Shell>,
    cx: &mut AsyncApp,
) -> Option<(gpui::WindowHandle<HomeView>, Rc<Panel>)> {
    let keys = shell.settings.borrow().keys;
    let tx = shell.app_tx.clone();
    let on_command: Rc<dyn Fn(HomeCommand)> = Rc::new(move |command| {
        tx.try_send(AppMessage::Home(command)).ok();
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered_at(
            Point::new(px(400.), px(400.)),
            size(px(HOME_WIDTH), px(HOME_HEIGHT)),
        ))),
        titlebar: None,
        window_background: WindowBackgroundAppearance::Transparent,
        focus: true,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let handle = cx.update(|cx| {
        cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                let mut view = HomeView::new(keys, on_command, cx);
                // Clicking elsewhere hides the menu, but only once the mouse
                // is up: dragging a file onto a card starts with a click in
                // another app.
                view.subscriptions.push(cx.observe_window_activation(
                    window,
                    |view, window, cx| {
                        if !window.is_window_active() {
                            let handle = gpui::Window::window_handle(window);
                            let on_command = view.on_command();
                            cx.spawn(async move |_view, cx| {
                                hide_home_when_released(handle, on_command, cx).await
                            })
                            .detach();
                        }
                    },
                ));
                view
            })
        })
        .map_err(|error| log::error!("menu window: {error}"))
        .ok()
    })?;
    let panel = cx.update(|cx| panel_for(&handle, cx))?;
    panel.configure_menu();
    woi_mac::GlassBackdrop::install(
        &panel,
        woi_mac::ScreenRect {
            x: 0.0,
            y: 0.0,
            width: HOME_WIDTH as f64,
            height: HOME_HEIGHT as f64,
        },
        HOME_RADIUS as f64,
    );
    Some((handle, panel))
}

/// After the menu loses focus: hide it once the mouse button is up, unless
/// it got focus back meanwhile (or a drag onto one of its cards is going).
async fn hide_home_when_released(
    window: gpui::AnyWindowHandle,
    on_command: Rc<dyn Fn(HomeCommand)>,
    cx: &mut AsyncApp,
) {
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(120))
            .await;
        if !woi_mac::sample_input().primary_button_down {
            break;
        }
    }
    let inactive = window
        .update(cx, |_, window, _cx| !window.is_window_active())
        .unwrap_or(false);
    if inactive {
        on_command(HomeCommand::Close);
    }
}

fn hide_home(shell: &Rc<Shell>) {
    if let Some((_, panel)) = shell.home.borrow().as_ref() {
        panel.retire();
    }
}

fn home_command(shell: &Rc<Shell>, command: HomeCommand, cx: &mut AsyncApp) {
    match command {
        HomeCommand::Close => hide_home(shell),
        HomeCommand::OpenSettings => {
            hide_home(shell);
            open_settings(shell, cx);
        }
        HomeCommand::Quit => cx.update(|cx| cx.quit()),
        HomeCommand::OpenWheel(kind) => {
            let cursor = woi_mac::sample_input().cursor;
            dispatch(shell, Input::OpenWheel { kind, cursor }, cx);
        }
    }
}

/// Open the Settings window in the middle of the screen (created on first
/// use, then reused).
fn open_settings(shell: &Rc<Shell>, cx: &mut AsyncApp) {
    let existing = shell.settings_window.borrow().clone();
    let (handle, panel) = match existing {
        Some(existing) => existing,
        None => match create_settings(shell, cx) {
            Some(created) => {
                shell.settings_window.replace(Some(created.clone()));
                created
            }
            None => return,
        },
    };
    let settings = shell.settings.borrow().clone();
    handle
        .update(cx, |view, _window, cx| {
            view.refresh(settings);
            cx.notify();
        })
        .ok();
    cx.update(|cx| cx.activate(true));
    cx.spawn(async move |cx: &mut AsyncApp| {
        if !panel.is_ordered_in() {
            panel.show_dead_center();
        } else {
            panel.bring_front();
        }
        handle
            .update(cx, |view, window, cx| {
                window.focus(&view.focus_handle(), cx)
            })
            .ok();
    })
    .detach();
    log::info!("settings opened");
}

fn create_settings(
    shell: &Rc<Shell>,
    cx: &mut AsyncApp,
) -> Option<(gpui::WindowHandle<SettingsView>, Rc<Panel>)> {
    let settings = shell.settings.borrow().clone();
    let tx = shell.app_tx.clone();
    let on_change: Rc<dyn Fn(Settings)> = Rc::new(move |settings| {
        tx.try_send(AppMessage::SettingsChanged(settings)).ok();
    });
    let hide_tx = shell.app_tx.clone();
    let on_close: Rc<dyn Fn()> = Rc::new(move || {
        hide_tx.try_send(AppMessage::HideSettings).ok();
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered_at(
            Point::new(px(400.), px(400.)),
            size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)),
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("woi Settings".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_background: WindowBackgroundAppearance::Opaque,
        focus: true,
        show: false,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let handle = cx.update(|cx| {
        cx.open_window(options, |window, cx| {
            // the close button hides the window instead of destroying it
            let close = Rc::clone(&on_close);
            window.on_window_should_close(cx, move |_window, _cx| {
                close();
                false
            });
            cx.new(|cx| SettingsView::new(settings, on_change, on_close, cx))
        })
        .map_err(|error| log::error!("settings window: {error}"))
        .ok()
    })?;
    let panel = cx.update(|cx| panel_for(&handle, cx))?;
    Some((handle, panel))
}

fn hide_settings(shell: &Rc<Shell>) {
    if let Some((_, panel)) = shell.settings_window.borrow().as_ref() {
        panel.retire();
    }
}

/// Store new settings and apply them to the wheels and an open menu.
fn apply_settings(shell: &Rc<Shell>, settings: Settings, cx: &mut AsyncApp) {
    settings.save();
    shell.controller.borrow_mut().set_keys(settings.keys);
    log::info!(
        "settings: keys {:?}/{:?}/{:?}, save {}",
        settings.keys.convert,
        settings.keys.tools,
        settings.keys.actions,
        if settings.save_folder.is_some() {
            "to a folder"
        } else {
            "next to the original"
        }
    );
    let keys = settings.keys;
    shell.settings.replace(settings);
    let home = shell.home.borrow().as_ref().map(|(handle, _)| *handle);
    if let Some(home) = home {
        home.update(cx, |view, _window, cx| {
            view.keys = keys;
            cx.notify();
        })
        .ok();
    }
}

pub fn run_resident() {
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|loc| format!("{}:{}", loc.file(), loc.line()))
            .unwrap_or_else(|| "unknown".into());
        log::error!("PANIC at {location}: {info}");
    }));
    // Launching woi again while it runs (double-click in Finder, Spotlight,
    // Launchpad) opens the woi menu. gpui only reports it while no window is
    // visible, which is the idle state: the wheel and HUD retire when unused.
    let (reopen_tx, reopen_rx) = async_channel::unbounded::<()>();
    let app = application();
    app.on_reopen(move |_cx| {
        reopen_tx.try_send(()).ok();
    });
    app.run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let Some(shell) = start_shell(cx) else {
            cx.quit();
            return;
        };
        let reopen_app_tx = shell.app_tx.clone();
        cx.spawn(async move |_cx: &mut AsyncApp| {
            while reopen_rx.recv().await.is_ok() {
                log::info!("reopened: showing the woi menu");
                if reopen_app_tx
                    .send(AppMessage::Menu(MenuCommand::OpenHome))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (drag_tx, drag_rx) = async_channel::unbounded::<DragEvent>();
        let monitor = match DragMonitor::start(drag_tx) {
            Ok(monitor) => monitor,
            Err(error) => {
                log::error!("drag monitor failed: {error}");
                cx.quit();
                return;
            }
        };
        let status_item = install_status_item(shell.app_tx.clone());
        let app_tx = shell.app_tx.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            // both live as long as the app: dropping them uninstalls
            let _keep = (monitor, status_item);
            let mut pressed_at = std::collections::HashMap::new();
            while let Ok(event) = drag_rx.recv().await {
                let input = match event {
                    DragEvent::Started { files, .. } => Input::DragStarted { files },
                    DragEvent::ModifierPressed { modifier, cursor } => {
                        pressed_at.insert(modifier, Instant::now());
                        Input::ModifierPressed { modifier, cursor }
                    }
                    DragEvent::ModifierReleased { modifier } => Input::ModifierReleased {
                        modifier,
                        // held since before the drag: never a tap
                        held: pressed_at
                            .remove(&modifier)
                            .map_or(Duration::MAX, |at: Instant| at.elapsed()),
                    },
                    DragEvent::Ended { .. } => Input::DragEnded,
                };
                if app_tx.send(AppMessage::Ctrl(input)).await.is_err() {
                    break;
                }
                cx.update(|_cx| {});
            }
        })
        .detach();
        if let Some(secs) = std::env::var("WOI_EXIT_AFTER_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
        {
            quit_after(cx, Duration::from_secs(secs));
        }
        log::info!("woi ready (v{})", env!("CARGO_PKG_VERSION"));
    });
}

fn quit_after(cx: &mut App, delay: Duration) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(delay).await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Debug/e2e: open a wheel for `input`, drop on `slice`, wait for the HUD's
/// terminal state. Exits 0 on success.
pub fn debug_resident_drop(input: PathBuf, kind: WheelKind, slice: usize) {
    let success = Rc::new(Cell::new(false));
    let success_for_run = Rc::clone(&success);
    application().run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let Some(shell) = start_shell(cx) else {
            cx.quit();
            return;
        };
        let success = success_for_run;
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let cursor = cx.update(|_cx| woi_mac::sample_input().cursor);
            dispatch(
                &shell,
                Input::DragStarted {
                    files: vec![input.clone()],
                },
                cx,
            );
            dispatch(&shell, Input::OpenWheel { kind, cursor }, cx);
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            // invoke the real drop path on slice `slice`
            cx.update(|cx| {
                let count = shell
                    .controller
                    .borrow()
                    .wheel()
                    .map_or(0, |wheel| wheel.slices.len());
                if count == 0 {
                    log::error!("harness: no slices");
                    return;
                }
                let radius = (theme::INNER_RADIUS + theme::OUTER_RADIUS) / 2.0;
                let angle = crate::wheel::mid_angle(count, slice.min(count - 1));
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
                let kind = shell
                    .controller
                    .borrow()
                    .hud()
                    .and_then(|state| match state {
                        HudState::Progress { .. } => None,
                        HudState::Success { .. } => Some("success"),
                        HudState::Warning { .. } => Some("warning"),
                        HudState::Error { .. } => Some("error"),
                    });
                if let Some(kind) = kind {
                    result = kind;
                    break;
                }
            }
            println!("result: {result}");
            success.set(result == "success");
            // newest sibling with a different extension
            if let Some(parent) = input.parent()
                && let Ok(entries) = std::fs::read_dir(parent)
            {
                let newest = entries
                    .filter_map(|entry| entry.ok())
                    .filter(|entry| {
                        entry.path() != input && entry.path().extension() != input.extension()
                    })
                    .max_by_key(|entry| {
                        entry
                            .metadata()
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                    });
                if let Some(newest) = newest {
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

/// Opacity samples of one motion, taken every ~4 ms from the moment it starts.
async fn sample_motion(shell: &Shell, ms: u64, cx: &mut AsyncApp) -> Vec<(u64, f32)> {
    let start = Instant::now();
    let mut samples = Vec::new();
    while start.elapsed() < Duration::from_millis(ms) {
        let opacity = cx.update(|_cx| shell.wheel_panel.presented_opacity());
        if std::env::var_os("WOI_MOTION_TRACE").is_some() && opacity.is_none() {
            println!(
                "      no presentation layer at {}ms",
                start.elapsed().as_millis()
            );
        }
        if let Some(opacity) = opacity {
            samples.push((start.elapsed().as_millis() as u64, opacity));
        }
        cx.background_executor()
            .timer(Duration::from_millis(4))
            .await;
    }
    samples
}

/// Problems with one open (`rising`) or close: a visible first frame, a step
/// against the direction of travel, or not settling in time.
fn motion_faults(samples: &[(u64, f32)], rising: bool) -> Vec<String> {
    let mut faults = Vec::new();
    let (start, end) = if rising { (0.0, 1.0) } else { (1.0, 0.0) };
    if let Some(&(_, first)) = samples.first()
        && (first - start).abs() > 0.15
    {
        faults.push(format!("starts at {first:.2}, expected ~{start}"));
    }
    for pair in samples.windows(2) {
        let step = pair[1].1 - pair[0].1;
        if (rising && step < -0.01) || (!rising && step > 0.01) {
            faults.push(format!(
                "reverses at {}ms ({:.2} -> {:.2})",
                pair[1].0, pair[0].1, pair[1].1
            ));
        }
    }
    match samples.iter().find(|(_, o)| (o - end).abs() < 0.01) {
        Some(&(at, _)) if at > 330 => faults.push(format!("settles late at {at}ms")),
        Some(_) => {}
        None => faults.push(format!(
            "never settles (last {:.2})",
            samples.last().map_or(-1.0, |s| s.1)
        )),
    }
    faults
}

/// Drives the real wheel window through every open/close situation that
/// needs no mouse and checks each motion's on-screen opacity curve.
pub fn debug_motion() {
    let failed = Rc::new(Cell::new(false));
    let failed_for_run = Rc::clone(&failed);
    application().run(move |cx: &mut App| {
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let Some(shell) = start_shell(cx) else {
            cx.quit();
            return;
        };
        let failed = failed_for_run;
        cx.spawn(async move |cx: &mut AsyncApp| {
            let file = std::env::temp_dir().join("woi-motion.png");
            std::fs::write(&file, b"\x89PNG\r\n\x1a\n").ok();
            let cursor = cx.update(|_cx| woi_mac::sample_input().cursor);
            let executor = cx.background_executor().clone();
            let wait = move |ms: u64| executor.timer(Duration::from_millis(ms));
            wait(1500).await;
            let press = |modifier| Input::ModifierPressed { modifier, cursor };
            let release = |modifier| Input::ModifierReleased {
                modifier,
                held: Duration::from_secs(1),
            };
            let drag = || Input::DragStarted {
                files: vec![file.clone()],
            };
            // (name, modifier, ms between drag start and press, idle before)
            let cases = [
                ("first open after launch", Modifier::Shift, 150, 0),
                ("second open", Modifier::Shift, 150, 400),
                ("modifier already down", Modifier::Shift, 0, 400),
                ("tools wheel", Modifier::Command, 150, 400),
                ("actions wheel", Modifier::Control, 150, 400),
                ("after long idle", Modifier::Shift, 150, 3000),
                ("instant tools", Modifier::Command, 0, 400),
            ];
            for (name, modifier, lead, idle) in cases {
                wait(idle).await;
                dispatch(&shell, drag(), cx);
                wait(lead).await;
                dispatch(&shell, press(modifier), cx);
                let open = sample_motion(&shell, 400, cx).await;
                dispatch(&shell, release(modifier), cx);
                let close = sample_motion(&shell, 400, cx).await;
                dispatch(&shell, Input::DragEnded, cx);
                report(name, &open, &close, &failed);
            }
            // reopen while the close is still running, then close for good
            wait(600).await;
            dispatch(&shell, drag(), cx);
            wait(150).await;
            dispatch(&shell, press(Modifier::Shift), cx);
            sample_motion(&shell, 400, cx).await;
            dispatch(&shell, release(Modifier::Shift), cx);
            wait(160).await;
            dispatch(&shell, press(Modifier::Shift), cx);
            let reopen = sample_motion(&shell, 400, cx).await;
            let mid = reopen.first().map_or(0.0, |s| s.1);
            let mut faults = motion_faults(&reopen, true);
            faults.retain(|fault| !fault.starts_with("starts at"));
            if !(0.2..0.95).contains(&mid) {
                faults.push(format!("reopen began at {mid:.2}, expected mid-close"));
            }
            print_result("reopen mid-close", &faults, &failed);
            dispatch(&shell, release(Modifier::Shift), cx);
            dispatch(&shell, Input::DragEnded, cx);
            wait(800).await;
            let retired = cx.update(|_cx| !shell.wheel_panel.is_ordered_in());
            print_result(
                "retired when idle",
                &if retired {
                    vec![]
                } else {
                    vec!["still ordered in".into()]
                },
                &failed,
            );
            std::fs::remove_file(&file).ok();
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    std::process::exit(if failed.get() { 1 } else { 0 });
}

fn report(name: &str, open: &[(u64, f32)], close: &[(u64, f32)], failed: &Cell<bool>) {
    if std::env::var_os("WOI_MOTION_TRACE").is_some() {
        let curve = |samples: &[(u64, f32)]| {
            samples
                .iter()
                .step_by(4)
                .map(|(at, opacity)| format!("{at}:{opacity:.2}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let moves = open.iter().find(|(_, o)| *o > 0.0).map_or(0, |s| s.0);
        println!(
            "      open  {}\n      close {}\n      open starts moving at {moves}ms",
            curve(open),
            curve(close)
        );
    }
    let mut faults: Vec<String> = motion_faults(open, true)
        .into_iter()
        .map(|fault| format!("open {fault}"))
        .collect();
    faults.extend(
        motion_faults(close, false)
            .into_iter()
            .map(|fault| format!("close {fault}")),
    );
    if !faults.is_empty() && std::env::var_os("WOI_MOTION_TRACE").is_some() {
        let early: Vec<String> = open
            .iter()
            .take_while(|(at, _)| *at < 100)
            .map(|(at, opacity)| format!("{at}:{opacity:.2}"))
            .collect();
        println!("      early open {}", early.join(" "));
    }
    print_result(name, &faults, failed);
}

fn print_result(name: &str, faults: &[String], failed: &Cell<bool>) {
    if faults.is_empty() {
        println!("ok    {name}");
    } else {
        failed.set(true);
        println!("FAIL  {name}: {}", faults.join("; "));
    }
}
