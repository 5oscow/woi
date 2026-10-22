//! Wheel model, slice geometry, and the GPUI view.

use std::cell::RefCell;
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Background, Context, Path, PathBuilder, Pixels, Point, Render, Rgba, SharedString, Window,
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px,
};
use woi_core::Format;

use crate::controller::{Controller, WheelKind};
use crate::theme::{self, color, hsla, shift_light};

#[derive(Clone, Debug)]
pub struct Slice {
    pub id: SliceId,
    pub label: SharedString,
    pub enabled: bool,
}

#[derive(Clone, Debug)]
pub enum SliceId {
    Convert(Format),
    Action(FileAction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    CopyPath,
    Copy,
    Move,
    Terminal,
    AirDrop,
}

impl FileAction {
    pub const ALL: [FileAction; 5] = [
        FileAction::CopyPath,
        FileAction::Copy,
        FileAction::Move,
        FileAction::Terminal,
        FileAction::AirDrop,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FileAction::CopyPath => "Copy Path",
            FileAction::Copy => "Copy",
            FileAction::Move => "Move",
            FileAction::Terminal => "Terminal",
            FileAction::AirDrop => "AirDrop",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Wheel {
    pub kind: WheelKind,
    pub slices: Vec<Slice>,
    pub empty_reason: Option<&'static str>,
    pub subject: SharedString,
}

// ===== geometry =====

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Hub,
    Slice(usize),
}

/// Angular bounds of slice `index`: 0 rad at 12 o'clock, clockwise.
/// Each end is inset by half the gap so the visual gap is `GAP_PT` wide.
pub fn slice_arc(count: usize, index: usize) -> (f32, f32) {
    let per = TAU / count.max(1) as f32;
    let gap_half = (theme::GAP_PT * 0.5) / theme::OUTER_RADIUS;
    (
        index as f32 * per + gap_half,
        (index + 1) as f32 * per - gap_half,
    )
}

/// `offset` is window-relative in points, wheel center at window center.
/// `+y` is down. Angles measure clockwise from 12 o'clock.
pub fn hit_test(offset: (f32, f32), count: usize) -> Hit {
    let (dx, dy) = offset;
    let radius = dx.hypot(dy);
    if count == 0 || radius < theme::INNER_RADIUS {
        return Hit::Hub;
    }
    let angle = dx.atan2(-dy).rem_euclid(TAU);
    let per = TAU / count as f32;
    Hit::Slice((angle / per) as usize % count)
}

pub fn accent(kind: WheelKind) -> u32 {
    match kind {
        WheelKind::Convert => theme::ACCENT_CONVERT,
        WheelKind::Tools => theme::ACCENT_TOOLS,
        WheelKind::Actions => theme::ACCENT_ACTIONS,
    }
}

fn kind_title(kind: WheelKind) -> &'static str {
    match kind {
        WheelKind::Convert => "⇧ Convert",
        WheelKind::Tools => "⌘ Tools",
        WheelKind::Actions => "⌃ Actions",
    }
}

fn slice_description(wheel: &Wheel, index: Option<usize>) -> String {
    match index.and_then(|i| wheel.slices.get(i)) {
        Some(slice) => match &slice.id {
            SliceId::Convert(format) => format!("Convert to {}", format.label()),
            SliceId::Action(action) => action.label().to_string(),
        },
        None => kind_title(wheel.kind).to_string(),
    }
}

// ===== animation =====

const OPEN_MS: f32 = 140.0;
const CLOSE_MS: f32 = 100.0;

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

pub struct WheelView {
    controller: Rc<RefCell<Controller>>,
    opened_at: Instant,
    closing_at: Option<Instant>,
    hover_grow: f32,
    last_frame: Instant,
    #[allow(clippy::type_complexity)]
    pub demo_quit: Option<Box<dyn Fn(&mut Context<Self>)>>,
    pub demo_mode: bool,
}

impl WheelView {
    pub fn new(controller: Rc<RefCell<Controller>>) -> Self {
        WheelView {
            controller,
            opened_at: Instant::now(),
            closing_at: None,
            hover_grow: 0.0,
            last_frame: Instant::now(),
            demo_quit: None,
            demo_mode: false,
        }
    }

