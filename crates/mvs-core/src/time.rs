//! Project time, frames and layer timing (`features/project-model.md` → Time).
//!
//! Project time `t` is in seconds as `f64`, and `t = 0` is the start of the
//! head padding. Stored times are always seconds, never frames.

use serde::{Deserialize, Serialize};

/// Products like `0.1 * 30` land a hair above the exact integer. Frame math
/// treats anything within this distance of an integer as that integer.
const FRAME_EPS: f64 = 1e-9;

/// Time of frame `n`: `n / fps`. Rendering only ever samples these times.
pub fn frame_time(n: u64, fps: u32) -> f64 {
    n as f64 / f64::from(fps)
}

/// Number of frames in `duration` seconds: `ceil(duration * fps)`.
pub fn frame_count(duration: f64, fps: u32) -> u64 {
    let frames = duration * f64::from(fps);
    if frames <= 0.0 {
        0
    } else {
        (frames - FRAME_EPS).ceil() as u64
    }
}

/// The frame showing time `t`: the last frame whose time is `<= t`.
pub fn frame_at(t: f64, fps: u32) -> u64 {
    let frames = t * f64::from(fps);
    if frames <= 0.0 {
        0
    } else {
        (frames + FRAME_EPS).floor() as u64
    }
}

/// The frame containing time `t`, also before 0: the last frame whose
/// time is `<= t`, counting backwards past frame 0 as negative frames.
pub fn frame_containing(t: f64, fps: u32) -> i64 {
    (t * f64::from(fps) + FRAME_EPS).floor() as i64
}

/// A layer's in/out range and fades, in project seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timing {
    #[serde(rename = "in")]
    pub in_: f64,
    /// `None` means the project end ("whole track" when `in_` is 0).
    pub out: Option<f64>,
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Default for Timing {
    /// The whole track, without fades.
    fn default() -> Self {
        Self {
            in_: 0.0,
            out: None,
            fade_in: 0.0,
            fade_out: 0.0,
        }
    }
}

impl Timing {
    /// The out point, with `None` resolved to `project_end`.
    pub fn out_at(&self, project_end: f64) -> f64 {
        self.out.unwrap_or(project_end)
    }

    /// The timing after the song moves by `delta` seconds of project time
    /// (a head padding change, `features/project-settings.md` → Sections),
    /// and how many seconds were cut from its start.
    ///
    /// `in` and `out` move by `delta`, except that an `in` of 0 stays (a
    /// background still covers the padding) and a null `out` stays null.
    /// Nothing goes below 0: what would is cut, and `out` stops at `in`.
    pub fn follow_song(&self, delta: f64) -> (Timing, f64) {
        let (in_, cut) = if self.in_ == 0.0 {
            (0.0, 0.0)
        } else {
            let moved = self.in_ + delta;
            (moved.max(0.0), (-moved).max(0.0))
        };
        let timing = Timing {
            in_,
            out: self.out.map(|o| (o + delta).max(in_)),
            ..self.clone()
        };
        (timing, cut)
    }

    /// Whether the layer shows at time `t`: `in <= t < out`.
    pub fn is_visible(&self, t: f64, project_end: f64) -> bool {
        self.in_ <= t && t < self.out_at(project_end)
    }

    /// `min(1, (t - in) / fade_in, (out - t) / fade_out)`, clamped to `[0, 1]`.
    /// A fade of 0 means no fade.
    pub fn fade_factor(&self, t: f64, project_end: f64) -> f64 {
        let mut f: f64 = 1.0;
        if self.fade_in > 0.0 {
            f = f.min((t - self.in_) / self.fade_in);
        }
        if self.fade_out > 0.0 {
            f = f.min((self.out_at(project_end) - t) / self.fade_out);
        }
        f.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_times() {
        assert_eq!(frame_time(0, 30), 0.0);
        assert_eq!(frame_time(30, 30), 1.0);
        assert_eq!(frame_time(3, 30), 0.1);
        assert_eq!(frame_time(90, 60), 1.5);
    }

    #[test]
    fn frame_counts() {
        assert_eq!(frame_count(0.0, 30), 0);
        assert_eq!(frame_count(2.0, 30), 60);
        assert_eq!(frame_count(2.01, 30), 61);
        // 0.1 * 30 is 3.0000000000000004 in f64; still 3 frames.
        assert_eq!(frame_count(0.1, 30), 3);
        assert_eq!(frame_count(1.0 / 30.0, 30), 1);
        assert_eq!(frame_count(-1.0, 30), 0);
        assert_eq!(frame_count(240.5, 60), 14430);
    }

    #[test]
    fn frame_at_inverts_frame_time() {
        for fps in [24, 30, 60] {
            for n in [0, 1, 7, 29, 30, 1799, 14430] {
                assert_eq!(frame_at(frame_time(n, fps), fps), n);
            }
        }
        assert_eq!(frame_at(0.05, 30), 1);
        assert_eq!(frame_at(-3.0, 30), 0);
    }

    fn timing(in_: f64, out: Option<f64>) -> Timing {
        Timing {
            in_,
            out,
            ..Timing::default()
        }
    }

    #[test]
    fn visibility_boundaries() {
        let t = timing(1.0, Some(2.0));
        assert!(!t.is_visible(frame_time(29, 30), 10.0));
        assert!(t.is_visible(frame_time(30, 30), 10.0), "in is inclusive");
        assert!(t.is_visible(frame_time(59, 30), 10.0));
        assert!(!t.is_visible(frame_time(60, 30), 10.0), "out is exclusive");
    }

    #[test]
    fn null_out_means_project_end() {
        let whole = timing(0.0, None);
        assert!(whole.is_visible(0.0, 10.0));
        assert!(whole.is_visible(frame_time(299, 30), 10.0));
        assert!(!whole.is_visible(10.0, 10.0));
        assert_eq!(whole.out_at(4.0), 4.0);
    }

    #[test]
    fn fade_factor() {
        let t = Timing {
            in_: 1.0,
            out: Some(5.0),
            fade_in: 1.0,
            fade_out: 2.0,
        };
        assert_eq!(t.fade_factor(0.5, 10.0), 0.0);
        assert_eq!(t.fade_factor(1.0, 10.0), 0.0);
        assert_eq!(t.fade_factor(1.5, 10.0), 0.5);
        assert_eq!(t.fade_factor(2.5, 10.0), 1.0);
        assert_eq!(t.fade_factor(4.0, 10.0), 0.5);
        assert_eq!(t.fade_factor(6.0, 10.0), 0.0);

        let none = timing(1.0, None);
        assert_eq!(none.fade_factor(1.0, 10.0), 1.0, "a fade of 0 is no fade");
        assert_eq!(none.fade_factor(9.99, 10.0), 1.0);

        // Fade out against the project end when out is null.
        let to_end = Timing {
            fade_out: 2.0,
            ..timing(0.0, None)
        };
        assert_eq!(to_end.fade_factor(9.0, 10.0), 0.5);
    }

    #[test]
    fn overlapping_fades_take_the_minimum() {
        let t = Timing {
            in_: 0.0,
            out: Some(1.0),
            fade_in: 1.0,
            fade_out: 1.0,
        };
        assert_eq!(t.fade_factor(0.25, 10.0), 0.25);
        assert_eq!(t.fade_factor(0.75, 10.0), 0.25);
    }
}
