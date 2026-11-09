//! sRGB ↔ linear conversion and color preparation (`features/compositor.md` →
//! Color).
//!
//! Colors in the UI and in scripts are sRGB with straight alpha. Content
//! converts them with [`prepare`] when it draws: to linear if linear blending
//! is on, unchanged otherwise, and then premultiplied, which is what the layer
//! textures hold.

/// The sRGB transfer function, decoded: sRGB-encoded `[0, 1]` → linear.
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The sRGB transfer function, encoded: linear `[0, 1]` → sRGB-encoded.
/// Must match `linear_to_srgb` in `shaders/output.wgsl`.
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// An sRGB color with straight alpha → the premultiplied value content
/// writes into a layer texture: linear if `linear_blending`, sRGB-encoded
/// numbers otherwise. Alpha is never converted.
pub fn prepare(srgba: [f32; 4], linear_blending: bool) -> [f32; 4] {
    let [r, g, b, a] = srgba;
    let conv = |c: f32| {
        if linear_blending {
            srgb_to_linear(c)
        } else {
            c
        }
    };
    [conv(r) * a, conv(g) * a, conv(b) * a, a]
}

/// Parses `#rrggbb` or `#rrggbbaa` into sRGB `[0, 1]` components.
pub fn parse_hex(s: &str) -> Option<[f32; 4]> {
    let hex = s.strip_prefix('#')?;
    if !(hex.len() == 6 || hex.len() == 8) || !hex.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let a = if hex.len() == 8 { byte(6)? } else { 255 };
    Some([byte(0)?, byte(2)?, byte(4)?, a].map(|b| f32::from(b) / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
        // sRGB 0.5 is about 21.4% linear light.
        assert!((srgb_to_linear(0.5) - 0.214_041).abs() < 1e-5);
        assert!((linear_to_srgb(0.214_041) - 0.5).abs() < 1e-5);
        // The linear segment near black.
        assert!((srgb_to_linear(0.04) - 0.04 / 12.92).abs() < 1e-9);
    }

    #[test]
    fn round_trips_every_8_bit_value() {
        for i in 0..=255u8 {
            let c = f32::from(i) / 255.0;
            let back = linear_to_srgb(srgb_to_linear(c));
            assert!((back - c).abs() < 1e-5, "{i}: {back} vs {c}");
        }
    }

    #[test]
    fn conversion_is_monotonic() {
        let mut prev = -1.0;
        for i in 0..=1000 {
            let v = srgb_to_linear(i as f32 / 1000.0);
            assert!(v > prev);
            prev = v;
        }
    }

    #[test]
    fn prepare_converts_then_premultiplies() {
        let c = prepare([0.5, 1.0, 0.0, 0.5], true);
        assert!((c[0] - srgb_to_linear(0.5) * 0.5).abs() < 1e-7);
        assert_eq!(c[1], 0.5);
        assert_eq!(c[2], 0.0);
        assert_eq!(c[3], 0.5);
        assert_eq!(prepare([0.5, 1.0, 0.0, 0.5], false), [0.25, 0.5, 0.0, 0.5]);
    }

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_hex("#ff0080"), Some([1.0, 0.0, 128.0 / 255.0, 1.0]));
        assert_eq!(parse_hex("#00000080"), Some([0.0, 0.0, 0.0, 128.0 / 255.0]));
        assert_eq!(parse_hex("ff0080"), None);
        assert_eq!(parse_hex("#ff008"), None);
        assert_eq!(parse_hex("#gg0080"), None);
    }
}
