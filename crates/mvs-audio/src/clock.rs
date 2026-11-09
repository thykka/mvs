//! Clock math: sample frames ↔ project time, with padding and output latency.
//!
//! Positions are counted in **source frames** (frames at the decoded file's
//! sample rate) on the project timeline, so frame 0 is project time 0, the
//! start of the head padding. Audio sample `i` sits at timeline frame
//! `head_frames + i`.

/// Seconds for a frame count at `rate`.
pub fn frames_to_secs(frames: f64, rate: u32) -> f64 {
    frames / f64::from(rate)
}

/// The timeline frame at project time `t` (rounded to the nearest frame).
pub fn secs_to_frames(t: f64, rate: u32) -> i64 {
    (t * f64::from(rate)).round() as i64
}

/// The source position reached after emitting `emitted` device frames from
/// `start`, when the device runs at `device_rate` and the source at
/// `source_rate`. Exact rational math, so the position can't drift from the
/// number of frames the device actually played, however long it runs.
pub fn run_position(start: i64, emitted: u64, source_rate: u32, device_rate: u32) -> f64 {
    let num = u128::from(emitted) * u128::from(source_rate);
    let den = u128::from(device_rate);
    let whole = (num / den) as f64;
    let frac = (num % den) as f64 / den as f64;
    start as f64 + whole + frac
}

/// Project time being heard: `position - lag`, where `position` is the next
/// source frame to be written and `lag` is the time until it's heard. Never
/// earlier than `floor`, the time playback last started or jumped from, so
/// starting or seeking never shows the playhead running backwards while the
/// device drains audio written before the jump.
pub fn audible_time(position: f64, source_rate: u32, lag: f64, floor: f64) -> f64 {
    (frames_to_secs(position, source_rate) - lag).max(floor)
}

/// Converts seconds to device frames, rounded, at least 1.
pub fn secs_to_device_frames(secs: f64, device_rate: u32) -> u32 {
    ((secs * f64::from(device_rate)).round() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_seconds() {
        assert_eq!(frames_to_secs(48_000.0, 48_000), 1.0);
        assert_eq!(frames_to_secs(22_050.0, 44_100), 0.5);
        assert_eq!(secs_to_frames(1.5, 44_100), 66_150);
        assert_eq!(secs_to_frames(0.0, 44_100), 0);
        // Head padding of 2 s at 48 kHz: audio sample 0 is timeline frame 96000.
        assert_eq!(secs_to_frames(2.0, 48_000), 96_000);
    }

    #[test]
    fn run_position_is_exact_over_long_runs() {
        // 10 minutes of a 48 kHz device playing a 44.1 kHz file.
        let emitted = 48_000 * 600;
        assert_eq!(run_position(0, emitted, 44_100, 48_000), 44_100.0 * 600.0);
        // 2 hours, offset start.
        let emitted = 48_000 * 7200;
        assert_eq!(
            run_position(1000, emitted, 44_100, 48_000),
            1000.0 + 44_100.0 * 7200.0
        );
        // Fractional positions in between.
        assert_eq!(run_position(0, 1, 44_100, 48_000), 44_100.0 / 48_000.0);
        assert_eq!(run_position(10, 480, 48_000, 48_000), 490.0);
    }

    #[test]
    fn audible_time_subtracts_lag_and_respects_floor() {
        // 1 s written, 20 ms of output latency.
        let t = audible_time(48_000.0, 48_000, 0.02, 0.0);
        assert!((t - 0.98).abs() < 1e-12);
        // Just after a seek to 5 s, the device still drains older audio.
        assert_eq!(audible_time(5.0 * 48_000.0 + 10.0, 48_000, 0.02, 5.0), 5.0);
        // Latency at the very start never makes the clock negative.
        assert_eq!(audible_time(100.0, 48_000, 0.02, 0.0), 0.0);
    }

    #[test]
    fn device_frame_durations() {
        assert_eq!(secs_to_device_frames(0.005, 48_000), 240);
        assert_eq!(secs_to_device_frames(0.060, 44_100), 2646);
        assert_eq!(secs_to_device_frames(0.0, 44_100), 1);
    }
}
