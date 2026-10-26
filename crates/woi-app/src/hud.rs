//! HUD pill: progress/success/error feedback, parked like the wheel.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Context, PathBuilder, Render, Window, canvas, div, point, prelude::*, px};

use crate::controller::{Controller, HudState};
use crate::theme::{self, color};
use crate::wheel::{polygon_path, push_arc};

pub const HUD_WIDTH: f32 = 320.0;
pub const HUD_HEIGHT: f32 = 88.0;
const PILL_WIDTH: f32 = 300.0;
const PILL_HEIGHT: f32 = 64.0;
/// Capsule corner radius shared by the glass backdrop and the tinted pill.
pub const GLASS_RADIUS: f32 = PILL_HEIGHT / 2.0;
const ENTRY_MS: f32 = 160.0;
const EXIT_MS: f32 = 120.0;

/// The pill's rect in window-local top-left points (the glass backdrop's frame).
pub fn pill_rect() -> woi_mac::ScreenRect {
    woi_mac::ScreenRect {
        x: ((HUD_WIDTH - PILL_WIDTH) / 2.0) as f64,
        y: ((HUD_HEIGHT - PILL_HEIGHT) / 2.0) as f64,
        width: PILL_WIDTH as f64,
        height: PILL_HEIGHT as f64,
    }
}

pub struct HudView {
    controller: Rc<RefCell<Controller>>,
    opened_at: Instant,
    closing_at: Option<Instant>,
    pub glass: Option<Rc<woi_mac::GlassBackdrop>>,
    glass_fade: bool,
    pub effect_sink: Option<Rc<dyn Fn(Vec<crate::controller::Effect>)>>,
}

