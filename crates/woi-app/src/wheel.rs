//! Wheel model, slice geometry, and the GPUI view.

use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::rc::Rc;
use std::time::{Duration, Instant};

use std::path::PathBuf;

use gpui::{
    Background, Context, Path, PathBuilder, Pixels, Render, SharedString, Window, canvas, div,
    point, prelude::*, px,
};
use woi_core::{Format, Tool};

use crate::controller::{Controller, WheelKind};
use crate::theme::{self, color};

#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    pub id: SliceId,
    pub label: SharedString,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SliceId {
    Convert(Format),
    Tool(Tool),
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

    /// Longer hub line-1 description for this action.
    pub fn description(self) -> &'static str {
        match self {
            FileAction::CopyPath => "Copy path",
            FileAction::Copy => "Copy to a folder…",
            FileAction::Move => "Move to a folder…",
            FileAction::Terminal => "Open Terminal here",
            FileAction::AirDrop => "AirDrop",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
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

/// Nominal angular bounds of slice `index`: slice 0 is centered at 12 o'clock
/// (0 rad), angles grow clockwise.
pub fn slice_arc(count: usize, index: usize) -> (f32, f32) {
    let per = TAU / count.max(1) as f32;
    ((index as f32 - 0.5) * per, (index as f32 + 0.5) * per)
}

/// `offset` is window-relative in points, wheel center at window center.
/// `+y` is down. Angles measure clockwise from 12 o'clock.
pub fn hit_test(offset: (f32, f32), count: usize) -> Hit {
    let (dx, dy) = offset;
    let radius = dx.hypot(dy);
    if count == 0 || radius < theme::INNER_RADIUS {
        return Hit::Hub;
    }
    let per = TAU / count as f32;
    let angle = (dx.atan2(-dy) + per / 2.0).rem_euclid(TAU);
    Hit::Slice((angle / per) as usize % count)
}

fn kind_title(kind: WheelKind) -> &'static str {
    match kind {
        WheelKind::Convert => "CONVERT",
        WheelKind::Tools => "TOOLS",
        WheelKind::Actions => "ACTIONS",
    }
}

fn is_light(rgb24: u32) -> bool {
    let channel = |shift: u32| ((rgb24 >> shift) & 0xFF) as f32 / 255.0;
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0) > 0.6
}

fn slice_description(wheel: &Wheel, index: Option<usize>) -> String {
    match index.and_then(|i| wheel.slices.get(i)) {
        Some(slice) => match &slice.id {
            SliceId::Convert(format) => format!("Convert to {}", format.label()),
            SliceId::Tool(tool) => tool.description().to_string(),
            SliceId::Action(action) => action.description().to_string(),
        },
        None => kind_title(wheel.kind).to_string(),
    }
}

// ===== open/close =====
//
// Open and close motion runs on Core Animation (`woi_mac::Panel::reveal` /
// `dismiss`): gpui draws the wheel once at full size and the render server
// scales and fades it, glass included, at the display's refresh rate. gpui
// frames only animate hover.

/// Per-open latency stats, logged when the wheel closes.
#[derive(Default)]
struct OpenPerf {
    requested_at: Option<Instant>,
    shown_at: Option<Instant>,
    reveal_ms: Option<u128>,
    /// gpui frames in the first 300 ms after show; the motion itself needs none.
    app_frames: u32,
    hover_at: Option<Instant>,
    hover_n: u32,
    hover_mean_ms: f64,
    hover_max_ms: u128,
}

