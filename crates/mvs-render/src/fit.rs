//! Image fitting math (`features/compositor.md` → Image layer): where an image
//! lands on the canvas for each fit mode, and how the `blur_extend` backdrop
//! is blurred. Pure, so it's unit-tested without a device.

use mvs_core::project::Fit;

/// An axis-aligned rectangle: top-left corner and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    /// The whole image in texture coordinates.
    pub const UNIT: Self = Self {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    /// A `w × h` rectangle centered on the origin.
    pub fn centered(w: f64, h: f64) -> Self {
        Self {
            x: -w / 2.0,
            y: -h / 2.0,
            w,
            h,
        }
    }
}

/// Where one image quad goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// On the canvas, in units (origin at the canvas center, y down).
    pub dst: Rect,
    /// The part of the image shown across `dst`, in texture coordinates.
    /// Beyond `[0, 1]` only for `mirror_extend`, whose sampler mirrors.
    pub uv: Rect,
}

/// Where an `image` (pixels) lands on a `canvas` (units, `[w, h]`).
///
/// For `blur_extend` this is the sharp, `contain`-fitted image on top; its
/// backdrop is the `cover` placement.
pub fn fit_rect(image: [u32; 2], canvas: [f64; 2], fit: Fit) -> Placement {
    let [iw, ih] = image.map(f64::from);
    let [cw, ch] = canvas;
    let full = Rect::centered(cw, ch);
    if iw <= 0.0 || ih <= 0.0 || cw <= 0.0 || ch <= 0.0 {
        return Placement {
            dst: Rect::centered(0.0, 0.0),
            uv: Rect::UNIT,
        };
    }
    let contain = (cw / iw).min(ch / ih);
    // The canvas measured in image widths and heights at scale `s`, centered
    // on the image.
    let uv_at = |s: f64| {
        let (w, h) = (cw / (iw * s), ch / (ih * s));
        Rect {
            x: (1.0 - w) / 2.0,
            y: (1.0 - h) / 2.0,
            w,
            h,
        }
    };
    match fit {
        Fit::Contain | Fit::BlurExtend => Placement {
            dst: Rect::centered(iw * contain, ih * contain),
            uv: Rect::UNIT,
        },
        Fit::Cover => Placement {
            dst: full,
            uv: uv_at((cw / iw).max(ch / ih)),
        },
        Fit::Stretch => Placement {
            dst: full,
            uv: Rect::UNIT,
        },
        Fit::MirrorExtend => Placement {
            dst: full,
            uv: uv_at(contain),
        },
    }
}

/// The largest blur sigma, in work-texture pixels, before the backdrop is
/// rendered at a smaller size instead. Keeps the kernel short at any blur.
pub const MAX_WORK_SIGMA: f64 = 4.0;

/// The largest downscale of the backdrop.
pub const MAX_DOWNSCALE: u32 = 64;

/// How the `blur_extend` backdrop is blurred: rendered at `1 / downscale` of
/// the canvas, then a separable Gaussian with `sigma` and `radius` (taps on
/// each side) in those smaller pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurPlan {
    pub downscale: u32,
    pub sigma: f64,
    pub radius: u32,
}

/// The blur for a Gaussian of `sigma_px` render pixels. `blur` is the
/// Gaussian's standard deviation in units, like CSS `blur()`, so callers pass
/// `blur × unit`. A sigma under ¼ pixel is no blur (radius 0).
pub fn blur_plan(sigma_px: f64) -> BlurPlan {
    let sigma_px = if sigma_px.is_finite() {
        sigma_px.max(0.0)
    } else {
        0.0
    };
    let mut downscale = 1;
    while downscale < MAX_DOWNSCALE && sigma_px / f64::from(downscale) > MAX_WORK_SIGMA {
        downscale *= 2;
    }
    let sigma = sigma_px / f64::from(downscale);
    let radius = if sigma < 0.25 {
        0
    } else {
        (3.0 * sigma).ceil() as u32
    };
    BlurPlan {
        downscale,
        sigma,
        radius,
    }
}