impl HudView {
    pub fn new(controller: Rc<RefCell<Controller>>) -> Self {
        HudView {
            controller,
            opened_at: Instant::now(),
            closing_at: None,
            glass: None,
            glass_fade: std::env::var("WOI_GLASS_MODE").as_deref() != Ok("resize"),
            effect_sink: None,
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
        if let Some(sink) = self.effect_sink.clone() {
            let mut notified = false;
            let mut closed = false;
            crate::controller::route_effects(
                effects,
                &mut || notified = true,
                &mut || closed = true,
                sink.as_ref(),
            );
            if notified {
                cx.notify();
            }
            if closed {
                self.begin_close();
            }
        } else {
            for effect in &effects {
                if matches!(effect, crate::controller::Effect::HideHud) {
                    self.begin_close();
                }
            }
            cx.notify();
        }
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

#[derive(Clone, Copy)]
enum Glyph {
    Progress,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Copy)]
enum GlyphDetail {
    Check,
    Bang,
    Cross,
}

fn bang_path(center_x: f32, center_y: f32, size: f32) -> Option<gpui::Path<gpui::Pixels>> {
    let top_y = center_y - size * 0.35;
    let stem_w = size * 0.13;
    let stem_bottom = center_y + size * 0.05;
    let dot_r = size * 0.10;
    let dot_cy = center_y + size * 0.22;
    let mut outline = Vec::new();
    push_arc(
        &mut outline,
        (center_x, dot_cy),
        dot_r,
        0.0,
        std::f32::consts::TAU,
    );
    let mut stem = PathBuilder::fill();
    stem.move_to(point(px(center_x - stem_w / 2.0), px(top_y)));
    stem.line_to(point(px(center_x + stem_w / 2.0), px(top_y)));
    stem.line_to(point(px(center_x + stem_w / 2.0), px(stem_bottom)));
    stem.line_to(point(px(center_x - stem_w / 2.0), px(stem_bottom)));
    stem.close();
    let mut builder = stem;
    for (index, (x, y)) in outline.iter().enumerate() {
        if index == 0 {
            builder.move_to(point(px(*x), px(*y)));
        } else {
            builder.line_to(point(px(*x), px(*y)));
        }
    }
    builder.close();
    builder.build().ok()
}

fn disc_path(center_x: f32, center_y: f32, radius: f32) -> Option<gpui::Path<gpui::Pixels>> {
    let mut outline = Vec::new();
    push_arc(
        &mut outline,
        (center_x, center_y),
        radius,
        0.0,
        std::f32::consts::TAU,
    );
    polygon_path(&outline, None)
}

fn check_path(center_x: f32, center_y: f32, size: f32) -> Option<gpui::Path<gpui::Pixels>> {
    let mut builder = PathBuilder::stroke(px(2.4));
    builder.move_to(point(
        px(center_x - size * 0.30),
        px(center_y + size * 0.02),
    ));
    builder.line_to(point(
        px(center_x - size * 0.07),
        px(center_y + size * 0.26),
    ));
    builder.line_to(point(
        px(center_x + size * 0.32),
        px(center_y - size * 0.24),
    ));
    builder.build().ok()
}

fn cross_path(center_x: f32, center_y: f32, size: f32) -> Option<gpui::Path<gpui::Pixels>> {
    let reach = size * 0.24;
    let mut builder = PathBuilder::stroke(px(2.4));
    builder.move_to(point(px(center_x - reach), px(center_y - reach)));
    builder.line_to(point(px(center_x + reach), px(center_y + reach)));
    builder.move_to(point(px(center_x + reach), px(center_y - reach)));
    builder.line_to(point(px(center_x - reach), px(center_y + reach)));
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
        if let Some(glass) = &self.glass {
            let mut rect = pill_rect();
            if !self.glass_fade {
                rect.y += rise as f64;
            }
            glass.set_frame(rect, GLASS_RADIUS as f64, opacity);
        }

        let ink = theme::ink(matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ));
        let (title, subtitle, is_progress, fraction, glyph_kind) = match &state {
            HudState::Progress { label, fraction } => (
                label.clone(),
                String::new(),
                true,
                *fraction,
                Glyph::Progress,
            ),
            HudState::Success {
                title, subtitle, ..
            } => (title.clone(), subtitle.clone(), false, 0.0, Glyph::Success),
            HudState::Warning {
                title, subtitle, ..
            } => (title.clone(), subtitle.clone(), false, 0.0, Glyph::Warning),
            HudState::Error { title, message } => {
                (title.clone(), message.clone(), false, 0.0, Glyph::Error)
            }
        };

        let glyph = canvas(
            move |_bounds, _window, _cx| (),
            move |bounds, _unit, window, _cx| {
                let cx = bounds.origin.x.as_f32() + 28.0;
                let cy = bounds.origin.y.as_f32() + bounds.size.height.as_f32() / 2.0;
                if is_progress {
                    if let Some(track) = ring_path(cx, cy, 10.0, 1.0) {
                        window.paint_path(track, color(ink, 0.14));
                    }
                    if let Some(arc) = ring_path(cx, cy, 10.0, fraction.max(0.04)) {
                        window.paint_path(arc, color(theme::ACCENT_CONVERT, 1.0));
                    }
                } else {
                    let (disc_color, detail) = match glyph_kind {
                        Glyph::Success => (0x34D399, GlyphDetail::Check),
                        Glyph::Warning => (0xFBBF24, GlyphDetail::Bang),
                        Glyph::Error => (0xF87171, GlyphDetail::Cross),
                        Glyph::Progress => unreachable!(),
                    };
                    if let Some(disc) = disc_path(cx, cy, 11.0) {
                        window.paint_path(disc, color(disc_color, 1.0));
                    }
                    let detail_color = match detail {
                        GlyphDetail::Check | GlyphDetail::Bang => color(0x0C0C11, 1.0),
                        GlyphDetail::Cross => color(ink, 1.0),
                    };
                    let path = match detail {
                        GlyphDetail::Check => check_path(cx, cy, 22.0),
                        GlyphDetail::Bang => bang_path(cx, cy, 22.0),
                        GlyphDetail::Cross => cross_path(cx, cy, 22.0),
                    };
                    if let Some(path) = path {
                        window.paint_path(path, detail_color);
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
                    // same capsule as the glass under it, so the tint covers
                    // the whole pill (no clear-glass rim at the ends)
                    .rounded(px(GLASS_RADIUS))
                    .border_1()
                    .border_color(color(ink, 0.14))
                    .bg(color(ink, 0.10))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(div().relative().w(px(56.0)).h_full().child(glyph))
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
                                    .text_color(color(ink, 0.94))
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .overflow_hidden()
                                    .child(title),
                            )
                            .when(!subtitle.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(color(ink, 0.55))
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
