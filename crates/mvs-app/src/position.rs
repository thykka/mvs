//! The transport's position readouts and frame navigation
//! (`features/preview-playback.md` → Window layout, Keyboard shortcuts).

use mvs_core::project::Project;
use mvs_core::time::{frame_count, frame_time};

/// Beat values within this distance of an integer count as that integer, so
/// a frame landing exactly on a beat shows that beat.
const BEAT_EPS: f64 = 1e-9;

/// `bar:beat`, 1-based from the first beat: beat 0 is `1:1`. There is no bar
/// 0: the bar before bar 1 is bar -1, so the beat just before `1:1` is `-1:4`
/// (in 4/4), and beats within a negative bar still count up from 1.
pub fn bar_beat(beat: f64, beats_per_bar: u32) -> String {
    let per_bar = i64::from(beats_per_bar.max(1));
    let b = (beat + BEAT_EPS).floor() as i64;
    let bar = b.div_euclid(per_bar);
    let bar = if bar >= 0 { bar + 1 } else { bar };
    format!("{bar}:{}", b.rem_euclid(per_bar) + 1)
}

/// Shift-drag on the timeline strip moves this many frames per pixel, however
/// long the project is.
pub const FINE_FRAMES_PER_PX: f64 = 0.25;

/// The dragged playhead time after the pointer moves `dx` pixels. A plain
/// drag follows the pointer (`secs_per_px`); a fine drag moves at
/// [`FINE_FRAMES_PER_PX`]. Clamped to `0..=end`.
pub fn drag_time(t: f64, dx: f32, secs_per_px: f64, fine: bool, fps: u32, end: f64) -> f64 {
    let per_px = if fine {
        FINE_FRAMES_PER_PX / f64::from(fps.max(1))
    } else {
        secs_per_px
    };
    (t + f64::from(dx) * per_px).clamp(0.0, end.max(0.0))
}

/// `mm:ss.ff` for frame `n`, where `ff` is the frame within the second.
/// Minutes keep counting past 59.
pub fn timecode(n: u64, fps: u32) -> String {
    let fps = u64::from(fps.max(1));
    let secs = n / fps;
    format!("{:02}:{:02}.{:02}", secs / 60, secs % 60, n % fps)
}

/// The first frame at or after project time `t`.
fn frame_at_or_after(t: f64, fps: u32) -> u64 {
    frame_count(t, fps)
}

