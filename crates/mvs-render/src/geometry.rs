//! Layer texture placement and the layer transform (`features/compositor.md` →
//! Frame pipeline).
//!
//! Three coordinate spaces meet here:
//! - **canvas pixels:** origin at the canvas's top-left corner, y down, in
//!   render pixels (so they already include the preview scale);
//! - **units:** origin at the canvas center, y down, scaled by
//!   [`crate::units::unit_scale`];
//! - **layer texels:** pixels of the layer texture, which is the canvas plus
//!   a margin when clipping is off ([`LayerSpace`]).

use mvs_core::project::Transform;

/// Where a layer texture sits relative to the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerSpace {
    /// Texture size in texels.
    pub size: [u32; 2],
    /// Texel coordinates of the canvas's top-left corner: `texel = canvas_px + offset`.
    pub offset: [u32; 2],
}

impl LayerSpace {
    /// Clipping on: the texture is the canvas, so content past the edge is cut
    /// off. Clipping off: a margin of half the canvas on each side (rounded
    /// up), so content moved or scaled in from outside stays intact.
    pub fn new(canvas: [u32; 2], clip: bool) -> Self {
        if clip {
            Self {
                size: canvas,
                offset: [0, 0],
            }
        } else {
            let margin = canvas.map(|v| v.div_ceil(2));
            Self {
                size: [canvas[0] + 2 * margin[0], canvas[1] + 2 * margin[1]],
                offset: margin,
            }
        }
    }

    /// The layer texel position of a point given in units.
    pub fn texel_from_units(&self, canvas: [u32; 2], unit: f64, x: f64, y: f64) -> [f64; 2] {
        [
            f64::from(canvas[0]) * 0.5 + x * unit + f64::from(self.offset[0]),
            f64::from(canvas[1]) * 0.5 + y * unit + f64::from(self.offset[1]),
        ]
    }
}

/// A 2D affine map: `x' = a·x + b·y + tx`, `y' = c·x + d·y + ty`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine2 {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Affine2 {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    pub fn translate(x: f64, y: f64) -> Self {
        Self {
            tx: x,
            ty: y,
            ..Self::IDENTITY
        }
    }

    pub fn apply(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        [
            self.a * x + self.b * y + self.tx,
            self.c * x + self.d * y + self.ty,
        ]
    }

    /// `self ∘ other`: apply `other` first, then `self`.
    pub fn then_after(&self, other: &Self) -> Self {
        Self {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            tx: self.a * other.tx + self.b * other.ty + self.tx,
            ty: self.c * other.tx + self.d * other.ty + self.ty,
        }
    }

    /// `None` when the map collapses the plane (scale 0).
    pub fn inverse(&self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Self {
            a,
            b,
            c,
            d,
            tx: -(a * self.tx + b * self.ty),
            ty: -(c * self.tx + d * self.ty),
        })
    }
}

/// The layer transform in canvas pixels: layer content at canvas pixel `p`
/// lands at `A + R·S·(p − A) + T`, where
/// - `A` is the anchor, as a fraction of the canvas (0.5, 0.5 is its center),
/// - `S` scales by `scale_x` and `scale_y` along the layer's own axes,
/// - `R` rotates by `rotation` degrees, clockwise on screen (y points down),
/// - `T` is the position, in units.
pub fn layer_to_canvas(t: &Transform, canvas: [u32; 2], unit: f64) -> Affine2 {
    let ax = t.anchor_x * f64::from(canvas[0]);
    let ay = t.anchor_y * f64::from(canvas[1]);
    let (sin, cos) = t.rotation.to_radians().sin_cos();
    let [sx, sy] = t.scale();
    let (a, b, c, d) = (cos * sx, -sin * sy, sin * sx, cos * sy);
    // A + M·(p − A) + T = M·p + (A − M·A + T)
    Affine2 {
        a,
        b,
        c,
        d,
        tx: ax - (a * ax + b * ay) + t.x * unit,
        ty: ay - (c * ax + d * ay) + t.y * unit,
    }
}