impl OpenPerf {
    fn frame(&mut self) {
        if self
            .shown_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(300))
        {
            self.app_frames += 1;
        }
        if let Some(hover_at) = self.hover_at.take() {
            let dt = hover_at.elapsed().as_millis();
            self.hover_n += 1;
            self.hover_mean_ms += (dt as f64 - self.hover_mean_ms) / self.hover_n as f64;
            self.hover_max_ms = self.hover_max_ms.max(dt);
        }
    }

    fn revealed(&mut self) {
        self.reveal_ms = self.shown_at.map(|at| at.elapsed().as_millis());
    }

    fn log(&self) {
        let Some(shown_at) = self.shown_at else {
            return;
        };
        let request_ms = self
            .requested_at
            .map_or(0, |at| shown_at.duration_since(at).as_millis());
        log::info!(
            "wheel open perf: detect->show={request_ms}ms show->reveal={}ms app_frames={} hover_mean={:.1}ms hover_max={}ms",
            self.reveal_ms.unwrap_or(0),
            self.app_frames,
            self.hover_mean_ms,
            self.hover_max_ms,
        );
    }
}

pub struct WheelView {
    pub controller: Rc<RefCell<Controller>>,
    /// The native panel whose layer carries the open/close motion.
    pub panel: Option<Rc<woi_mac::Panel>>,
    /// Last drawn content. The controller forgets the wheel the moment it
    /// hides, so this keeps it on screen while the close plays.
    drawn: Option<(Wheel, Option<usize>)>,
    reveal_pending: bool,
    closing: bool,
    hover_grow: f32,
    last_hover: Option<usize>,
    last_frame: Instant,
    pub effect_sink: Option<std::rc::Rc<dyn Fn(Vec<crate::controller::Effect>)>>,
    perf: OpenPerf,
    #[allow(clippy::type_complexity)]
    pub demo_quit: Option<Box<dyn Fn(&mut Context<Self>)>>,
}

impl WheelView {
    pub fn new(controller: Rc<RefCell<Controller>>) -> Self {
        WheelView {
            controller,
            panel: None,
            drawn: None,
            reveal_pending: false,
            closing: false,
            hover_grow: 0.0,
            last_hover: None,
            last_frame: Instant::now(),
            effect_sink: None,
            perf: OpenPerf::default(),
            demo_quit: None,
        }
    }

    /// The panel is already shown (still transparent). Bloom in now if the
    /// last frame already holds this wheel (the Convert wheel is drawn at
    /// drag start), otherwise right after the next frame draws it.
    pub fn reopen(&mut self, requested_at: Option<Instant>) {
        self.closing = false;
        self.perf = OpenPerf {
            requested_at,
            shown_at: Some(Instant::now()),
            ..OpenPerf::default()
        };
        let drawn = {
            let controller = self.controller.borrow();
            controller
                .wheel()
                .is_some_and(|wheel| self.drawn == Some((wheel.clone(), controller.hover())))
        };
        if drawn {
            self.reveal();
        } else {
            self.reveal_pending = true;
        }
    }

    /// Safety net for a frame that never comes: never leave a shown wheel invisible.
    pub fn reveal_if_pending(&mut self) {
        if self.reveal_pending && !self.closing {
            log::warn!("wheel reveal forced (no frame)");
            self.reveal();
        }
    }

    fn reveal(&mut self) {
        self.reveal_pending = false;
        self.perf.revealed();
        if let Some(panel) = &self.panel {
            panel.reveal();
        }
    }

    pub fn begin_close(&mut self) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        self.reveal_pending = false;
        self.perf.log();
        if let Some(panel) = &self.panel {
            panel.dismiss();
        }
    }

    /// Snap hover animation to the end (snapshot rendering).
    #[cfg(feature = "snapshot")]
    pub fn settle(&mut self) {
        self.hover_grow = 1.0;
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
        self.perf.hover_at.get_or_insert_with(Instant::now);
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
        self.drop_at(paths.paths().to_vec(), offset, cx);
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

    /// Same path as `on_drop` — the e2e harness calls this directly.
    pub fn drop_at(&mut self, paths: Vec<PathBuf>, offset: (f32, f32), cx: &mut Context<Self>) {
        let count = self
            .controller
            .borrow()
            .wheel()
            .map(|wheel| wheel.slices.len())
            .unwrap_or(0);
        let target = match hit_test(offset, count) {
            Hit::Slice(index) => format!("slice={index}"),
            Hit::Hub => "hub".to_string(),
        };
        log::info!("drop received: {target}, files={}", paths.len());
        self.dispatch(crate::controller::Input::Dropped { paths, offset }, cx);
    }

    fn dispatch(&mut self, input: crate::controller::Input, cx: &mut Context<Self>) {
        let effects = self.controller.borrow_mut().update(input);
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
            for effect in effects {
                match effect {
                    crate::controller::Effect::UpdateWheel => cx.notify(),
                    crate::controller::Effect::HideWheel { .. } => self.begin_close(),
                    _ => {}
                }
            }
        }
    }
}