/// The frame `Shift+→` (`forward`) or `Shift+←` moves to from `frame`: the
/// first frame at or after the next (or previous) beat that is a different
/// frame. Clamped to `0..=last_frame`.
pub fn beat_step(project: &Project, frame: u64, forward: bool, last_frame: u64) -> u64 {
    let fps = project.output.fps;
    let beat = project.beat_at(frame_time(frame, fps));
    let frame_of = |k: f64| frame_at_or_after(project.time_at_beat(k), fps);
    // Beats can be closer together than frames; a few tries find the next
    // beat that lands on another frame.
    if forward {
        let mut k = (beat + BEAT_EPS).floor() + 1.0;
        for _ in 0..64 {
            let f = frame_of(k);
            if f > frame {
                return f.min(last_frame);
            }
            k += 1.0;
        }
        (frame + 1).min(last_frame)
    } else {
        let mut k = (beat - BEAT_EPS).ceil() - 1.0;
        for _ in 0..64 {
            let f = frame_of(k);
            if f < frame {
                return f;
            }
            if f == 0 {
                return 0;
            }
            k -= 1.0;
        }
        frame.saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_beat_is_one_based_from_the_first_beat() {
        assert_eq!(bar_beat(0.0, 4), "1:1");
        assert_eq!(bar_beat(0.99, 4), "1:1");
        assert_eq!(bar_beat(1.0, 4), "1:2");
        assert_eq!(bar_beat(3.5, 4), "1:4");
        assert_eq!(bar_beat(4.0, 4), "2:1");
        assert_eq!(bar_beat(66.0, 4), "17:3");
        assert_eq!(bar_beat(7.0, 3), "3:2");
    }

    #[test]
    fn bar_beat_before_the_first_beat_skips_bar_zero() {
        assert_eq!(bar_beat(-0.25, 4), "-1:4");
        assert_eq!(bar_beat(-1.0, 4), "-1:4");
        assert_eq!(bar_beat(-1.5, 4), "-1:3");
        assert_eq!(bar_beat(-4.0, 4), "-1:1");
        assert_eq!(bar_beat(-4.5, 4), "-2:4");
        assert_eq!(bar_beat(-8.0, 4), "-2:1");
        assert_eq!(bar_beat(-1.0, 3), "-1:3");
    }

    #[test]
    fn plain_drag_follows_the_pointer() {
        assert_eq!(drag_time(10.0, 4.0, 0.5, false, 30, 100.0), 12.0);
        assert_eq!(drag_time(10.0, -40.0, 0.5, false, 30, 100.0), 0.0);
        assert_eq!(drag_time(99.0, 40.0, 0.5, false, 30, 100.0), 100.0);
    }

    #[test]
    fn fine_drag_moves_a_frame_every_four_pixels() {
        // Independent of the project length (`secs_per_px`).
        let t = drag_time(10.0, 4.0, 3.75, true, 30, 6000.0);
        assert!((t - (10.0 + 1.0 / 30.0)).abs() < 1e-12);
        let t = drag_time(10.0, -8.0, 3.75, true, 60, 6000.0);
        assert!((t - (10.0 - 2.0 / 60.0)).abs() < 1e-12);
    }

    #[test]
    fn bar_beat_tolerates_float_error_on_a_beat() {
        assert_eq!(bar_beat(4.0 - 1e-12, 4), "2:1");
    }

    #[test]
    fn bar_beat_with_a_zero_bar_length_does_not_panic() {
        assert_eq!(bar_beat(5.0, 0), "6:1");
    }

    #[test]
    fn timecode_counts_frames_within_the_second() {
        assert_eq!(timecode(0, 30), "00:00.00");
        assert_eq!(timecode(29, 30), "00:00.29");
        assert_eq!(timecode(30, 30), "00:01.00");
        assert_eq!(timecode(30 * 61 + 5, 30), "01:01.05");
        assert_eq!(timecode(60 * 60 * 80, 60), "80:00.00");
    }

    fn project(bpm: f64, first_beat: f64, fps: u32) -> Project {
        let mut p = Project::default();
        p.tempo.bpm = bpm;
        p.tempo.first_beat = first_beat;
        p.output.fps = fps;
        p
    }

    #[test]
    fn beat_steps_land_on_beat_frames() {
        // 120 BPM at 30 fps: a beat every 15 frames.
        let p = project(120.0, 0.0, 30);
        assert_eq!(beat_step(&p, 0, true, 1000), 15);
        assert_eq!(beat_step(&p, 7, true, 1000), 15);
        assert_eq!(beat_step(&p, 15, true, 1000), 30);
        assert_eq!(beat_step(&p, 15, false, 1000), 0);
        assert_eq!(beat_step(&p, 16, false, 1000), 15);
        assert_eq!(beat_step(&p, 0, false, 1000), 0);
        assert_eq!(beat_step(&p, 995, true, 1000), 1000);
    }

    #[test]
    fn beat_steps_between_frames_round_up() {
        // Beats at 0.1 + k/2 s, at 30 fps: frames 3, 18, 33, ...
        let p = project(120.0, 0.1, 30);
        assert_eq!(beat_step(&p, 0, true, 1000), 3);
        assert_eq!(beat_step(&p, 3, true, 1000), 18);
        assert_eq!(beat_step(&p, 18, false, 1000), 3);
        // Between beats, back goes to the beat just passed.
        assert_eq!(beat_step(&p, 10, false, 1000), 3);
        assert_eq!(beat_step(&p, 3, false, 1000), 0);
    }

    #[test]
    fn beat_steps_respect_head_padding() {
        let mut p = project(120.0, 0.0, 30);
        p.padding.head = 1.0;
        // Beats continue backwards into the padding: beat -1 is at 0.5 s.
        assert_eq!(beat_step(&p, 0, true, 1000), 15);
        assert_eq!(beat_step(&p, 15, true, 1000), 30);
        assert_eq!(beat_step(&p, 30, true, 1000), 45);
    }

    #[test]
    fn beats_closer_than_frames_still_move() {
        let p = project(3000.0, 0.0, 10);
        assert_eq!(beat_step(&p, 4, true, 1000), 5);
        assert_eq!(beat_step(&p, 4, false, 1000), 3);
    }
}
