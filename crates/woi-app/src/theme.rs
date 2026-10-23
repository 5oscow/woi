use gpui::{Hsla, Rgba};

pub const WINDOW_SIZE: f32 = 440.0;
pub const INNER_RADIUS: f32 = 58.0;
pub const OUTER_RADIUS: f32 = 146.0;
pub const GAP_PT: f32 = 5.0;
#[allow(dead_code)]
pub const SLICE_CORNER_RADIUS: f32 = 11.0;
#[allow(dead_code)]
pub const HUB_RADIUS: f32 = 50.0;
pub const DISC_RADIUS: f32 = OUTER_RADIUS + 10.0;
pub const MAX_SLICES: usize = 8;
pub const DROP_GRACE_MS: u64 = 150;
pub const CLOSE_MS: u64 = 100;
#[allow(dead_code)]
pub const CONFIRM_FLASH_MS: f32 = 90.0;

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

#[allow(dead_code)]
/// Lighten/darken an RGB triple by `amount` in [-1, 1].
pub fn shift_light(rgb24: u32, amount: f32) -> u32 {
    let channel = |v: u32| -> u32 {
        let f = v as f32;
        let shifted = if amount >= 0.0 {
            f + (255.0 - f) * amount
        } else {
            f * (1.0 + amount)
        };
        shifted.round().clamp(0.0, 255.0) as u32
    };
    (channel((rgb24 >> 16) & 0xFF) << 16)
        | (channel((rgb24 >> 8) & 0xFF) << 8)
        | channel(rgb24 & 0xFF)
}

#[allow(dead_code)]
pub fn hsla(rgb24: u32, alpha: f32) -> Hsla {
    color(rgb24, alpha).into()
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

    #[test]
    fn shift_light_works() {
        let lighter = shift_light(0x8B7CFF, 0.12);
        let c = color(lighter, 1.0);
        assert!(c.r > 139.0 / 255.0 && c.b >= 1.0);
        let darker = shift_light(0x8B7CFF, -0.5);
        let c = color(darker, 1.0);
        assert!(c.r < 139.0 / 255.0);
    }
}