    pub fn dispatch_input(
        &mut self,
        input: crate::controller::Input,
        _cx: &mut Context<Self>,
    ) -> Vec<crate::controller::Effect> {
        self.controller.borrow_mut().update(input)
    }

    pub fn reopen(&mut self) {
        self.opened_at = Instant::now();
        self.closing_at = None;
    }

    pub fn begin_close(&mut self) {
        self.closing_at = Some(Instant::now());
    }

    pub fn is_closed(&self) -> bool {
        self.closing_at
            .is_some_and(|instant| instant.elapsed() >= Duration::from_millis(CLOSE_MS as u64))
    }

    /// Snap all animation state to the end (snapshot rendering).
    #[cfg(feature = "snapshot")]
    pub fn settle(&mut self) {
        self.opened_at = Instant::now() - Duration::from_secs(1);
        self.closing_at = None;
        self.hover_grow = 1.0;
    }

    fn ease(&self) -> (f32, f32) {
        let open_t =
            ease_out_cubic((self.opened_at.elapsed().as_secs_f32() * 1000.0 / OPEN_MS).min(1.0));
        let mut scale = 0.90 + 0.10 * open_t;
        let mut opacity = open_t;
        if let Some(closing) = self.closing_at {
            let close_t = (closing.elapsed().as_secs_f32() * 1000.0 / CLOSE_MS).min(1.0);
            scale *= 1.0 - 0.04 * close_t;
            opacity *= 1.0 - close_t;
        }
        (scale, opacity)
    }

    fn on_mouse_move(
        &mut self,
        event: &gpui::MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = (
            event.position.x.as_f32() - theme::WINDOW_SIZE / 2.0,
            event.position.y.as_f32() - theme::WINDOW_SIZE / 2.0,
        );
        self.dispatch(crate::controller::Input::PointerMoved { offset }, cx);
    }

    fn on_drag_move(
        &mut self,
        event: &gpui::DragMoveEvent<gpui::ExternalPaths>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let offset = (
            event.event.position.x.as_f32() - theme::WINDOW_SIZE / 2.0,
            event.event.position.y.as_f32() - theme::WINDOW_SIZE / 2.0,
        );
        self.dispatch(crate::controller::Input::PointerMoved { offset }, cx);
    }

    fn on_drop(
        &mut self,
        paths: &gpui::ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = window.mouse_position();
        let offset = (
            position.x.as_f32() - theme::WINDOW_SIZE / 2.0,
            position.y.as_f32() - theme::WINDOW_SIZE / 2.0,
        );
        self.dispatch(
            crate::controller::Input::Dropped {
                paths: paths.paths().to_vec(),
                offset,
            },
            cx,
        );
    }

    fn on_mouse_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.demo_quit.is_none() {
            return;
        }
        let offset = (
            event.position.x.as_f32() - theme::WINDOW_SIZE / 2.0,
            event.position.y.as_f32() - theme::WINDOW_SIZE / 2.0,
        );
        if hit_test(offset, 1) == Hit::Hub {
            let quit = self.demo_quit.take();
            if let Some(quit) = quit {
                quit(cx);
            }
        }
    }

    fn dispatch(&mut self, input: crate::controller::Input, cx: &mut Context<Self>) {
        let effects = self.controller.borrow_mut().update(input);
        for effect in effects {
            match effect {
                crate::controller::Effect::UpdateWheel => cx.notify(),
                crate::controller::Effect::HideWheel => self.begin_close(),
                crate::controller::Effect::RunConvert { .. }
                | crate::controller::Effect::RunAction { .. }
                | crate::controller::Effect::ShowWheel { .. }
                | crate::controller::Effect::StartGraceTimer(_) => {}
            }
        }
    }
}

/// Adaptive arc tessellation (~1.5 pt chord, min 3 segments).
fn arc_segments(radius: f32, span: f32) -> usize {
    ((radius * span.abs()) / 1.5).ceil().max(3.0) as usize
}

fn polar(center: f32, radius: f32, angle: f32) -> Point<Pixels> {
    point(
        px(center + radius * angle.sin()),
        px(center - radius * angle.cos()),
    )
}

