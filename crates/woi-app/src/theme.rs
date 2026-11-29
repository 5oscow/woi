use gpui::Rgba;

pub const WINDOW_SIZE: f32 = 440.0;
pub const INNER_RADIUS: f32 = 58.0;
pub const OUTER_RADIUS: f32 = 146.0;
pub const GAP_PT: f32 = 5.0;
pub const SLICE_CORNER_RADIUS: f32 = 11.0;
pub const HUB_RADIUS: f32 = 50.0;
pub const DISC_RADIUS: f32 = OUTER_RADIUS + 10.0;
pub const MAX_SLICES: usize = 8;
pub const DROP_GRACE_MS: u64 = 150;
/// A wheel modifier released sooner than this was a tap: the wheel stays open.
/// Held longer, releasing it closes the wheel.
pub const TAP_MS: u64 = 300;

pub const ACCENT_CONVERT: u32 = 0x8B7CFF;

/// Typed color: 0xRRGGBB + alpha. Never pass 8-digit hex to rgb()/rgba() directly.
pub fn color(rgb24: u32, alpha: f32) -> Rgba {
    debug_assert!(rgb24 <= 0xFFFFFF);
    Rgba {
        r: ((rgb24 >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb24 >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb24 & 0xFF) as f32 / 255.0,
        a: alpha.clamp(0.0, 1.0),
    }
}

/// The tint laid over the native Liquid Glass on every woi surface (the
/// woi menu and the wheel), so they read as the same material: a dark veil in
/// Dark Mode, a light one in Light Mode. Keeps text legible on busy
/// wallpapers without hiding the glass.
pub fn glass_tint(dark: bool) -> Rgba {
    if dark {
        color(0x000000, 0.30)
    } else {
        color(0xFFFFFF, 0.45)
    }
}

/// Ink colour for the current appearance: white on dark, black on light.
pub fn ink(dark: bool) -> u32 {
    if dark { 0xFFFFFF } else { 0x000000 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_channels() {
        let c = color(0x8B7CFF, 0.92);
        assert!((c.r - 139.0 / 255.0).abs() < 0.001);
        assert!((c.g - 124.0 / 255.0).abs() < 0.001);
        assert!((c.b - 1.0).abs() < 0.001);
        assert!((c.a - 0.92).abs() < 0.001);
        let white = color(0xFFFFFF, 1.0);
        assert_eq!((white.r, white.g, white.b, white.a), (1.0, 1.0, 1.0, 1.0));
    }

    #[test]
    fn ink_variants() {
        assert_eq!(ink(true), 0xFFFFFF);
        assert_eq!(ink(false), 0x000000);
    }
}
