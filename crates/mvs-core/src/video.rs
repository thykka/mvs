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
