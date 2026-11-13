//! Video clip math (`features/video-layer.md`): which source time a project
//! time shows, which source frame that is, and the clamping that keeps a
//! clip inside its source.
//!
//! Source times are seconds from the source's first frame. The source's
//! duration is probed at runtime and not saved, so the app clamps with these
//! functions before it sends a command.

use crate::project::VideoContent;
use crate::time::Timing;

/// Source times closer than this to a frame's timestamp count as at it, so
/// a product like `0.1 * 30` doesn't land one frame early.
const PTS_EPS: f64 = 1e-6;

/// The source time a clip shows at project time `t`:
/// `source_in + (t - in)`.
pub fn source_time(video: &VideoContent, timing: &Timing, t: f64) -> f64 {
    video.source_in + (t - timing.in_)
}

/// The frame shown at source time `t`: the latest frame whose timestamp is
/// at or before `t`, and the first frame before it. `pts` is sorted, in
/// seconds from the first frame. `None` without frames.
pub fn frame_index(pts: &[f64], t: f64) -> Option<usize> {
    if pts.is_empty() {
        return None;
    }
    let after = pts.partition_point(|&p| p <= t + PTS_EPS);
    Some(after.saturating_sub(1))
}

/// The latest `out` a clip can have: where its source ends.
pub fn max_out(timing: &Timing, source_in: f64, duration: f64) -> f64 {
    timing.in_ + (duration - source_in).max(0.0)
}

/// Keeps a clip inside a source of `duration` seconds: `source_in` in
/// `[0, duration)`, and `out` set (a `None` becomes the source end), at
/// least `in` and at most the source end. Fades are left alone.
pub fn clamp(timing: &Timing, source_in: f64, duration: f64) -> (Timing, f64) {
    let duration = duration.max(0.0);
    // Just short of the end, so at least the last frame shows.
    let last = (duration - PTS_EPS).max(0.0);
    let source_in = source_in.clamp(0.0, last);
    let end = max_out(timing, source_in, duration);
    let out = timing.out.unwrap_or(end).clamp(timing.in_, end);
    let timing = Timing {
        out: Some(out),
        ..timing.clone()
    };
    (timing, source_in)
}

/// Replace…: a clip after its file changes to one of `duration` seconds.
/// When `source_in` is at or past the new end it restarts at 0; then `out`
/// is clamped to the new end.
pub fn replaced(timing: &Timing, source_in: f64, duration: f64) -> (Timing, f64) {
    let source_in = if source_in >= duration {
        0.0
    } else {
        source_in
    };
    clamp(timing, source_in, duration)
}

/// A clip with its in point trimmed to `in_`, keeping the picture where it
/// is in time: `source_in` moves by as much as `in`. `in` stops at the
/// source start, at 0 and at `out`. `timing` and `source_in` are the clip's
/// before the trim.
pub fn trim_in(timing: &Timing, source_in: f64, in_: f64) -> (Timing, f64) {
    let source_start = timing.in_ - source_in.max(0.0);
    let out = timing.out.unwrap_or(f64::INFINITY);
    let in_ = in_.max(source_start).max(0.0).min(out);
    let source_in = (source_in + (in_ - timing.in_)).max(0.0);
    let timing = Timing {
        in_,
        ..timing.clone()
    };
    (timing, source_in)
}

