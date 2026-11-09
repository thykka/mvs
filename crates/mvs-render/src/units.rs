//! Render size, preview scale and the spatial unit (`features/compositor.md`
//! → Spatial units).
//!
//! 1 unit is 1 pixel at 1080p on the canvas's short side, so layouts survive
//! changes of resolution, aspect ratio and preview scale.

/// The short side, in pixels, at which 1 unit is 1 pixel.
pub const REFERENCE_SHORT_SIDE: f64 = 1080.0;

/// Output pixels per unit for a canvas of `width × height` pixels.
pub fn unit_scale(width: u32, height: u32) -> f64 {
    f64::from(width.min(height)) / REFERENCE_SHORT_SIDE
}

/// The preview scale: the whole pipeline renders at `canvas × scale`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewScale {
    #[default]
    Full,
    Half,
    Quarter,
}

impl PreviewScale {
    pub fn factor(self) -> f64 {
        match self {
            PreviewScale::Full => 1.0,
            PreviewScale::Half => 0.5,
            PreviewScale::Quarter => 0.25,
        }
    }
}

/// The pixel size a frame renders at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderSize {
    pub width: u32,
    pub height: u32,
}

impl RenderSize {
    /// The project's output size at a preview scale, rounded, at least 1×1.
    pub fn scaled(width: u32, height: u32, scale: PreviewScale) -> Self {
        let s = |v: u32| ((f64::from(v) * scale.factor()).round() as u32).max(1);
        Self {
            width: s(width),
            height: s(height),
        }
    }

    /// Output pixels per unit at this size.
    pub fn unit(self) -> f64 {
        unit_scale(self.width, self.height)
    }

    /// The visible canvas in units: `(width, height)`.
    pub fn size_in_units(self) -> (f64, f64) {
        let u = self.unit();
        (f64::from(self.width) / u, f64::from(self.height) / u)
    }

    pub fn as_array(self) -> [u32; 2] {
        [self.width, self.height]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_is_one_pixel_at_1080p_in_both_orientations() {
        assert_eq!(unit_scale(1920, 1080), 1.0);
        assert_eq!(unit_scale(1080, 1920), 1.0);
    }

    #[test]
    fn unit_follows_the_short_side() {
        assert_eq!(unit_scale(3840, 2160), 2.0);
        assert_eq!(unit_scale(1280, 720), 720.0 / 1080.0);
        assert_eq!(unit_scale(160, 90), 90.0 / 1080.0);
    }

    #[test]
    fn preview_scale_halves_the_unit() {
        let half = RenderSize::scaled(1920, 1080, PreviewScale::Half);
        assert_eq!(
            half,
            RenderSize {
                width: 960,
                height: 540
            }
        );
        assert_eq!(half.unit(), 0.5);
        let quarter = RenderSize::scaled(1920, 1080, PreviewScale::Quarter);
        assert_eq!(quarter.unit(), 0.25);
    }

    #[test]
    fn visible_units_depend_on_aspect_only() {
        let wide = RenderSize::scaled(1920, 1080, PreviewScale::Full);
        assert_eq!(wide.size_in_units(), (1920.0, 1080.0));
        let tall = RenderSize::scaled(1080, 1920, PreviewScale::Full);
        assert_eq!(tall.size_in_units(), (1080.0, 1920.0));
        let uhd = RenderSize::scaled(3840, 2160, PreviewScale::Half);
        assert_eq!(uhd.size_in_units(), (1920.0, 1080.0));
    }

    #[test]
    fn tiny_scaled_sizes_never_reach_zero() {
        let s = RenderSize::scaled(2, 1, PreviewScale::Quarter);
        assert_eq!((s.width, s.height), (1, 1));
    }
}
