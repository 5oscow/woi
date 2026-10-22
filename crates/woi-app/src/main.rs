//! woi spike: a transparent, borderless, non-activating popup window centered on
//! the cursor that accepts file drops. Proves out the GPUI building blocks the
//! radial wheel will need.

use std::time::Duration;

use gpui::{
    ActivationPolicy, App, AsyncApp, Bounds, Context, DisplayId, DragMoveEvent, ExternalPaths,
    FocusHandle, KeyDownEvent, Pixels, Point, Render, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, rgba, size,
};
use gpui_platform::application;

const WINDOW_SIZE: f32 = 320.0;
const CIRCLE_SIZE: f32 = 280.0;
const QUIT_AFTER: Duration = Duration::from_secs(60);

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

/// Cursor position in gpui screen coordinates (top-left origin, points).
fn cursor_position(cx: &App) -> Point<Pixels> {
    // NSEvent.mouseLocation is in AppKit screen coordinates: bottom-left origin.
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

/// The display under the given point, falling back to the primary display.
fn display_at(point: Point<Pixels>, cx: &App) -> Option<DisplayId> {
    cx.displays()
        .into_iter()
        .find(|display| display.bounds().contains(&point))
        .or_else(|| cx.primary_display())
        .map(|display| display.id())
}

fn main() {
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

        handle
            .update(cx, |_view, window, _cx| {
                println!("window opened: bounds={:?}", window.bounds());
            })
            .expect("window handle update failed");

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