/// The two halves of a clip split at project time `t`: the original's
/// timing (`in…t`, no fade-out) and the copy's timing (`t…out`, no fade-in)
/// with its `source_in`. `None` unless `t` is at least one frame from both
/// edges, or when the clip has no out.
pub fn split(timing: &Timing, source_in: f64, t: f64, fps: u32) -> Option<(Timing, Timing, f64)> {
    let out = timing.out?;
    let frame = 1.0 / f64::from(fps.max(1));
    // Frame times are products like `n / fps`: allow for their rounding.
    let eps = 1e-9;
    if t < timing.in_ + frame - eps || t > out - frame + eps {
        return None;
    }
    let first = Timing {
        out: Some(t),
        fade_out: 0.0,
        ..timing.clone()
    };
    let second = Timing {
        in_: t,
        fade_in: 0.0,
        ..timing.clone()
    };
    Some((first, second, source_in + (t - timing.in_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(in_: f64, out: Option<f64>) -> Timing {
        Timing {
            in_,
            out,
            ..Timing::default()
        }
    }

    #[test]
    fn source_time_follows_the_layer() {
        let v = VideoContent {
            source_in: 2.0,
            ..VideoContent::default()
        };
        let t = timing(10.0, Some(20.0));
        assert_eq!(source_time(&v, &t, 10.0), 2.0);
        assert_eq!(source_time(&v, &t, 12.5), 4.5);
    }

    #[test]
    fn frame_lookup_takes_the_latest_frame_at_or_before() {
        let pts = [0.0, 0.04, 0.08, 0.12];
        assert_eq!(frame_index(&pts, 0.0), Some(0));
        assert_eq!(frame_index(&pts, 0.039), Some(0));
        assert_eq!(frame_index(&pts, 0.04), Some(1));
        assert_eq!(frame_index(&pts, 0.1), Some(2));
        assert_eq!(frame_index(&pts, 99.0), Some(3));
        assert_eq!(frame_index(&pts, -1.0), Some(0), "before the first frame");
        assert_eq!(frame_index(&[], 1.0), None);
        // 3 * (1 / 30) is a hair below 0.1: still frame 3.
        let thirty: Vec<f64> = (0..10).map(|i| f64::from(i) * 0.1 / 3.0).collect();
        assert_eq!(frame_index(&thirty, 0.1), Some(3));
    }

    #[test]
    fn frame_lookup_with_a_variable_frame_rate() {
        // Uneven gaps, as in a game capture.
        let pts = [0.0, 0.016, 0.05, 0.051, 0.2];
        assert_eq!(frame_index(&pts, 0.03), Some(1));
        assert_eq!(frame_index(&pts, 0.0505), Some(2));
        assert_eq!(frame_index(&pts, 0.1), Some(3));
        assert_eq!(frame_index(&pts, 0.2), Some(4));
    }

    #[test]
    fn clamping_keeps_the_clip_inside_its_source() {
        // A 10 s source shown from 3 s in, at 5 s: it ends at 12 s.
        let (t, s) = clamp(&timing(5.0, Some(30.0)), 3.0, 10.0);
        assert_eq!((t.out, s), (Some(12.0), 3.0));
        // `None` becomes the source end.
        let (t, _) = clamp(&timing(5.0, None), 0.0, 10.0);
        assert_eq!(t.out, Some(15.0));
        // A shorter range stays.
        let (t, _) = clamp(&timing(5.0, Some(6.0)), 0.0, 10.0);
        assert_eq!(t.out, Some(6.0));
        // source_in stays in [0, duration).
        let (_, s) = clamp(&timing(0.0, None), -2.0, 10.0);
        assert_eq!(s, 0.0);
        let (t, s) = clamp(&timing(0.0, None), 50.0, 10.0);
        assert!(s < 10.0 && s > 9.99);
        assert!(t.out.unwrap() > 0.0, "the last frame still shows");
        // Fades are kept.
        let faded = Timing {
            fade_in: 1.0,
            fade_out: 2.0,
            ..timing(0.0, None)
        };
        let (t, _) = clamp(&faded, 0.0, 10.0);
        assert_eq!((t.fade_in, t.fade_out), (1.0, 2.0));
    }

    #[test]
    fn trimming_the_in_point_keeps_the_picture() {
        // A clip at 4…10 s showing its source from 1 s.
        let t = timing(4.0, Some(10.0));
        let (n, s) = trim_in(&t, 1.0, 6.0);
        assert_eq!((n.in_, n.out, s), (6.0, Some(10.0), 3.0));
        // The source time at any project time inside both is unchanged.
        let v = |s| VideoContent {
            source_in: s,
            ..VideoContent::default()
        };
        assert_eq!(source_time(&v(1.0), &t, 7.5), source_time(&v(s), &n, 7.5));
        // Left: stops at the source start.
        let (n, s) = trim_in(&t, 1.0, 0.5);
        assert_eq!((n.in_, s), (3.0, 0.0));
        // And at 0, before the source start.
        let (n, s) = trim_in(&timing(1.0, Some(5.0)), 3.0, 0.0);
        assert_eq!((n.in_, s), (0.0, 2.0));
        // Right: stops at out.
        let (n, s) = trim_in(&t, 1.0, 12.0);
        assert_eq!((n.in_, s), (10.0, 7.0));
        // Fades stay.
        let faded = Timing {
            fade_in: 0.5,
            ..t.clone()
        };
        assert_eq!(trim_in(&faded, 1.0, 6.0).0.fade_in, 0.5);
    }

    #[test]
    fn splitting_a_clip() {
        let t = Timing {
            fade_in: 1.0,
            fade_out: 2.0,
            ..timing(2.0, Some(8.0))
        };
        let (a, b, s) = split(&t, 0.5, 5.0, 10).unwrap();
        assert_eq!(
            a,
            Timing {
                in_: 2.0,
                out: Some(5.0),
                fade_in: 1.0,
                fade_out: 0.0
            }
        );
        assert_eq!(
            b,
            Timing {
                in_: 5.0,
                out: Some(8.0),
                fade_in: 0.0,
                fade_out: 2.0
            }
        );
        assert_eq!(s, 3.5);
        // At least one frame from either edge, with frame times' rounding.
        let fps = 30;
        let f = |n: u64| crate::time::frame_time(n, fps);
        let t = timing(f(60), Some(f(90)));
        assert!(split(&t, 0.0, f(60), fps).is_none());
        assert!(split(&t, 0.0, f(61), fps).is_some());
        assert!(split(&t, 0.0, f(89), fps).is_some());
        assert!(split(&t, 0.0, f(90), fps).is_none());
        assert!(split(&t, 0.0, f(30), fps).is_none());
        assert!(split(&t, 0.0, f(95), fps).is_none());
        // A one-frame clip can't split; nor one without an out.
        assert!(split(&timing(f(1), Some(f(2))), 0.0, f(1), fps).is_none());
        assert!(split(&timing(0.0, None), 0.0, 1.0, fps).is_none());
    }

    #[test]
    fn replacing_with_a_shorter_source() {
        // Out is clamped to the new end.
        let (t, s) = replaced(&timing(0.0, Some(10.0)), 2.0, 5.0);
        assert_eq!((t.out, s), (Some(3.0), 2.0));
        // source_in at or past the new end restarts at 0 first.
        let (t, s) = replaced(&timing(1.0, Some(10.0)), 6.0, 5.0);
        assert_eq!((t.out, s), (Some(6.0), 0.0));
        let (_, s) = replaced(&timing(1.0, Some(10.0)), 5.0, 5.0);
        assert_eq!(s, 0.0);
        // A longer source changes nothing.
        let (t, s) = replaced(&timing(1.0, Some(4.0)), 2.0, 60.0);
        assert_eq!((t.out, s), (Some(4.0), 2.0));
    }
}
