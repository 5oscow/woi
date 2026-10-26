//! Panel open/close motion on Core Animation. The window's content layer
//! (glass backdrop + gpui's Metal layer) is scaled about its center and faded
//! by the render server at the display's refresh rate, so the animation never
//! waits on an app frame and glass and content move as one piece.
//!
//! Only layer animations are touched (never the model values AppKit owns),
//! so these calls are safe inside a gpui update: nothing calls back into gpui.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSNumber, NSString, NSValue};
use objc2_quartz_core::{
    CABasicAnimation, CALayer, CAMediaTiming, CAMediaTimingFunction, CATransform3D,
    NSValueCATransform3DAdditions, kCAFillModeForwards,
};

use crate::Panel;

/// Scale at the hidden end of the motion.
const HIDDEN_SCALE: f64 = 0.9;
/// Full open (and full close) duration.
const MOTION_SECS: f64 = 0.24;
/// Close duration; the app parks the window after this.
pub const DISMISS_MS: u64 = 240;

const OPACITY_KEY: &str = "woi.opacity";
const TRANSFORM_KEY: &str = "woi.transform";

// One motion, two directions: progress 0 (hidden: 0.9 scale, transparent) to
// 1 (shown). Scale and opacity are both linear in progress and share one
// curve, so they stay locked together. Open eases out (cubic); close is the
// exact time-reverse (cubic ease-in) over the same duration, and either one
// starts from wherever the other left off.

impl Panel {
    /// Bloom in from the current on-screen state, interrupting a close.
    pub fn reveal(&self) {
        self.travel(1.0, (0.33, 1.0, 0.68, 1.0));
    }

    /// Exact reverse of `reveal`; stays hidden until the next `reveal`.
    pub fn dismiss(&self) {
        self.travel(0.0, (0.32, 0.0, 0.67, 0.0));
    }

    fn travel(&self, to: f64, curve: (f32, f32, f32, f32)) {
        let Some(layer) = self.content_layer() else {
            return;
        };
        let from = f64::from(presented(&layer).0).clamp(0.0, 1.0);
        let seconds = MOTION_SECS * (to - from).abs();
        let timing =
            CAMediaTimingFunction::functionWithControlPoints(curve.0, curve.1, curve.2, curve.3);
        let hidden_scale = if reduce_motion() { 1.0 } else { HIDDEN_SCALE };
        let scale_at = |progress: f64| hidden_scale + (1.0 - hidden_scale) * progress;
        let fade = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("opacity")));
        set_values(&fade, &NSNumber::new_f64(from), &NSNumber::new_f64(to));
        let zoom = CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("transform")));
        set_values(
            &zoom,
            &transform_value(scaled(&layer, scale_at(from))),
            &transform_value(scaled(&layer, scale_at(to))),
        );
        // Closing holds the hidden end; opening ends on the model values
        // (identity, opaque), so its animations can simply be removed.
        let hold = to == 0.0;
        for (animation, key) in [(&fade, OPACITY_KEY), (&zoom, TRANSFORM_KEY)] {
            animation.setDuration(seconds.max(1.0 / 120.0));
            animation.setTimingFunction(Some(&timing));
            replace(&layer, animation, key, hold);
        }
    }

    /// Hide instantly (no animation) until the next `reveal`.
    pub fn conceal(&self) {
        if let Some(layer) = self.content_layer() {
            let hidden =
                CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("opacity")));
            set_values(&hidden, &NSNumber::new_f64(0.0), &NSNumber::new_f64(0.0));
            replace(&layer, &hidden, OPACITY_KEY, true);
        }
    }

    /// (opacity, scale) currently on screen, mid-animation included.
    pub fn presented(&self) -> (f32, f64) {
        self.content_layer()
            .map_or((0.0, 1.0), |layer| presented(&layer))
    }

    /// Debug: window state plus every layer under the content view (class,
    /// opacity, running animations, filters), one line per layer.
    pub fn layer_dump(&self) -> String {
        let window = &self.window;
        let mut out = format!(
            "window alpha={:.2} key={} occlusion={:?}\n",
            window.alphaValue(),
            window.isKeyWindow(),
            window.occlusionState()
        );
        if let Some(content) = window.contentView() {
            for view in content.subviews().iter() {
                let selector = objc2::sel!(_adaptationDebugDescription);
                let responds: bool =
                    unsafe { objc2::msg_send![&*view, respondsToSelector: selector] };
                if responds {
                    let description: Option<Retained<NSString>> =
                        unsafe { objc2::msg_send![&*view, _adaptationDebugDescription] };
                    out.push_str(&format!(
                        "glass adaptation: {}\n",
                        description
                            .map(|d| d.to_string())
                            .unwrap_or_default()
                            .replace('\n', " | ")
                    ));
                }
            }
        }
        if let Some(layer) = self.content_layer() {
            dump(&layer, 0, &mut out);
        }
        out
    }

    fn content_layer(&self) -> Option<Retained<CALayer>> {
        let view = self.window.contentView()?;
        view.setWantsLayer(true);
        view.layer()
    }
}

