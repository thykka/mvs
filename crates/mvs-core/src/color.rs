//! Colors as the project stores them: `#rrggbb` or `#rrggbbaa`, sRGB with
//! straight alpha (`DESIGN.md` → Rendering).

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

/// The sRGB transfer function, decoded: sRGB-encoded `[0, 1]` → linear.
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The sRGB transfer function, encoded: linear `[0, 1]` → sRGB-encoded.
/// Must match `linear_to_srgb` in `mvs-render`'s `shaders/output.wgsl`.
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Formats sRGB `[0, 1]` components as `#rrggbbaa`, clamping each.
pub fn to_hex(c: [f64; 4]) -> String {
    let [r, g, b, a] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

fn decode(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(c: f64) -> f64 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB-encoded `[r, g, b]` → OKLab `[L, a, b]` (Björn Ottosson's matrices).
pub fn srgb_to_oklab(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(decode);
    let l = 0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b;
    let m = 0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b;
    let s = 0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b;
    let [l, m, s] = [l, m, s].map(f64::cbrt);
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

/// OKLab `[L, a, b]` → sRGB-encoded `[r, g, b]`, unclamped.
pub fn oklab_to_srgb(lab: [f64; 3]) -> [f64; 3] {
    let [l, a, b] = lab;
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let [l, m, s] = [l_, m_, s_].map(|v| v * v * v);
    [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s,
    ]
    .map(encode_signed)
}

/// [`encode`], mirrored for the small negatives OKLab can give out of gamut.
fn encode_signed(c: f64) -> f64 {
    c.signum() * encode(c.abs())
}

/// Blends two sRGB colors with straight alpha: the color in OKLab, alpha
/// linearly. `t` may overshoot `0..=1` (back and elastic easings); the
/// result is sRGB, unclamped.
pub fn mix_oklab(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    let la = srgb_to_oklab([a[0], a[1], a[2]]);
    let lb = srgb_to_oklab([b[0], b[1], b[2]]);
    let lab = [0, 1, 2].map(|i| la[i] + (lb[i] - la[i]) * t);
    let [r, g, bl] = oklab_to_srgb(lab);
    [r, g, bl, a[3] + (b[3] - a[3]) * t]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_round_trips_every_gray_and_the_primaries() {
        let mut colors: Vec<[f64; 3]> = (0..=255).map(|v| [f64::from(v) / 255.0; 3]).collect();
        colors.extend([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        for c in colors {
            let back = oklab_to_srgb(srgb_to_oklab(c));
            for i in 0..3 {
                // The published matrices carry ~10 digits.
                assert!((back[i] - c[i]).abs() < 1e-5, "{c:?} → {back:?}");
            }
        }
        // White is L = 1, with no chroma.
        let w = srgb_to_oklab([1.0; 3]);
        assert!((w[0] - 1.0).abs() < 1e-6 && w[1].abs() < 1e-6 && w[2].abs() < 1e-6);
    }

    #[test]
    fn hex_output_clamps_and_rounds() {
        assert_eq!(to_hex([1.2, 0.5, -0.1, 1.0]), "#ff8000ff");
    }

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_hex("#ff0080"), Some([1.0, 0.0, 128.0 / 255.0, 1.0]));
        assert_eq!(parse_hex("#00000080"), Some([0.0, 0.0, 0.0, 128.0 / 255.0]));
        assert_eq!(parse_hex("#FFFFFF"), Some([1.0; 4]));
        assert_eq!(parse_hex("ff0080"), None);
        assert_eq!(parse_hex("#ff008"), None);
        assert_eq!(parse_hex("#gg0080"), None);
        assert_eq!(parse_hex("#ff00€"), None);
    }
}
