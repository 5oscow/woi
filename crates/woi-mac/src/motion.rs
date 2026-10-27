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
    NSValueCATransform3DAdditions, kCAFillModeBackwards, kCAFillModeBoth,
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
        let from = if self.concealed.replace(false) {
            0.0
        } else {
            f64::from(presented(&layer).0).clamp(0.0, 1.0)
        };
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

    /// Hide instantly (no animation) until the next `reveal`. Committed on
    /// the spot: window alpha changes reach the screen without waiting for
    /// the Core Animation transaction, so a pending conceal could otherwise
    /// let a just-shown window flash its content at full opacity.
    pub fn conceal(&self) {
        if let Some(layer) = self.content_layer() {
            let hidden =
                CABasicAnimation::animationWithKeyPath(Some(&NSString::from_str("opacity")));
            set_values(&hidden, &NSNumber::new_f64(0.0), &NSNumber::new_f64(0.0));
            replace(&layer, &hidden, OPACITY_KEY, true);
            self.concealed.set(true);
            objc2_quartz_core::CATransaction::flush();
        }
    }

    /// Content-layer opacity currently on screen, mid-animation included.
    /// None while the layer has no on-screen state yet.
    pub fn presented_opacity(&self) -> Option<f32> {
        let layer = self.content_layer()?;
        let shown = unsafe { layer.presentationLayer() }?;
        Some(shown.opacity())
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
/// Swap in `animation` for `key`. It fills backwards too: the render server
/// may start it a frame after the old one is gone, and in that gap the layer
/// would otherwise show its model values (fully opaque, full size).
fn replace(layer: &CALayer, animation: &CABasicAnimation, key: &str, hold: bool) {
    if hold {
        animation.setFillMode(unsafe { kCAFillModeBoth });
        animation.setRemovedOnCompletion(false);
    } else {
        animation.setFillMode(unsafe { kCAFillModeBackwards });
    }
    layer.addAnimation_forKey(animation, Some(&NSString::from_str(key)));
}
