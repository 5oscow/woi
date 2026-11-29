//! The woi wordmark ("woi", the o drawn as the six-slice wheel), painted with
//! gpui paths. Geometry matches `scripts/make-icon.py`, in its 1024-canvas
//! units, cropped to the letters.

use gpui::{PathBuilder, Rgba, Window, point, px};

use crate::wheel::{polygon_path, push_arc};

const STROKE: f32 = 46.0;
const W: [(f32, f32); 5] = [
    (0.0, 446.0),
    (55.0, 604.0),
    (103.0, 486.0),
    (151.0, 604.0),
    (206.0, 446.0),
];
const O_CENTER: (f32, f32) = (365.0, 525.0);
const O_OUTER: f32 = 102.0;
const O_INNER: f32 = 52.0;
const O_GAP: f32 = 13.0;
const I_X: f32 = 524.0;
const I_TOP: f32 = 482.0;
const I_BOTTOM: f32 = 604.0;
const DOT_Y: f32 = 376.0;
const DOT_R: f32 = 28.5;
/// Bounding box of the letters in source units.
const LEFT: f32 = -STROKE / 2.0;
const TOP: f32 = DOT_Y - DOT_R;
const WIDTH: f32 = I_X + STROKE / 2.0 - LEFT;
const HEIGHT: f32 = I_BOTTOM + STROKE / 2.0 - TOP;

/// Width of the wordmark when drawn `height` points tall.
pub fn wordmark_width(height: f32) -> f32 {
    height * WIDTH / HEIGHT
}

fn disc(points: &mut Vec<(f32, f32)>, center: (f32, f32), radius: f32) {
    push_arc(points, center, radius, 0.0, std::f32::consts::TAU);
    points.push((f32::NAN, f32::NAN));
}

/// Paint the wordmark with its top-left corner at `origin`.
pub fn paint_wordmark(
    window: &mut Window,
    origin: (f32, f32),
    height: f32,
    ink: Rgba,
    slice: Rgba,
    accent: Rgba,
) {
    let scale = height / HEIGHT;
    let map = |(x, y): (f32, f32)| (origin.0 + (x - LEFT) * scale, origin.1 + (y - TOP) * scale);
    let stroke = STROKE * scale;

    // w and the i's stem: separate straight strokes, with discs for round
    // caps and joins (lyon's miter joins would spike at the w's sharp turns)
    let mut lines = PathBuilder::stroke(px(stroke));
    for pair in W.windows(2) {
        let (a, b) = (map(pair[0]), map(pair[1]));
        lines.move_to(point(px(a.0), px(a.1)));
        lines.line_to(point(px(b.0), px(b.1)));
    }
    let (stem_top, stem_bottom) = (map((I_X, I_TOP)), map((I_X, I_BOTTOM)));
    lines.move_to(point(px(stem_top.0), px(stem_top.1)));
    lines.line_to(point(px(stem_bottom.0), px(stem_bottom.1)));
    if let Ok(path) = lines.build() {
        window.paint_path(path, ink);
    }
    let mut round = Vec::new();
    for vertex in W {
        disc(&mut round, map(vertex), stroke / 2.0);
    }
    disc(&mut round, stem_top, stroke / 2.0);
    disc(&mut round, stem_bottom, stroke / 2.0);
    disc(&mut round, map((I_X, DOT_Y)), DOT_R * scale);
    if let Some(path) = polygon_path(&round, None) {
        window.paint_path(path, ink);
    }

    // the o: six slices, the top one in the accent colour
    let center = map(O_CENTER);
    let (outer, inner, gap) = (O_OUTER * scale, O_INNER * scale, O_GAP * scale);
    let span = std::f32::consts::TAU / 6.0;
    for index in 0..6 {
        let a0 = index as f32 * span - span / 2.0;
        let a1 = a0 + span;
        let (go, gi) = (gap / 2.0 / outer, gap / 2.0 / inner);
        let mut outline = Vec::new();
        push_arc(&mut outline, center, outer, a0 + go, a1 - go);
        push_arc(&mut outline, center, inner, a1 - gi, a0 + gi);
        if let Some(path) = polygon_path(&outline, None) {
            window.paint_path(path, if index == 0 { accent } else { slice });
        }
    }
}