fn push_arc(builder: &mut PathBuilder, center: f32, radius: f32, a0: f32, a1: f32, first: bool) {
    let segs = arc_segments(radius, a1 - a0);
    for i in 0..=segs {
        let angle = a0 + (a1 - a0) * i as f32 / segs as f32;
        let p = polar(center, radius, angle);
        if first && i == 0 {
            builder.move_to(p);
        } else {
            builder.line_to(p);
        }
    }
}

/// Fillet arc of radius `rc` between direction d0->d1 turning at `corner`,
/// in the local 90° tangent frame at an annular-sector corner.
/// `rad_out` is the outward radial unit dir at the corner angle,
/// `tan_cw` the clockwise tangential unit dir.
fn fillet(
    builder: &mut PathBuilder,
    center: f32,
    corner: (f32, f32),
    from: (f32, f32),
    to: (f32, f32),
    rc: f32,
) {
    // tangent points: `rc` back along `from`, `rc` forward along `to`
    let t1 = (corner.0 - from.0 * rc, corner.1 - from.1 * rc);
    let t2 = (corner.0 + to.0 * rc, corner.1 + to.1 * rc);
    builder.line_to(point(px(t1.0), px(t1.1)));
    // quadratic-ish arc via few line segments around center = corner - from*rc + to*rc
    let c = (
        corner.0 - from.0 * rc + to.0 * rc,
        corner.1 - from.1 * rc + to.1 * rc,
    );
    let segs = 4;
    let a0 = (t1.0 - c.0).atan2(-(t1.1 - c.1));
    let mut a1 = (t2.0 - c.0).atan2(-(t2.1 - c.1));
    while a1 <= a0 {
        a1 += TAU;
    }
    if a1 - a0 > TAU * 0.75 {
        a1 = a0 + (a1 - a0 - TAU);
    }
    for i in 1..=segs {
        let a = a0 + (a1 - a0) * i as f32 / segs as f32;
        builder.line_to(point(px(c.0 + rc * a.sin()), px(c.1 - rc * a.cos())));
    }
}

/// Rounded annular sector: `rc` fillets at all 4 corners (count>1) or a plain
/// ring (count==1). `radial_outset` widens the shape by `expand` pt outward.
fn rounded_sector_path(
    start: f32,
    end: f32,
    inner: f32,
    outer: f32,
    center: f32,
    rc: f32,
    expand: f32,
    full_ring: bool,
) -> PathBuilder {
    let inner = (inner - expand).max(4.0);
    let outer = outer + expand;
    let mut builder = PathBuilder::fill();
    if full_ring {
        builder.move_to(polar(center, outer, 0.0));
        push_arc(&mut builder, center, outer, 0.0, TAU, false);
        builder.close();
        builder.move_to(polar(center, inner, 0.0));
        push_arc(&mut builder, center, inner, 0.0, TAU, false);
        builder.close();
        return builder;
    }
    let rc = rc
        .min((outer - inner) / 2.5)
        .min((end - start) * inner / 3.0);
    // corner points
    let dir = |a: f32| (a.sin(), -a.cos()); // radial outward unit
    let tan = |a: f32| (a.cos(), a.sin()); // clockwise tangent unit
    let pt = |r: f32, a: f32| (center + r * a.sin(), center - r * a.cos());
    let mut builder2 = PathBuilder::fill();
    // start slightly after first fillet's tangent point on outer arc
    let (os, oe, is_, ie) = (
        pt(outer, start),
        pt(outer, end),
        pt(inner, start),
        pt(inner, end),
    );
    // move to outer@start fillet end (along arc)
    let t_start = (os.0 + tan(start).0 * rc, os.1 + tan(start).1 * rc);
    builder2.move_to(point(px(t_start.0), px(t_start.1)));
    // outer arc start->end inset by angular fillet
    let inset = (rc / outer).min((end - start) / 3.0);
    push_arc(
        &mut builder2,
        center,
        outer,
        start + inset,
        end - inset,
        false,
    );
    // fillet at outer@end
    fillet(&mut builder2, center, oe, tan(end), dir(end), rc);
    // radial edge down to inner@end fillet
    let _ = is_;
    fillet(
        &mut builder2,
        center,
        ie,
        (dir(end).0 * -1.0, dir(end).1 * -1.0),
        (tan(end).0 * -1.0, tan(end).1 * -1.0),
        rc,
    );
    // inner arc end->start (reversed)
    let inner_inset = (rc / inner).min((end - start) / 3.0);
    push_arc(
        &mut builder2,
        center,
        inner,
        end - inner_inset,
        start + inner_inset,
        false,
    );
    // fillet at inner@start
    fillet(
        &mut builder2,
        center,
        is_,
        (tan(start).0 * -1.0, tan(start).1 * -1.0),
        dir(start),
        rc,
    );
    builder2.close();
    let _ = builder;
    builder2
}

