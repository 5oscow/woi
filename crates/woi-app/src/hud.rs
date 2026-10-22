//! HUD pill: progress/success/error feedback, parked like the wheel.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Context, PathBuilder, Render, Window, canvas, div, linear_color_stop, linear_gradient, point,
    prelude::*, px,
};

use crate::controller::{Controller, HudState};
use crate::theme::{self, color};

pub const HUD_WIDTH: f32 = 320.0;
pub const HUD_HEIGHT: f32 = 88.0;
const PILL_WIDTH: f32 = 300.0;
const PILL_HEIGHT: f32 = 64.0;
const ENTRY_MS: f32 = 160.0;
const EXIT_MS: f32 = 120.0;

pub struct HudView {
    controller: Rc<RefCell<Controller>>,
    opened_at: Instant,
    closing_at: Option<Instant>,
}

impl HudView {
    pub fn new(controller: Rc<RefCell<Controller>>) -> Self {
        HudView {
            controller,
            opened_at: Instant::now(),
            closing_at: None,
        }
    }

    pub fn reopen(&mut self) {
        self.opened_at = Instant::now();
        self.closing_at = None;
    }

    pub fn begin_close(&mut self) {
        if self.closing_at.is_none() {
            self.closing_at = Some(Instant::now());
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closing_at
            .is_some_and(|instant| instant.elapsed() >= Duration::from_millis(EXIT_MS as u64))
    }

    #[cfg(feature = "snapshot")]
    pub fn settle(&mut self) {
        self.opened_at = Instant::now() - Duration::from_secs(1);
        self.closing_at = None;
    }

    fn on_click(
        &mut self,
        _event: &gpui::MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let effects = self
            .controller
            .borrow_mut()
            .update(crate::controller::Input::HudClicked);
        for effect in &effects {
            if matches!(effect, crate::controller::Effect::HideHud) {
                self.begin_close();
            }
        }
        cx.notify();
    }
}

fn ring_path(
    center_x: f32,
    center_y: f32,
    radius: f32,
    fraction: f32,
) -> Option<gpui::Path<gpui::Pixels>> {
    let mut builder = PathBuilder::stroke(px(2.5));
    let span = std::f32::consts::TAU * fraction;
    let segments = ((span * radius) / 1.5).ceil().max(3.0) as usize;
    for i in 0..=segments {
        let angle = span * i as f32 / segments as f32;
        let point = point(
            px(center_x + radius * angle.sin()),
            px(center_y - radius * angle.cos()),
        );
        if i == 0 {
            builder.move_to(point);
        } else {
            builder.line_to(point);
        }
    }
    builder.build().ok()
}

fn check_path(cx: f32, cy: f32, size: f32) -> Option<gpui::Path<gpui::Pixels>> {
    let mut builder = PathBuilder::stroke(px(2.0));
    builder.move_to(point(px(cx - size * 0.5), px(cy)));
    builder.line_to(point(px(cx - size * 0.1), px(cy + size * 0.4)));
    builder.line_to(point(px(cx + size * 0.5), px(cy - size * 0.45)));
    builder.build().ok()
}

fn cross_path(cx: f32, cy: f32, size: f32) -> Option<gpui::Path<gpui::Pixels>> {
    let half = size * 0.35;
    let mut builder = PathBuilder::fill();
    // small cross as two rects approximated by 8-point polygon
    let arm = size * 0.14;
    for (x, y) in [
        (cx - arm, cy - half),
        (cx + arm, cy - half),
        (cx + arm, cy - arm),
        (cx + half, cy - arm),
        (cx + half, cy + arm),
        (cx + arm, cy + arm),
        (cx + arm, cy + half),
        (cx - arm, cy + half),
        (cx - arm, cy + arm),
        (cx - half, cy + arm),
        (cx - half, cy - arm),
        (cx - arm, cy - arm),
    ] {
        builder.line_to(point(px(x), px(y)));
    }
    builder.close();
    builder.build().ok()
}

impl Render for HudView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(state) = self.controller.borrow().hud().cloned() else {
            return div().size_full();
        };
        let open_t = (self.opened_at.elapsed().as_secs_f32() * 1000.0 / ENTRY_MS).min(1.0);
        let close_t = self
            .closing_at
            .map(|instant| (instant.elapsed().as_secs_f32() * 1000.0 / EXIT_MS).min(1.0))
            .unwrap_or(0.0);
        let opacity = (1.0 - (1.0 - open_t).powi(3)) * (1.0 - close_t);
        let rise = (1.0 - open_t) * 8.0;
        if open_t < 1.0
            || (close_t > 0.0 && !self.is_closed())
            || matches!(state, HudState::Progress { .. })
        {
            window.request_animation_frame();
        }

        let (title, subtitle, is_progress, fraction, is_error, is_success) = match &state {
            HudState::Progress { label, fraction } => {
                (label.clone(), String::new(), true, *fraction, false, false)
            }
            HudState::Success {
                title, subtitle, ..
            } => (title.clone(), subtitle.clone(), false, 0.0, false, true),
            HudState::Error { title, message } => {
                (title.clone(), message.clone(), false, 0.0, true, false)
            }
        };

        let glyph = canvas(
            move |_bounds, _window, _cx| (),
            move |_bounds, _unit, window, _cx| {
                let cx = 44.0;
                let cy = 32.0;
                if is_progress {
                    if let Some(track) = ring_path(cx, cy, 10.0, 1.0) {
                        window.paint_path(track, color(0xffffff, 0.14));
                    }
                    if let Some(arc) = ring_path(cx, cy, 10.0, fraction.max(0.04)) {
                        window.paint_path(arc, color(theme::ACCENT_CONVERT, 1.0));
                    }
                } else if is_success {
                    if let Some(disc) = ring_path(cx, cy, 11.0, 1.0) {
                        window.paint_path(disc.clone(), color(0x34D399, 1.0));
                    }
                    if let Some(check) = check_path(cx, cy, 14.0) {
                        window.paint_path(check, color(0x0C0C11, 1.0));
                    }
                } else if is_error {
                    if let Some(disc) = ring_path(cx, cy, 11.0, 1.0) {
                        window.paint_path(disc, color(0xF87171, 1.0));
                    }
                    if let Some(cross) = cross_path(cx, cy, 14.0) {
                        window.paint_path(cross, color(0xffffff, 1.0));
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        div()
            .relative()
            .size_full()
            .opacity(opacity)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::on_click))
            .child(
                div()
                    .absolute()
                    .left(px((HUD_WIDTH - PILL_WIDTH) / 2.0))
                    .top(px((HUD_HEIGHT - PILL_HEIGHT) / 2.0 + rise))
                    .w(px(PILL_WIDTH))
                    .h(px(PILL_HEIGHT))
                    .rounded(px(22.0))
                    .border_1()
                    .border_color(color(0xffffff, 0.10))
                    .shadow_lg()
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(color(0x23232B, 0.92), 0.0),
                        linear_color_stop(color(0x15151B, 0.92), 1.0),
                    ))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().w(px(72.0)).h_full().child(glyph))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(color(0xffffff, 0.94))
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .overflow_hidden()
                                    .child(title),
                            )
                            .when(!subtitle.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(color(0xffffff, 0.55))
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .overflow_hidden()
                                        .child(subtitle),
                                )
                            }),
                    ),
            )
    }
}