/// Adaptive arc tessellation (~1.5 pt chord, min 3 segments).
fn arc_segments(radius: f32, span: f32) -> usize {
    ((radius * span.abs()) / 1.5).ceil().max(3.0) as usize
}

fn polar_xy(center: f32, radius: f32, angle: f32) -> (f32, f32) {
    (center + radius * angle.sin(), center - radius * angle.cos())
}

pub(crate) fn push_arc(
    points: &mut Vec<(f32, f32)>,
    center: (f32, f32),
    radius: f32,
    from: f32,
    to: f32,
) {
    let segments = arc_segments(radius, to - from);
    for step in 0..=segments {
        let angle = from + (to - from) * step as f32 / segments as f32;
        points.push((
            center.0 + radius * angle.sin(),
            center.1 - radius * angle.cos(),
        ));
    }
}

#[derive(Clone, Copy)]
struct SectorShape {
    center: f32,
    inner: f32,
    outer: f32,
    corner: f32,
    half_gap: f32,
}

/// Outline of the annular sector between nominal radial edges `start` and
/// `end` (0 rad = 12 o'clock, clockwise): the inset sector grown by a disk of
/// radius `corner`, so every corner is a true circular fillet and both radial
/// edges sit `half_gap` inside the nominal edge lines.
fn sector_outline(shape: &SectorShape, start: f32, end: f32) -> Vec<(f32, f32)> {
    let SectorShape {
        center,
        inner,
        outer,
        corner,
        half_gap,
    } = *shape;
    let corner = corner.min((outer - inner) / 2.0 - 0.5).max(0.0);
    let offset = corner + half_gap;
    let outer_center_radius = outer - corner;
    let inner_center_radius = inner + corner;
    let outer_alpha = (offset / outer_center_radius).clamp(-1.0, 1.0).asin();
    let inner_alpha = (offset / inner_center_radius).clamp(-1.0, 1.0).asin();
    let origin = (center, center);
    let mut points = Vec::new();
    push_arc(
        &mut points,
        origin,
        outer,
        start + outer_alpha,
        end - outer_alpha,
    );
    let corner_center = polar_xy(center, outer_center_radius, end - outer_alpha);
    push_arc(
        &mut points,
        corner_center,
        corner,
        end - outer_alpha,
        end + FRAC_PI_2,
    );
    let corner_center = polar_xy(center, inner_center_radius, end - inner_alpha);
    push_arc(
        &mut points,
        corner_center,
        corner,
        end + FRAC_PI_2,
        end - inner_alpha + PI,
    );
    push_arc(
        &mut points,
        origin,
        inner,
        end - inner_alpha,
        start + inner_alpha,
    );
    let corner_center = polar_xy(center, inner_center_radius, start + inner_alpha);
    push_arc(
        &mut points,
        corner_center,
        corner,
        start + inner_alpha + PI,
        start + 3.0 * FRAC_PI_2,
    );
    let corner_center = polar_xy(center, outer_center_radius, start + outer_alpha);
    push_arc(
        &mut points,
        corner_center,
        corner,
        start - FRAC_PI_2,
        start + outer_alpha,
    );
    points
}

fn circle_outline(center: f32, radius: f32) -> Vec<(f32, f32)> {
    let mut points = Vec::new();
    push_arc(&mut points, (center, center), radius, 0.0, TAU);
    points
}

