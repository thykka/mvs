//! A CPU reference for the kaleidoscope filter's coordinate mapping
//! (`kaleidoscope.wgsl`), for tests: the same steps in f64.
//!
//! Angles are measured clockwise from up (y is down). The circle around the
//! center is cut into `segments` equal wedges, each mirrored about its
//! middle, so every wedge shows the same half-wedge of the input twice and
//! neighbours meet without a seam for any count. At angle 0 and zoom 1 the
//! half-wedge clockwise from straight up is the input unchanged. `angle`
//! turns the part of the input that's sampled, under mirrors that stay put,
//! and `zoom` above 1 magnifies.

use std::f64::consts::TAU;

/// The kaleidoscope's params, as the shader sees them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Kaleidoscope {
    pub segments: u32,
    /// Degrees.
    pub angle: f64,
    /// Units from the canvas center, y down.
    pub center: [f64; 2],
    pub zoom: f64,
}

impl Default for Kaleidoscope {
    fn default() -> Self {
        Self {
            segments: 6,
            angle: 0.0,
            center: [0.0, 0.0],
            zoom: 1.0,
        }
    }
}

impl Kaleidoscope {
    /// The point sampled for an output point, both in units from the
    /// canvas center.
    pub fn source(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [cx, cy] = self.center;
        let (qx, qy) = (x - cx, y - cy);
        let r = qx.hypot(qy);
        let w = TAU / f64::from(self.segments.max(1));
        let theta = qx.atan2(-qy);
        let folded = 0.5 * w - (theta.rem_euclid(w) - 0.5 * w).abs();
        let phi = folded + self.angle.to_radians();
        let r = r / self.zoom;
        [cx + r * phi.sin(), cy - r * phi.cos()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    #[test]
    fn the_first_half_wedge_is_unchanged() {
        let k = Kaleidoscope::default();
        // 30° wide: from straight up, clockwise.
        for p in [[0.0, -100.0], [20.0, -100.0], [50.0, -100.0]] {
            assert!(close(k.source(p), p), "{p:?} → {:?}", k.source(p));
        }
    }

    #[test]
    fn one_segment_mirrors_left_and_right() {
        let k = Kaleidoscope {
            segments: 1,
            ..Kaleidoscope::default()
        };
        assert!(close(k.source([-40.0, 25.0]), [40.0, 25.0]));
        assert!(close(k.source([40.0, 25.0]), [40.0, 25.0]));
        // Half a turn samples the left half instead.
        let turned = Kaleidoscope { angle: 180.0, ..k };
        assert!(close(turned.source([40.0, 25.0]), [-40.0, -25.0]));
    }

    #[test]
    fn wedges_mirror_their_neighbours() {
        let k = Kaleidoscope {
            segments: 4,
            ..Kaleidoscope::default()
        };
        // 90° wedges: a point 10° clockwise of up and one 10° anticlockwise
        // (mirrored across the boundary), 80° (mirrored inside the wedge),
        // and 100° (the next wedge) all sample the same point.
        let at = |deg: f64| {
            let a = f64::to_radians(deg);
            [100.0 * a.sin(), -100.0 * a.cos()]
        };
        let want = at(10.0);
        for deg in [-10.0, 80.0, 100.0, 190.0, 280.0] {
            assert!(close(k.source(at(deg)), want), "{deg}°");
        }
    }

    #[test]
    fn center_and_zoom() {
        let k = Kaleidoscope {
            segments: 1,
            center: [100.0, 50.0],
            zoom: 2.0,
            ..Kaleidoscope::default()
        };
        assert!(close(k.source([100.0, 50.0]), [100.0, 50.0]));
        // 40 units left of the center → 20 units right of it.
        assert!(close(k.source([60.0, 50.0]), [120.0, 50.0]));
    }

    #[test]
    fn the_mapping_is_continuous() {
        let k = Kaleidoscope {
            segments: 7,
            angle: 33.0,
            ..Kaleidoscope::default()
        };
        let mut deg = 0.0_f64;
        while deg < 360.0 {
            let at = |d: f64| {
                let a = d.to_radians();
                k.source([80.0 * a.sin(), -80.0 * a.cos()])
            };
            let (a, b) = (at(deg), at(deg + 0.1));
            let step = (a[0] - b[0]).hypot(a[1] - b[1]);
            assert!(step < 0.2, "{deg}°: {step}");
            deg += 0.1;
        }
    }
}