impl Render for WheelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (wheel, hover) = {
            let controller = self.controller.borrow();
            match controller.wheel() {
                Some(wheel) => (wheel.clone(), controller.hover()),
                None => return div().size_full(),
            }
        };

        // advance hover spring
        let dt = self.last_frame.elapsed().as_secs_f32();
        self.last_frame = Instant::now();
        let target: f32 = if hover.is_some() { 1.0 } else { 0.0 };
        self.hover_grow += (target - self.hover_grow) * (dt * 18.0).min(1.0);
        if (self.hover_grow - target).abs() < 0.002 {
            self.hover_grow = target;
        }

        let (scale, opacity) = self.ease();
        let animating = self.opened_at.elapsed().as_secs_f32() * 1000.0 < OPEN_MS
            || (self.closing_at.is_some() && !self.is_closed())
            || self.hover_grow != target;
        if animating {
            window.request_animation_frame();
        }

        let center = theme::WINDOW_SIZE / 2.0;
        let accent = accent(wheel.kind);
        let count = wheel.slices.len();

        // --- slice paths ---
        let grow = self.hover_grow * 8.0;
        let paths: Vec<(gpui::Path<Pixels>, Background)> = (0..count)
            .map(|index| {
                let (mut start, mut end) = slice_arc(count, index);
                let inner = theme::INNER_RADIUS * scale;
                let mut outer = theme::OUTER_RADIUS * scale;
                let hovered = Some(index) == hover && self.hover_grow > 0.0;
                if hovered {
                    outer += grow;
                }
                let fill: Background = if !wheel.slices[index].enabled {
                    color(0xffffff, 0.03).into()
                } else if hovered {
                    linear_gradient(
                        180.0,
                        linear_color_stop(hsla(shift_light(accent, 0.12), 0.96), 0.0),
                        linear_color_stop(hsla(accent, 0.88), 1.0),
                    )
                } else {
                    linear_gradient(
                        180.0,
                        linear_color_stop(hsla(0xffffff, 0.10), 0.0),
                        linear_color_stop(hsla(0xffffff, 0.04), 1.0),
                    )
                };
                // hover edge highlight: stroke-ish handled by fill accent
                let _ = (&mut start, &mut end);
                (
                    rounded_sector_path(
                        start,
                        end,
                        inner,
                        outer,
                        center,
                        theme::SLICE_CORNER_RADIUS,
                        0.0,
                        count == 1,
                    )
                    .build(),
                    fill,
                )
            })
            .filter_map(|(path, fill)| path.ok().map(|path| (path, fill)))
            .collect();

        // --- disc ---
        let disc_size = theme::DISC_RADIUS * 2.0 * scale;
        let disc = div()
            .absolute()
            .left(px(center - disc_size / 2.0))
            .top(px(center - disc_size / 2.0))
            .size(px(disc_size))
            .rounded_full()
            .bg(color(0x101016, 0.82))
            .border_1()
            .border_color(color(0xffffff, 0.10))
            .shadow_lg();

        // --- slices canvas ---
        let canvas_el = canvas(
            move |_bounds, _window, _cx| (),
            move |_bounds, _unit, window, _cx| {
                for (path, fill) in &paths {
                    window.paint_path(path.clone(), *fill);
                }
            },
        )
        .absolute()
        .inset_0();

        // --- labels ---
        let label_radius = (theme::INNER_RADIUS + theme::OUTER_RADIUS) / 2.0 * scale;
        let mut labels = Vec::new();
        for index in 0..count {
            let mid = (index as f32 + 0.5) * TAU / count as f32;
            let x = center + label_radius * mid.sin();
            let y = center - label_radius * mid.cos();
            let hovered = Some(index) == hover;
            let label_rgba = if hovered {
                color(0xffffff, 1.0)
            } else {
                color(0xffffff, 0.78)
            };
            let font_px = match wheel.slices[index].id {
                SliceId::Convert(_) => 15.0,
                SliceId::Action(_) => 12.5,
            };
            labels.push(
                div()
                    .absolute()
                    .left(px(x - 40.0))
                    .top(px(y - font_px))
                    .w(px(80.0))
                    .text_center()
                    .text_color(label_rgba)
                    .text_size(px(font_px * scale))
                    .font_weight(
                        if hovered || matches!(wheel.slices[index].id, SliceId::Convert(_)) {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::MEDIUM
                        },
                    )
                    .child(wheel.slices[index].label.clone()),
            );
        }

        // --- hub ---
        let hub_size = (theme::INNER_RADIUS - 4.0) * 2.0 * scale;
        let description = slice_description(&wheel, hover);
        let hub = div()
            .absolute()
            .left(px(center - hub_size / 2.0))
            .top(px(center - hub_size / 2.0))
            .size(px(hub_size))
            .rounded_full()
            .bg(color(0x000000, 0.35))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .child(
                div()
                    .w(px(hub_size - 16.0))
                    .text_center()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(px(10.0 * scale))
                    .text_color(color(0xffffff, 0.55))
                    .child(description),
            )
            .child(
                div()
                    .w(px(hub_size - 16.0))
                    .text_center()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(px(12.0 * scale))
                    .text_color(color(0xffffff, 0.92))
                    .child(wheel.subject.clone()),
            )
            .when_some(wheel.empty_reason, |this, reason| {
                this.child(
                    div()
                        .w(px(hub_size - 16.0))
                        .text_center()
                        .text_ellipsis()
                        .text_size(px(9.0 * scale))
                        .text_color(color(0xffffff, 0.50))
                        .child(reason),
                )
            });

        div()
            .relative()
            .size_full()
            .opacity(opacity)
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::on_mouse_down))
            .child(disc)
            .child(canvas_el)
            .children(labels)
            .child(hub)
            .on_drag_move(cx.listener(Self::on_drag_move))
            .on_drop(cx.listener(Self::on_drop))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_test_counts() {
        for count in 1..=8 {
            // each slice's mid-angle hits that slice
            for index in 0..count {
                let angle = (index as f32 + 0.5) * std::f32::consts::TAU / count as f32;
                let offset = (100.0 * angle.sin(), -100.0 * angle.cos());
                assert_eq!(
                    hit_test(offset, count),
                    Hit::Slice(index),
                    "c{count} i{index}"
                );
            }
        }
    }

    #[test]
    fn hit_test_wrap_and_boundaries() {
        // just left of 12 o'clock is the LAST slice of 6
        let left = hit_test((-1.0, -100.0), 6);
        assert_eq!(left, Hit::Slice(5));
        // just right of 12 is slice 0
        assert_eq!(hit_test((1.0, -100.0), 6), Hit::Slice(0));
        // exact hub boundary
        assert_eq!(
            hit_test((0.0, -crate::theme::INNER_RADIUS + 0.5), 6),
            Hit::Hub
        );
        // gap region between slices still resolves to a slice (half-open ranges)
        let gap_angle = std::f32::consts::TAU / 6.0
            - (crate::theme::GAP_PT * 0.5) / crate::theme::OUTER_RADIUS
            - 0.0001;
        assert_eq!(
            hit_test((100.0 * gap_angle.sin(), -100.0 * gap_angle.cos()), 6),
            Hit::Slice(0)
        );
        // overshoot (flick) still selects
        assert_eq!(hit_test((0.0, -500.0), 6), Hit::Slice(0));
        // negatives
        assert_eq!(hit_test((-100.0, 0.0), 4), Hit::Slice(3));
        // count 0 always hub
        assert_eq!(hit_test((0.0, -300.0), 0), Hit::Hub);
    }

    #[test]
    fn slice_arc_monotonic() {
        for count in 1..=8 {
            let (start0, end0) = slice_arc(count, 0);
            assert!(start0 > 0.0 && end0 > start0);
            let (_s, end_last) = slice_arc(count, count - 1);
            assert!(end_last < std::f32::consts::TAU);
            for i in 0..count {
                let (s, e) = slice_arc(count, i);
                assert!(e > s);
            }
        }
    }
}