fn reduce_motion() -> bool {
    NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

/// (opacity, scale) as currently on screen, including running animations.
fn presented(layer: &CALayer) -> (f32, f64) {
    let shown = unsafe { layer.presentationLayer() };
    let shown = shown.as_deref().unwrap_or(layer);
    (shown.opacity(), shown.transform().m11)
}

/// Scale about the layer's center. AppKit pins layer-backed views' anchor to
/// a corner, so the pivot is shifted to the middle by hand. Every component
/// is linear in `scale`, so interpolating two of these stays a pure scale.
fn scaled(layer: &CALayer, scale: f64) -> CATransform3D {
    let bounds = layer.bounds();
    let anchor = layer.anchorPoint();
    let mut transform = CATransform3D::new_scale(scale, scale, 1.0);
    transform.m41 = (1.0 - scale) * (0.5 - anchor.x) * bounds.size.width;
    transform.m42 = (1.0 - scale) * (0.5 - anchor.y) * bounds.size.height;
    transform
}

fn transform_value(transform: CATransform3D) -> Retained<NSValue> {
    unsafe { NSValue::valueWithCATransform3D(transform) }
}

fn set_values(animation: &CABasicAnimation, from: &AnyObject, to: &AnyObject) {
    unsafe {
        animation.setFromValue(Some(from));
        animation.setToValue(Some(to));
    }
}

/// Add under `key`, replacing whatever animation held that property.
/// `hold` keeps the end value on screen after the animation finishes.
fn replace(layer: &CALayer, animation: &CABasicAnimation, key: &str, hold: bool) {
    if hold {
        animation.setFillMode(unsafe { kCAFillModeForwards });
        animation.setRemovedOnCompletion(false);
    }
    layer.addAnimation_forKey(animation, Some(&NSString::from_str(key)));
}

fn dump(layer: &CALayer, depth: usize, out: &mut String) {
    let shown = unsafe { layer.presentationLayer() };
    let shown = shown.as_deref().unwrap_or(layer);
    let keys = layer
        .animationKeys()
        .map(|keys| {
            keys.iter()
                .map(|k| k.to_string())
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default();
    let filters = layer
        .filters()
        .map(|filters| format!("{:?}", filters))
        .unwrap_or_default()
        .replace('\n', " ");
    let compositing = layer
        .compositingFilter()
        .map(|filter| format!("{filter:?}"))
        .unwrap_or_default();
    out.push_str(&format!(
        "{:indent$}{} opacity={:.3} hidden={} anims=[{keys}] filters={filters} comp={compositing}\n",
        "",
        layer.class().name().to_string_lossy(),
        shown.opacity(),
        layer.isHidden(),
        indent = depth * 2
    ));
    if let Some(sublayers) = unsafe { layer.sublayers() } {
        for sublayer in sublayers.iter() {
            dump(&sublayer, depth + 1, out);
        }
    }
}