impl BlurPlan {
    /// The backdrop's work texture size for a canvas of `canvas` pixels.
    pub fn work_size(&self, canvas: [u32; 2]) -> [u32; 2] {
        canvas.map(|v| v.div_ceil(self.downscale).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: [f64; 2] = [1920.0, 1080.0];
    const VERTICAL: [f64; 2] = [1080.0, 1920.0];
    /// A 4:3 image.
    const IMG: [u32; 2] = [800, 600];

    fn close(a: Rect, b: Rect) {
        let ok = [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)]
            .iter()
            .all(|(p, q)| (p - q).abs() < 1e-9);
        assert!(ok, "{a:?} != {b:?}");
    }

    #[test]
    fn contain_fits_the_whole_image_with_bars() {
        let p = fit_rect(IMG, HD, Fit::Contain);
        close(p.dst, Rect::centered(1440.0, 1080.0));
        close(p.uv, Rect::UNIT);
        // Vertical canvas: bars above and below.
        let p = fit_rect(IMG, VERTICAL, Fit::Contain);
        close(p.dst, Rect::centered(1080.0, 810.0));
    }

    #[test]
    fn cover_fills_the_canvas_and_crops() {
        let p = fit_rect(IMG, HD, Fit::Cover);
        close(p.dst, Rect::centered(1920.0, 1080.0));
        // Scaled to 1920 × 1440: the middle 1080 rows show.
        close(
            p.uv,
            Rect {
                x: 0.0,
                y: 0.125,
                w: 1.0,
                h: 0.75,
            },
        );
        // Vertical: the middle 1080 of 2560 columns.
        let p = fit_rect(IMG, VERTICAL, Fit::Cover);
        let w = 1080.0 / 2560.0;
        close(
            p.uv,
            Rect {
                x: (1.0 - w) / 2.0,
                y: 0.0,
                w,
                h: 1.0,
            },
        );
    }

    #[test]
    fn stretch_ignores_the_aspect_ratio() {
        for canvas in [HD, VERTICAL] {
            let p = fit_rect(IMG, canvas, Fit::Stretch);
            close(p.dst, Rect::centered(canvas[0], canvas[1]));
            close(p.uv, Rect::UNIT);
        }
    }

    #[test]
    fn mirror_extend_maps_the_contain_area_to_the_image() {
        let p = fit_rect(IMG, HD, Fit::MirrorExtend);
        close(p.dst, Rect::centered(1920.0, 1080.0));
        // The image spans 1440 of 1920 columns; the bars sample past [0, 1].
        let w = 1920.0 / 1440.0;
        close(
            p.uv,
            Rect {
                x: (1.0 - w) / 2.0,
                y: 0.0,
                w,
                h: 1.0,
            },
        );
        // Where the contain rectangle's left edge lands, u is 0.
        let contain = fit_rect(IMG, HD, Fit::Contain).dst;
        let u = p.uv.x + (contain.x - p.dst.x) / p.dst.w * p.uv.w;
        assert!(u.abs() < 1e-9);
    }

    #[test]
    fn blur_extend_draws_the_contained_image_on_top() {
        assert_eq!(
            fit_rect(IMG, HD, Fit::BlurExtend),
            fit_rect(IMG, HD, Fit::Contain)
        );
    }

    #[test]
    fn matching_aspect_ratios_fill_exactly_in_every_mode() {
        for fit in [
            Fit::Contain,
            Fit::Cover,
            Fit::Stretch,
            Fit::BlurExtend,
            Fit::MirrorExtend,
        ] {
            let p = fit_rect([3840, 2160], HD, fit);
            close(p.dst, Rect::centered(1920.0, 1080.0));
            close(p.uv, Rect::UNIT);
        }
    }

    #[test]
    fn layouts_are_the_same_in_units_at_any_resolution() {
        // The canvas in units is the same at 1080p and 4K, so the placement is.
        assert_eq!(
            fit_rect(IMG, HD, Fit::Contain),
            fit_rect([1600, 1200], HD, Fit::Contain)
        );
    }

    #[test]
    fn empty_sizes_place_nothing() {
        for (img, canvas) in [([0, 10], HD), ([10, 10], [0.0, 5.0])] {
            let p = fit_rect(img, canvas, Fit::Cover);
            assert_eq!(p.dst.w * p.dst.h, 0.0);
        }
    }

    #[test]
    fn small_blurs_render_at_full_size() {
        let p = blur_plan(3.0);
        assert_eq!(p.downscale, 1);
        assert_eq!(p.sigma, 3.0);
        assert_eq!(p.radius, 9);
    }

    #[test]
    fn large_blurs_render_smaller() {
        // The default 40 units at 1080p.
        let p = blur_plan(40.0);
        assert_eq!(p.downscale, 16);
        assert_eq!(p.sigma, 2.5);
        assert_eq!(p.radius, 8);
        assert!(p.sigma <= MAX_WORK_SIGMA);
        // At 4K the same blur is twice the pixels and renders at the same
        // work size relative to the canvas.
        let k = blur_plan(80.0);
        assert_eq!(k.downscale, 32);
        assert_eq!(k.sigma, p.sigma);
        assert_eq!(k.work_size([3840, 2160]), p.work_size([1920, 1080]));
    }

    #[test]
    fn huge_blurs_cap_the_downscale() {
        let p = blur_plan(1e6);
        assert_eq!(p.downscale, MAX_DOWNSCALE);
        assert_eq!(p.work_size([100, 30]), [2, 1]);
    }

    #[test]
    fn no_blur_has_no_taps() {
        for s in [0.0, -5.0, 0.1, f64::NAN] {
            let p = blur_plan(s);
            assert_eq!((p.downscale, p.radius), (1, 0), "{s}");
        }
    }
}