/// Two opposite-wound contours so the hole stays empty under any fill rule.
fn ring_outline(center: f32, inner: f32, outer: f32) -> Vec<(f32, f32)> {
    let mut points = Vec::new();
    push_arc(&mut points, (center, center), outer, 0.0, TAU);
    points.push(RING_BREAK);
    push_arc(&mut points, (center, center), inner.max(1.0), TAU, 0.0);
    points
}

const RING_BREAK: (f32, f32) = (f32::NAN, f32::NAN);

pub(crate) fn polygon_path(outline: &[(f32, f32)], stroke: Option<f32>) -> Option<Path<Pixels>> {
    let mut builder = match stroke {
        Some(width) => PathBuilder::stroke(px(width)),
        None => PathBuilder::fill(),
    };
    let mut contour_start = true;
    for &(x, y) in outline {
        if x.is_nan() {
            builder.close();
            contour_start = true;
            continue;
        }
        let vertex = point(px(x), px(y));
        if contour_start {
            builder.move_to(vertex);
            contour_start = false;
        } else {
            builder.line_to(vertex);
        }
    }
    builder.close();
    builder.build().ok()
}

fn kind_glyph(kind: WheelKind) -> &'static str {
    match kind {
        WheelKind::Convert => "⇧",
        WheelKind::Tools => "⌘",
        WheelKind::Actions => "⌃",
    }
}

pub fn mid_angle(count: usize, index: usize) -> f32 {
    index as f32 * TAU / count.max(1) as f32
}

