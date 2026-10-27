//! Native Liquid Glass backdrop (NSGlassEffectView on macOS 26+, else
//! NSVisualEffectView). Main-thread only; !Send.

use objc2::runtime::{AnyClass, AnyObject};
use objc2::{ClassType, msg_send};
use objc2_app_kit::{NSImage, NSView, NSVisualEffectView, NSWindowOrderingMode};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::{Panel, ScreenRect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GlassKind {
    LiquidGlass,
    VisualEffect,
}

/// A native glass view installed under a panel's content.
pub struct GlassBackdrop {
    view: objc2::rc::Retained<NSView>,
    kind: GlassKind,
    window_height: f64,
}

impl GlassBackdrop {
    /// Install under the panel's content view so the Metal view stays on top.
    /// `rect` is in window-local top-left points.
    pub fn install(panel: &Panel, rect: ScreenRect, corner_radius: f64) -> Option<GlassBackdrop> {
        if std::env::var("WOI_GLASS").as_deref() == Ok("off") {
            log::info!("glass: disabled via WOI_GLASS=off");
            return None;
        }
        let window = panel.window();
        let content = window.contentView()?;
        let height = content.frame().size.height;

        // --- try NSGlassEffectView (macOS 26+) ---
        if let Some(class) = AnyClass::get(c"NSGlassEffectView") {
            log::info!("glass: NSGlassEffectView present");
            let frame = cocoa_rect(rect, height);
            let view: objc2::rc::Retained<NSView> = unsafe {
                let alloc: *mut AnyObject = msg_send![class, alloc];
                let view: *mut AnyObject = msg_send![alloc, initWithFrame: frame];
                let view = objc2::rc::Retained::from_raw(view as *mut NSView)?;
                // respondsToSelector guard for setCornerRadius:
                let ok: bool = msg_send![&*view, respondsToSelector: objc2::sel!(setCornerRadius:)];
                if ok {
                    let () = msg_send![&*view, setCornerRadius: corner_radius];
                } else {
                    log::warn!("glass: setCornerRadius: missing");
                }
                // NSGlassEffectView.Style: 0 regular (adapts its brightness to
                // the backdrop, visibly brightening a second or two after
                // showing), 1 clear (the owner's pick)
                let regular = std::env::var("WOI_GLASS_STYLE").as_deref() == Ok("regular");
                let has_style: bool = msg_send![&*view, respondsToSelector: objc2::sel!(setStyle:)];
                if has_style {
                    let () = msg_send![&*view, setStyle: if regular { 0isize } else { 1isize }];
                }
                // Glass is subdued while woi isn't the active app, which is
                // always when the wheel opens. Holding a drag over the wheel
                // lets macOS activate woi after a few seconds, and the glass
                // would brighten mid-drag; pin the subdued look (1) instead.
                let has_subdued: bool =
                    msg_send![&*view, respondsToSelector: objc2::sel!(set_subduedState:)];
                if has_subdued {
                    let () = msg_send![&*view, set_subduedState: 1isize];
                }
                view
            };
            view.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::empty());
            content.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, None);
            log::info!("glass backdrop: kind=LiquidGlass installed");
            return Some(GlassBackdrop {
                view,
                kind: GlassKind::LiquidGlass,
                window_height: height,
            });
        }

        // --- fallback: NSVisualEffectView (hudWindow material) ---
        let frame = cocoa_rect(rect, height);
        let vev = unsafe {
            let alloc: *mut AnyObject = msg_send![NSVisualEffectView::class(), alloc];
            let view: *mut AnyObject = msg_send![alloc, initWithFrame: frame];
            match objc2::rc::Retained::from_raw(view as *mut NSVisualEffectView) {
                Some(view) => view,
                None => {
                    log::error!("glass: NSVisualEffectView alloc failed");
                    return None;
                }
            }
        };
        {
            vev.setMaterial(objc2_app_kit::NSVisualEffectMaterial::HUDWindow);
            vev.setBlendingMode(objc2_app_kit::NSVisualEffectBlendingMode::BehindWindow);
            vev.setState(objc2_app_kit::NSVisualEffectState::Active);
            vev.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::empty());
            if let Some(mask) =
                rounded_mask_image(frame.size.width, frame.size.height, corner_radius)
            {
                vev.setMaskImage(Some(&mask));
            }
            content.addSubview_positioned_relativeTo(&vev, NSWindowOrderingMode::Below, None);
        }
        log::info!("glass backdrop: kind=VisualEffect installed (NSGlassEffectView missing)");
        Some(GlassBackdrop {
            view: unsafe { objc2::rc::Retained::cast_unchecked::<NSView>(vev) },
            kind: GlassKind::VisualEffect,
            window_height: height,
        })
    }

    /// Per-frame reposition + opacity (rect in window-local top-left points).
    pub fn set_frame(&self, rect: ScreenRect, corner_radius: f64, opacity: f32) {
        let frame = cocoa_rect(rect, self.window_height);
        self.view.setFrame(frame);
        self.view.setAlphaValue(opacity.clamp(0.0, 1.0) as f64);
        if self.kind == GlassKind::LiquidGlass {
            let ok: bool = unsafe {
                msg_send![&*self.view, respondsToSelector: objc2::sel!(setCornerRadius:)]
            };
            if ok {
                unsafe {
                    let () = msg_send![&*self.view, setCornerRadius: corner_radius];
                };
            }
        } else if let Some(mask) =
            rounded_mask_image(frame.size.width, frame.size.height, corner_radius)
        {
            let vev = self.view.downcast_ref::<NSVisualEffectView>();
            if let Some(vev) = vev {
                vev.setMaskImage(Some(&mask));
            }
        }
    }
}

/// Convert window-local top-left rect -> AppKit bottom-left frame.
fn cocoa_rect(rect: ScreenRect, window_height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(rect.x, window_height - rect.y - rect.height),
        NSSize::new(rect.width, rect.height),
    )
}

/// Rounded-rect mask image for NSVisualEffectView (corner radius `r`).
fn rounded_mask_image(
    width: f64,
    height: f64,
    radius: f64,
) -> Option<objc2::rc::Retained<NSImage>> {
    let image = unsafe {
        let alloc: *mut AnyObject = msg_send![NSImage::class(), alloc];
        let raw: *mut AnyObject = msg_send![alloc, initWithSize: NSSize::new(width, height)];
        objc2::rc::Retained::from_raw(raw as *mut NSImage)?
    };
    let path = objc2_app_kit::NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)),
        radius,
        radius,
    );
    #[allow(deprecated)]
    image.lockFocus();
    objc2_app_kit::NSColor::whiteColor().setFill();
    path.fill();
    #[allow(deprecated)]
    image.unlockFocus();
    Some(image)
}
