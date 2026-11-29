//! A CPU reference for the color adjust filter (`color_adjust.wgsl`), for
//! tests: the same steps in f64.

/// Color adjust's params, as the shader sees them. `tint` is the tint's
/// straight color in the filter's color values (linear with linear
/// blending on).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorAdjust {
    pub exposure: f64,
    pub contrast: f64,
    pub saturation: f64,
    /// Degrees.
    pub hue: f64,
    pub gamma: f64,
    pub tint: [f64; 3],
    pub tint_amount: f64,
}

impl Default for ColorAdjust {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            hue: 0.0,
            gamma: 1.0,
            tint: [1.0; 3],
            tint_amount: 0.0,
        }
    }
}

fn decode(c: f64) -> f64 {
    let x = c.abs();
    let v = if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    };
    c.signum() * v
}

fn encode(c: f64) -> f64 {
    let x = c.abs();
    let v = if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    c.signum() * v
}

/// Linear RGB → OKLab.
pub fn linear_to_oklab([r, g, b]: [f64; 3]) -> [f64; 3] {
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

/// OKLab → linear RGB, unclamped.
pub fn oklab_to_linear([l, a, b]: [f64; 3]) -> [f64; 3] {
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let [l, m, s] = [l_, m_, s_].map(|v| v * v * v);
    [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s,
    ]
}

impl ColorAdjust {
    /// The adjusted straight color for a straight input color, in the
    /// filter's color values.
    pub fn apply(&self, rgb: [f64; 3], linear_blending: bool) -> [f64; 3] {
        let gain = self.exposure.exp2();
        let pivot = if linear_blending { 0.18 } else { 0.5 };
        let mut c = rgb.map(|v| ((v * gain - pivot) * self.contrast + pivot).max(0.0));
        if self.saturation != 1.0 || self.hue != 0.0 {
            let to_linear = |v: f64| if linear_blending { v } else { decode(v) };
            let from_linear = |v: f64| if linear_blending { v } else { encode(v) };
            let [l, a, b] = linear_to_oklab(c.map(to_linear));
            let (sin, cos) = self.hue.to_radians().sin_cos();
            let a2 = (a * cos - b * sin) * self.saturation;
            let b2 = (a * sin + b * cos) * self.saturation;
            c = oklab_to_linear([l, a2, b2]).map(|v| from_linear(v).max(0.0));
        }
        let t = self.tint_amount;
        for (v, tint) in c.iter_mut().zip(self.tint) {
            *v += (*v * tint - *v) * t;
            *v = v.powf(1.0 / self.gamma);
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    #[test]
    fn defaults_change_nothing() {
        let c = [0.2, 0.5, 0.9];
        for linear in [true, false] {
            assert!(close(ColorAdjust::default().apply(c, linear), c));
        }
    }

    #[test]
    fn exposure_is_stops() {
        let up = ColorAdjust {
            exposure: 1.0,
            ..ColorAdjust::default()
        };
        assert!(close(up.apply([0.1, 0.2, 0.3], true), [0.2, 0.4, 0.6]));
    }

    #[test]
    fn contrast_pivots_on_mid_grey() {
        let flat = ColorAdjust {
            contrast: 0.0,
            ..ColorAdjust::default()
        };
        assert!(close(flat.apply([0.9, 0.0, 0.18], true), [0.18; 3]));
        assert!(close(flat.apply([0.9, 0.0, 0.5], false), [0.5; 3]));
        let steep = ColorAdjust {
            contrast: 2.0,
            ..ColorAdjust::default()
        };
        // Below the pivot goes down, and stops at black.
        assert!(close(
            steep.apply([0.28, 0.08, 0.0], true),
            [0.38, 0.0, 0.0]
        ));
    }

    #[test]
    fn zero_saturation_is_grey_with_the_same_lightness() {
        let grey = ColorAdjust {
            saturation: 0.0,
            ..ColorAdjust::default()
        };
        let c = [0.8, 0.1, 0.05];
        let out = grey.apply(c, true);
        assert!((out[0] - out[1]).abs() < 1e-6 && (out[1] - out[2]).abs() < 1e-6);
        assert!((linear_to_oklab(out)[0] - linear_to_oklab(c)[0]).abs() < 1e-6);
    }

    #[test]
    fn hue_rotates_in_oklch() {
        let turn = |hue| ColorAdjust {
            hue,
            ..ColorAdjust::default()
        };
        // Low chroma, so every rotation stays in gamut (negatives clamp).
        let c = [0.4, 0.3, 0.25];
        // Half a turn twice is the same color.
        assert!(close(
            turn(180.0).apply(turn(180.0).apply(c, true), true),
            c
        ));
        let lab = linear_to_oklab(c);
        let rotated = linear_to_oklab(turn(90.0).apply(c, true));
        // Same lightness and chroma, hue 90° on.
        assert!((rotated[0] - lab[0]).abs() < 1e-6);
        assert!(
            (rotated.map(|v| v * v)[1..].iter().sum::<f64>() - (lab[1].powi(2) + lab[2].powi(2)))
                .abs()
                < 1e-9
        );
        let angle = |l: [f64; 3]| l[2].atan2(l[1]).to_degrees();
        assert!(((angle(rotated) - angle(lab)).rem_euclid(360.0) - 90.0).abs() < 1e-4);
    }

    #[test]
    fn tint_and_gamma() {
        let tinted = ColorAdjust {
            tint: [1.0, 0.5, 0.0],
            tint_amount: 0.5,
            ..ColorAdjust::default()
        };
        assert!(close(tinted.apply([0.4, 0.4, 0.4], true), [0.4, 0.3, 0.2]));
        let gamma = ColorAdjust {
            gamma: 2.0,
            ..ColorAdjust::default()
        };
        assert!(close(gamma.apply([0.25, 1.0, 0.0], true), [0.5, 1.0, 0.0]));
    }
}