impl Render for WheelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.perf.frame();
        let current = {
            let controller = self.controller.borrow();
            controller
                .wheel()
                .map(|wheel| (wheel.clone(), controller.hover()))
        };
        if current.is_some() {
            self.drawn = current;
        }
        let Some((wheel, hover)) = self.drawn.clone() else {
            return div().size_full();
        };

        // Capped at one frame: after an idle stretch the first hover frame
        // would otherwise jump straight to the end of the grow animation.
        let delta = self.last_frame.elapsed().as_secs_f32().min(1.0 / 60.0);
        self.last_frame = Instant::now();
        if hover != self.last_hover {
            if hover.is_some() {
                self.hover_grow *= 0.4;
            }
            self.last_hover = hover;
        }
        let target: f32 = if hover.is_some() { 1.0 } else { 0.0 };
        self.hover_grow += (target - self.hover_grow) * (delta * 18.0).min(1.0);
        if (self.hover_grow - target).abs() < 0.002 {
            self.hover_grow = target;
        }

        if self.hover_grow != target {
            window.request_animation_frame();
        }
        if self.reveal_pending && !self.closing {
            self.reveal();
        }

        let center = theme::WINDOW_SIZE / 2.0;
        let ink = theme::ink(matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ));
        let count = wheel.slices.len();
        let grow = self.hover_grow;
        let inner_radius = theme::INNER_RADIUS;
        let outer_radius = theme::OUTER_RADIUS;
        let shape = |expand: f32, extra_outer: f32| SectorShape {
            center,
            inner: inner_radius - expand,
            outer: outer_radius + extra_outer + expand,
            corner: theme::SLICE_CORNER_RADIUS + expand,
            half_gap: theme::GAP_PT * 0.5 - expand,
        };

        let mut layers: Vec<(Path<Pixels>, Background)> = Vec::new();
        let mut push = |outline: Vec<(f32, f32)>, stroke: Option<f32>, fill: Background| {
            if let Some(path) = polygon_path(&outline, stroke) {
                layers.push((path, fill));
            }
        };
        let outline_for = |index: usize, expand: f32, extra_outer: f32| {
            let (start, end) = slice_arc(count, index);
            if count == 1 {
                ring_outline(
                    center,
                    inner_radius - expand,
                    outer_radius + extra_outer + expand,
                )
            } else {
                sector_outline(&shape(expand, extra_outer), start, end)
            }
        };

        if count == 0 {
            push(
                ring_outline(center, inner_radius, outer_radius),
                None,
                color(ink, 0.05).into(),
            );
        }
        let hovered_index = hover.filter(|_| self.hover_grow > 0.0 && count > 0);
        if let Some(index) = hovered_index
            && wheel.slices[index].enabled
        {
            for (expand, alpha) in [(7.0, 0.08), (3.0, 0.16)] {
                push(
                    outline_for(index, expand, grow * 8.0),
                    None,
                    color(ink, alpha * grow).into(),
                );
            }
        }
        for index in 0..count {
            let hovered = hovered_index == Some(index);
            let fill: Background = if !wheel.slices[index].enabled {
                color(ink, 0.03).into()
            } else if hovered {
                color(ink, 0.16).into()
            } else {
                color(ink, 0.06).into()
            };
            let extra_outer = if hovered { grow * 8.0 } else { 0.0 };
            push(outline_for(index, 0.0, extra_outer), None, fill);
            if hovered {
                push(
                    outline_for(index, 0.0, extra_outer),
                    Some(1.0),
                    color(ink, 0.34).into(),
                );
            }
        }

        push(
            circle_outline(center, theme::DISC_RADIUS - 0.5),
            Some(1.0),
            color(ink, 0.16).into(),
        );
        let hub_radius = theme::HUB_RADIUS;
        push(
            circle_outline(center, hub_radius),
            None,
            color(ink, 0.06).into(),
        );
        push(
            circle_outline(center, hub_radius + 3.0),
            Some(2.0),
            color(ink, 0.70).into(),
        );

        let disc_size = theme::DISC_RADIUS * 2.0;
        let disc = div()
            .absolute()
            .left(px(center - disc_size / 2.0))
            .top(px(center - disc_size / 2.0))
            .size(px(disc_size))
            .rounded_full()
            .bg(color(ink, 0.10))
            .border_1()
            .border_color(color(ink, 0.14));

        let canvas_el = canvas(
            move |_bounds, _window, _cx| (),
            move |_bounds, _unit, window, _cx| {
                for (path, fill) in &layers {
                    window.paint_path(path.clone(), *fill);
                }
            },
        )
        .absolute()
        .inset_0();

        let label_radius = (theme::INNER_RADIUS + theme::OUTER_RADIUS) / 2.0;
        let mut labels = Vec::new();
        for (index, slice) in wheel.slices.iter().enumerate() {
            let hovered = hovered_index == Some(index);
            let emphasis = if hovered { grow } else { 0.0 };
            let angle = mid_angle(count, index);
            let radius = label_radius + 4.0 * emphasis;
            let (x, y) = (center + radius * angle.sin(), center - radius * angle.cos());
            let base_size = match slice.id {
                SliceId::Convert(_) => 15.0,
                SliceId::Tool(_) | SliceId::Action(_) => 12.5,
            };
            labels.push(
                div()
                    .absolute()
                    .left(px(x - 50.0))
                    .top(px(y - 12.0))
                    .w(px(100.0))
                    .h(px(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(if hovered && is_light(ink) {
                        color(0x1B1403, 0.92)
                    } else {
                        color(0xffffff, 0.78 + 0.22 * emphasis)
                    })
                    .text_size(px(base_size * (1.0 + 0.06 * emphasis)))
                    .font_weight(match slice.id {
                        SliceId::Convert(_) => gpui::FontWeight::BOLD,
                        SliceId::Tool(_) | SliceId::Action(_) => gpui::FontWeight::SEMIBOLD,
                    })
                    .child(slice.label.clone()),
            );
        }

        let hub_width = hub_radius * 2.0 - 16.0;
        let hub_text = div()
            .absolute()
            .left(px(center - hub_radius))
            .top(px(center - hub_radius))
            .size(px(hub_radius * 2.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .overflow_hidden()
            .child(
                div()
                    .w(px(hub_width))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.0))
                    .text_size(px(9.5))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if hover.is_some() {
                        color(ink, 0.88)
                    } else {
                        color(ink, 0.55)
                    })
                    .when(hover.is_none(), |this| {
                        this.child(
                            div()
                                .text_color(color(ink, 1.0))
                                .child(kind_glyph(wheel.kind)),
                        )
                    })
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(slice_description(&wheel, hover)),
                    ),
            )
            .child(
                div()
                    .w(px(hub_width))
                    .text_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(color(ink, 0.92))
                    .child(wheel.subject.clone()),
            );

        let reason = wheel.empty_reason.map(|reason| {
            div()
                .absolute()
                .left(px(center - 105.0))
                .top(px(center + (inner_radius + outer_radius) / 2.0 - 4.0))
                .w(px(210.0))
                .text_center()
                .text_size(px(12.0))
                .text_color(color(ink, 0.70))
                .child(reason)
        });

        div()
            .relative()
            .size_full()
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::on_mouse_down))
            .child(disc)
            .child(canvas_el)
            .children(labels)
            .child(hub_text)
            .children(reason)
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
            for index in 0..count {
                let angle = mid_angle(count, index);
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
        assert_eq!(hit_test((-1.0, -100.0), 6), Hit::Slice(0));
        assert_eq!(hit_test((1.0, -100.0), 6), Hit::Slice(0));
        let just_before = TAU / 12.0 - 0.001;
        assert_eq!(
            hit_test((100.0 * just_before.sin(), -100.0 * just_before.cos()), 6),
            Hit::Slice(0)
        );
        let just_after = TAU / 12.0 + 0.001;
        assert_eq!(
            hit_test((100.0 * just_after.sin(), -100.0 * just_after.cos()), 6),
            Hit::Slice(1)
        );
        assert_eq!(
            hit_test((0.0, -crate::theme::INNER_RADIUS + 0.5), 6),
            Hit::Hub
        );
        assert_eq!(hit_test((0.0, -500.0), 6), Hit::Slice(0));
        assert_eq!(hit_test((-100.0, 0.0), 4), Hit::Slice(3));
        assert_eq!(hit_test((0.0, 100.0), 2), Hit::Slice(1));
        assert_eq!(hit_test((0.0, -300.0), 0), Hit::Hub);
    }

    #[test]
    fn slice_arc_spans_one_share() {
        for count in 1..=8 {
            for index in 0..count {
                let (start, end) = slice_arc(count, index);
                assert!((end - start - TAU / count as f32).abs() < 1e-5);
                assert!(((start + end) / 2.0 - mid_angle(count, index)).abs() < 1e-5);
            }
        }
    }

    fn polygon_area(points: &[(f32, f32)]) -> f32 {
        let mut twice = 0.0;
        for index in 0..points.len() {
            let (x0, y0) = points[index];
            let (x1, y1) = points[(index + 1) % points.len()];
            twice += x0 * y1 - x1 * y0;
        }
        twice.abs() / 2.0
    }

    #[test]
    fn sector_outline_stays_inside_nominal_sector_with_expected_area() {
        let shape = SectorShape {
            center: 220.0,
            inner: theme::INNER_RADIUS,
            outer: theme::OUTER_RADIUS,
            corner: theme::SLICE_CORNER_RADIUS,
            half_gap: theme::GAP_PT / 2.0,
        };
        for count in 2..=8usize {
            for index in 0..count {
                let (start, end) = slice_arc(count, index);
                let outline = sector_outline(&shape, start, end);
                for &(x, y) in &outline {
                    let (dx, dy) = (x - 220.0, y - 220.0);
                    let radius = dx.hypot(dy);
                    assert!(radius >= shape.inner - 0.05 && radius <= shape.outer + 0.05);
                    let angle = (dx.atan2(-dy) - start).rem_euclid(TAU);
                    assert!(angle <= end - start + 1e-3, "c{count} i{index} angle");
                }
                let nominal = (end - start) / 2.0 * (shape.outer.powi(2) - shape.inner.powi(2));
                let area = polygon_area(&outline);
                assert!(area < nominal && area > nominal * 0.80, "c{count} area");
            }
        }
    }
}