/// What the composite shader evaluates per output pixel: canvas pixel → the
/// layer texel that lands there. `None` when the layer is scaled to 0.
pub fn texel_from_canvas(
    t: &Transform,
    space: &LayerSpace,
    canvas: [u32; 2],
    unit: f64,
) -> Option<Affine2> {
    let inv = layer_to_canvas(t, canvas, unit).inverse()?;
    let offset = Affine2::translate(f64::from(space.offset[0]), f64::from(space.offset[1]));
    Some(offset.then_after(&inv))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    const HD: [u32; 2] = [1920, 1080];

    #[test]
    fn default_transform_is_identity() {
        let m = layer_to_canvas(&Transform::default(), HD, 1.0);
        for p in [[0.0, 0.0], [1919.5, 3.25], [960.0, 540.0]] {
            assert!(close(m.apply(p), p));
        }
    }

    #[test]
    fn scale_is_around_the_anchor() {
        let t = Transform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        assert!(close(m.apply([960.0, 540.0]), [960.0, 540.0]));
        assert!(close(m.apply([0.0, 0.0]), [480.0, 270.0]));

        let t = Transform {
            scale_x: 2.0,
            scale_y: 2.0,
            anchor_x: 0.0,
            anchor_y: 0.0,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        assert!(close(m.apply([0.0, 0.0]), [0.0, 0.0]));
        assert!(close(m.apply([100.0, 50.0]), [200.0, 100.0]));
    }

    #[test]
    fn rotation_is_clockwise_on_screen_around_the_anchor() {
        let t = Transform {
            rotation: 90.0,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        // A point right of center moves below it (y points down).
        assert!(close(m.apply([1060.0, 540.0]), [960.0, 640.0]));
        assert!(close(m.apply([960.0, 540.0]), [960.0, 540.0]));

        let t = Transform {
            rotation: 180.0,
            anchor_x: 1.0,
            anchor_y: 1.0,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        assert!(close(m.apply([1920.0, 1080.0]), [1920.0, 1080.0]));
        assert!(close(m.apply([1910.0, 1080.0]), [1930.0, 1080.0]));
    }

    #[test]
    fn position_is_in_units() {
        let t = Transform {
            x: 100.0,
            y: -20.0,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, [3840, 2160], 2.0);
        assert!(close(m.apply([0.0, 0.0]), [200.0, -40.0]));
    }

    #[test]
    fn position_applies_after_scale_and_rotation() {
        let t = Transform {
            x: 10.0,
            scale_x: 2.0,
            scale_y: 2.0,
            rotation: 90.0,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        // (961, 540) is 1 px right of the anchor → 2 px below it, then 10 right.
        assert!(close(m.apply([961.0, 540.0]), [970.0, 542.0]));
    }

    #[test]
    fn inverse_undoes_the_transform() {
        let t = Transform {
            x: 33.0,
            y: -7.5,
            scale_x: 1.7,
            scale_y: -0.6,
            rotation: 23.0,
            anchor_x: 0.2,
            anchor_y: 0.9,
            scale_linked: false,
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        let inv = m.inverse().unwrap();
        for p in [[0.0, 0.0], [123.0, 456.0], [1919.0, 1079.0]] {
            assert!(close(inv.apply(m.apply(p)), p));
        }
        assert!(close(
            m.then_after(&inv).apply([5.0, 6.0]),
            Affine2::IDENTITY.apply([5.0, 6.0])
        ));
    }

    #[test]
    fn zero_scale_has_no_inverse() {
        let t = Transform {
            scale_x: 0.0,
            scale_y: 0.0,
            ..Transform::default()
        };
        assert!(layer_to_canvas(&t, HD, 1.0).inverse().is_none());
        let space = LayerSpace::new(HD, true);
        assert!(texel_from_canvas(&t, &space, HD, 1.0).is_none());
    }

    #[test]
    fn negative_scale_mirrors() {
        let t = Transform {
            scale_x: -1.0,
            scale_y: -1.0,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        assert!(close(m.apply([0.0, 0.0]), [1920.0, 1080.0]));
    }

    #[test]
    fn x_and_y_scale_separately_when_unlinked() {
        let t = Transform {
            scale_x: -1.0,
            scale_y: 0.5,
            scale_linked: false,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        // Flipped horizontally, squashed vertically, around the center.
        assert!(close(m.apply([0.0, 0.0]), [1920.0, 270.0]));
        assert!(close(m.apply([1920.0, 1080.0]), [0.0, 810.0]));
    }

    #[test]
    fn linked_y_follows_x() {
        let t = Transform {
            scale_x: 2.0,
            scale_y: 0.5,
            anchor_x: 0.0,
            anchor_y: 0.0,
            ..Transform::default()
        };
        assert_eq!(t.scale(), [2.0, 2.0]);
        let m = layer_to_canvas(&t, HD, 1.0);
        assert!(close(m.apply([100.0, 50.0]), [200.0, 100.0]));
    }

    #[test]
    fn unlinked_scale_applies_along_the_layer_axes_before_rotation() {
        let t = Transform {
            scale_x: 2.0,
            scale_y: 3.0,
            scale_linked: false,
            rotation: 90.0,
            ..Transform::default()
        };
        let m = layer_to_canvas(&t, HD, 1.0);
        // 1 px right of the anchor stretches to 2 px, then turns to point down;
        // 1 px below stretches to 3 px, then turns to point left.
        assert!(close(m.apply([961.0, 540.0]), [960.0, 542.0]));
        assert!(close(m.apply([960.0, 541.0]), [957.0, 540.0]));
    }

    #[test]
    fn clipped_layer_space_is_the_canvas() {
        let s = LayerSpace::new(HD, true);
        assert_eq!(s.size, HD);
        assert_eq!(s.offset, [0, 0]);
    }

    #[test]
    fn unclipped_layer_space_has_a_half_canvas_margin() {
        let s = LayerSpace::new(HD, false);
        assert_eq!(s.size, [3840, 2160]);
        assert_eq!(s.offset, [960, 540]);
        // 4× the texels.
        assert_eq!(u64::from(s.size[0]) * u64::from(s.size[1]), 4 * 1920 * 1080);
        // Odd sizes round the margin up.
        let s = LayerSpace::new([5, 3], false);
        assert_eq!(s.offset, [3, 2]);
        assert_eq!(s.size, [11, 7]);
    }

    #[test]
    fn units_map_to_texels_from_the_center() {
        let clipped = LayerSpace::new(HD, true);
        assert_eq!(clipped.texel_from_units(HD, 1.0, 0.0, 0.0), [960.0, 540.0]);
        assert_eq!(
            clipped.texel_from_units(HD, 1.0, -960.0, -540.0),
            [0.0, 0.0]
        );
        let open = LayerSpace::new(HD, false);
        assert_eq!(open.texel_from_units(HD, 1.0, 0.0, 0.0), [1920.0, 1080.0]);
        let half = [960, 540];
        assert_eq!(
            LayerSpace::new(half, true).texel_from_units(half, 0.5, 100.0, 0.0),
            [530.0, 270.0]
        );
    }

    #[test]
    fn texel_map_includes_the_margin() {
        let space = LayerSpace::new(HD, false);
        let m = texel_from_canvas(&Transform::default(), &space, HD, 1.0).unwrap();
        assert!(close(m.apply([0.0, 0.0]), [960.0, 540.0]));

        // At 50% scale, the canvas corner shows content from outside the canvas.
        let t = Transform {
            scale_x: 0.5,
            scale_y: 0.5,
            ..Transform::default()
        };
        let m = texel_from_canvas(&t, &space, HD, 1.0).unwrap();
        assert!(close(m.apply([0.0, 0.0]), [0.0, 0.0]));
    }
}
