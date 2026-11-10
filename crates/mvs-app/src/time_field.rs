//! Time fields (`features/layer-list-inspector.md` → Time fields): layer
//! timing shown and typed as `bar:beat.ff`, stored in seconds.
//!
//! Everything here works in whole frames: a stored time shows as the frame it
//! falls in (rounding down), and every edit lands on a frame time.

use mvs_core::project::Project;
use mvs_core::time::{Timing, frame_at, frame_time};

/// Products like `0.1 * 30` land a hair off an integer; values within this
/// distance count as the integer.
const EPS: f64 = 1e-9;

/// Whether a field is a position (in, out) or a duration (fades).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 1-based like the transport: no bar 0, `-1:4` precedes `1:1`.
    Position,
    /// 0-based: `0:0.00` is nothing, `0:2.00` two beats.
    Duration,
}

/// The beat grid a field counts on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub fps: u32,
    /// Seconds per beat.
    pub beat_len: f64,
    pub beats_per_bar: u32,
    /// Project time of beat 0, for positions. Durations count from 0.
    pub first_beat: f64,
}

impl Grid {
    pub fn of(project: &Project) -> Self {
        Self {
            fps: project.output.fps.max(1),
            beat_len: 60.0 / project.tempo.bpm,
            beats_per_bar: project.tempo.beats_per_bar.max(1),
            first_beat: project.time_at_beat(0.0),
        }
    }

    fn fps(&self) -> f64 {
        f64::from(self.fps)
    }

    fn per_bar(&self) -> i64 {
        i64::from(self.beats_per_bar)
    }

    fn origin(&self, kind: Kind) -> f64 {
        match kind {
            Kind::Position => self.first_beat,
            Kind::Duration => 0.0,
        }
    }

    /// The first frame at or after beat `b` (may be negative).
    fn beat_frame(&self, kind: Kind, b: i64) -> i64 {
        let t = self.origin(kind) + b as f64 * self.beat_len;
        (t * self.fps() - EPS).ceil() as i64
    }

    /// The beat a frame falls in, and the whole frames since that beat's
    /// first frame.
    fn split(&self, kind: Kind, n: i64) -> (i64, i64) {
        let t = n as f64 / self.fps();
        let mut b = ((t - self.origin(kind)) / self.beat_len + EPS).floor() as i64;
        // Float error at a beat boundary: settle on the beat whose first
        // frame is at or before `n`.
        while self.beat_frame(kind, b) > n {
            b -= 1;
        }
        while self.beat_frame(kind, b + 1) <= n {
            b += 1;
        }
        (b, n - self.beat_frame(kind, b))
    }

    /// Frame `ff` of beat `b`, kept within that beat.
    fn join(&self, kind: Kind, b: i64, ff: i64) -> i64 {
        let start = self.beat_frame(kind, b);
        let last = (self.beat_frame(kind, b + 1) - 1).max(start);
        (start + ff.max(0)).min(last)
    }

    /// The label of beat `b`: `bar:beat`.
    fn bar_beat(&self, kind: Kind, b: i64) -> String {
        let per_bar = self.per_bar();
        let (bar, beat) = (b.div_euclid(per_bar), b.rem_euclid(per_bar));
        match kind {
            Kind::Position => {
                let bar = if bar >= 0 { bar + 1 } else { bar };
                format!("{bar}:{}", beat + 1)
            }
            Kind::Duration => format!("{bar}:{beat}"),
        }
    }
}

/// The frame a stored time falls in, rounding down.
pub fn frame_of(t: f64, fps: u32) -> i64 {
    frame_at(t, fps) as i64
}

/// The stored time of frame `n`, never before 0.
pub fn time_of(n: i64, fps: u32) -> f64 {
    frame_time(n.max(0) as u64, fps)
}

/// `bar:beat.ff` for a stored time in seconds.
pub fn format(t: f64, kind: Kind, grid: &Grid) -> String {
    let (b, ff) = grid.split(kind, frame_of(t, grid.fps));
    format!("{}.{ff:02}", grid.bar_beat(kind, b))
}

/// The frame of a typed value, or why it isn't one:
/// - an integer is bars (`5`: bar 5 beat 1, or 5 bars)
/// - `bar:beat` or `bar:beat.frames` (`5:3`, `5:3.7`)
/// - digits with only a period are seconds (`83.25`), snapped to the
///   nearest frame
///
/// Bars and beats land on the first frame at or after the beat, so the field
/// then shows what was typed.
pub fn parse(text: &str, kind: Kind, grid: &Grid) -> Result<i64, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("type a time".into());
    }
    let int = |s: &str| {
        s.parse::<i64>()
            .map_err(|_| format!("`{s}` isn't a whole number"))
    };
    if !text.contains(':') {
        if text.contains('.') {
            let secs: f64 = text
                .parse()
                .map_err(|_| format!("`{text}` isn't a number of seconds"))?;
            if !secs.is_finite() {
                return Err(format!("`{text}` isn't a number of seconds"));
            }
            return Ok((secs * grid.fps()).round() as i64);
        }
        let b = beat_index(kind, int(text)?, None, grid)?;
        return Ok(grid.beat_frame(kind, b));
    }
    let (bar, rest) = text.split_once(':').unwrap_or((text, ""));
    let (beat, frames) = match rest.split_once('.') {
        Some((beat, frames)) => (beat, Some(frames)),
        None => (rest, None),
    };
    let b = beat_index(kind, int(bar)?, Some(int(beat)?), grid)?;
    let ff = match frames {
        Some(f) => {
            let ff = int(f)?;
            if ff < 0 {
                return Err("frames can't be negative".into());
            }
            ff
        }
        None => 0,
    };
    Ok(grid.beat_frame(kind, b) + ff)
}

/// The beat index of a typed bar and beat (the bar's first beat without
/// one).
fn beat_index(kind: Kind, bar: i64, beat: Option<i64>, grid: &Grid) -> Result<i64, String> {
    let per_bar = grid.per_bar();
    match kind {
        Kind::Position => {
            if bar == 0 {
                return Err("there's no bar 0: bar -1 comes before bar 1".into());
            }
            let beat = beat.unwrap_or(1);
            if beat < 1 {
                return Err("beats count from 1".into());
            }
            let bar = if bar > 0 { bar - 1 } else { bar };
            Ok(bar * per_bar + beat - 1)
        }
        Kind::Duration => {
            let beat = beat.unwrap_or(0);
            if bar < 0 || beat < 0 {
                return Err("a duration can't be negative".into());
            }
            Ok(bar * per_bar + beat)
        }
    }
}

/// How far one drag step moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Frame,
    Beat,
    Bar,
}

/// The frame `steps` steps away from frame `n`, keeping its offset from the
/// beat (`5:3.7` → `5:4.7`). A frame step ignores the grid.
pub fn step(n: i64, steps: i64, by: Step, kind: Kind, grid: &Grid) -> i64 {
    let beats = match by {
        Step::Frame => return n + steps,
        Step::Beat => steps,
        Step::Bar => steps * grid.per_bar(),
    };
    let (b, ff) = grid.split(kind, n);
    grid.join(kind, b + beats, ff)
}

/// One of a layer's timing values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    In,
    Out,
    FadeIn,
    FadeOut,
}

impl Field {
    pub const ALL: [Field; 4] = [Field::In, Field::Out, Field::FadeIn, Field::FadeOut];

    pub fn kind(self) -> Kind {
        match self {
            Field::In | Field::Out => Kind::Position,
            Field::FadeIn | Field::FadeOut => Kind::Duration,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Field::In => "In",
            Field::Out => "Out",
            Field::FadeIn => "Fade in",
            Field::FadeOut => "Fade out",
        }
    }

    /// The parameter path, for widget IDs.
    pub fn path(self) -> &'static str {
        match self {
            Field::In => "timing.in",
            Field::Out => "timing.out",
            Field::FadeIn => "timing.fade_in",
            Field::FadeOut => "timing.fade_out",
        }
    }

    /// The stored value; `None` only for a null out.
    pub fn get(self, t: &Timing) -> Option<f64> {
        match self {
            Field::In => Some(t.in_),
            Field::Out => t.out,
            Field::FadeIn => Some(t.fade_in),
            Field::FadeOut => Some(t.fade_out),
        }
    }

    /// The timing with this value set to frame `n` (`None` clears out),
    /// kept valid: nothing before 0, in not after out, out not before in.
    pub fn set(self, t: &Timing, n: Option<i64>, fps: u32) -> Timing {
        let v = n.map(|n| time_of(n, fps));
        let mut t = t.clone();
        match self {
            Field::In => t.in_ = v.unwrap_or(0.0).min(t.out.unwrap_or(f64::INFINITY)),
            Field::Out => t.out = v.map(|v| v.max(t.in_)),
            Field::FadeIn => t.fade_in = v.unwrap_or(0.0),
            Field::FadeOut => t.fade_out = v.unwrap_or(0.0),
        }
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 120 BPM at 30 fps from 0: 15 frames a beat.
    fn even() -> Grid {
        Grid {
            fps: 30,
            beat_len: 0.5,
            beats_per_bar: 4,
            first_beat: 0.0,
        }
    }

    /// 128 BPM at 30 fps: ≈ 14.06 frames a beat.
    fn odd() -> Grid {
        Grid {
            beat_len: 60.0 / 128.0,
            ..even()
        }
    }

    fn with_head(head: f64) -> Grid {
        Grid {
            first_beat: head,
            ..even()
        }
    }

    use Kind::{Duration, Position};

    #[test]
    fn positions_format_one_based() {
        let g = even();
        assert_eq!(format(0.0, Position, &g), "1:1.00");
        assert_eq!(format(frame_time(7, 30), Position, &g), "1:1.07");
        assert_eq!(format(0.5, Position, &g), "1:2.00");
        assert_eq!(format(2.0, Position, &g), "2:1.00");
        // Bar 5 beat 3 frame 7: beat 18, frame 18 * 15 + 7.
        assert_eq!(format(frame_time(277, 30), Position, &g), "5:3.07");
    }

    #[test]
    fn positions_before_the_first_beat_skip_bar_zero() {
        let g = with_head(2.0);
        assert_eq!(format(0.0, Position, &g), "-1:1.00");
        assert_eq!(format(1.5, Position, &g), "-1:4.00");
        assert_eq!(format(frame_time(59, 30), Position, &g), "-1:4.14");
        assert_eq!(format(2.0, Position, &g), "1:1.00");
        assert_eq!(parse("-1:4", Position, &g), Ok(45));
        assert_eq!(parse("-1", Position, &g), Ok(0));
        assert!(parse("0", Position, &g).is_err());
        assert!(parse("0:1", Position, &g).is_err());
    }

    #[test]
    fn durations_format_zero_based() {
        let g = even();
        assert_eq!(format(0.0, Duration, &g), "0:0.00");
        assert_eq!(format(1.0, Duration, &g), "0:2.00");
        assert_eq!(format(2.5, Duration, &g), "1:1.00");
        assert_eq!(format(frame_time(3, 30), Duration, &g), "0:0.03");
        // The tempo's origin doesn't move durations.
        assert_eq!(format(1.0, Duration, &with_head(0.3)), "0:2.00");
    }

    #[test]
    fn typed_values_land_on_their_frames() {
        let g = even();
        assert_eq!(parse("5", Position, &g), Ok(4 * 60));
        assert_eq!(parse("5:3", Position, &g), Ok(4 * 60 + 30));
        assert_eq!(parse("5:3.7", Position, &g), Ok(4 * 60 + 37));
        assert_eq!(parse(" 83.25 ", Position, &g), Ok(2498)); // 2497.5 rounds up
        assert_eq!(parse("83.2", Position, &g), Ok(2496));
        assert_eq!(parse("5", Duration, &g), Ok(5 * 60));
        assert_eq!(parse("0:2", Duration, &g), Ok(30));
        assert_eq!(parse("0:2.5", Duration, &g), Ok(35));
        assert_eq!(parse("1.5", Duration, &g), Ok(45));
    }

    #[test]
    fn typed_values_show_as_typed() {
        for g in [even(), odd(), with_head(0.37)] {
            for text in ["5:3.07", "1:1.00", "17:4.13", "2:2.00"] {
                let n = parse(text, Position, &g).unwrap();
                assert_eq!(format(time_of(n, 30), Position, &g), text, "{g:?}");
            }
            for text in ["0:0.00", "0:2.00", "3:1.05"] {
                let n = parse(text, Duration, &g).unwrap();
                assert_eq!(format(time_of(n, 30), Duration, &g), text, "{g:?}");
            }
        }
    }

    #[test]
    fn bad_input_is_refused() {
        let g = even();
        for text in [
            "", "abc", "5:", "5:x", "1:0", "5:3.-1", "1:2:3", "inf.", "5:3.5.1",
        ] {
            assert!(parse(text, Position, &g).is_err(), "{text:?}");
        }
        for text in ["-1", "-1:0", "0:-1"] {
            assert!(parse(text, Duration, &g).is_err(), "{text:?}");
        }
    }

    #[test]
    fn fractional_frames_per_beat() {
        let g = odd();
        // Beat 1 starts at frame 14.06: frame 14 is the end of beat 0.
        assert_eq!(format(frame_time(14, 30), Position, &g), "1:1.14");
        assert_eq!(format(frame_time(15, 30), Position, &g), "1:2.00");
        // Beat 2 starts at 28.125: frame 28 is beat 1's 13th.
        assert_eq!(format(frame_time(28, 30), Position, &g), "1:2.13");
        assert_eq!(format(frame_time(29, 30), Position, &g), "1:3.00");
        assert_eq!(parse("1:2", Position, &g), Ok(15));
        assert_eq!(parse("1:3", Position, &g), Ok(29));
    }

    #[test]
    fn between_frames_rounds_down() {
        let g = even();
        assert_eq!(format(0.49, Position, &g), "1:1.14");
        assert_eq!(format(0.5 - 1e-12, Position, &g), "1:2.00");
        assert_eq!(frame_of(0.49, 30), 14);
    }

    #[test]
    fn drag_steps_keep_the_offset() {
        let g = even();
        let n = parse("5:3.7", Position, &g).unwrap();
        let shown = |n| format(time_of(n, 30), Position, &g);
        assert_eq!(shown(step(n, 1, Step::Beat, Position, &g)), "5:4.07");
        assert_eq!(shown(step(n, 2, Step::Beat, Position, &g)), "6:1.07");
        assert_eq!(shown(step(n, -1, Step::Bar, Position, &g)), "4:3.07");
        assert_eq!(shown(step(n, 1, Step::Frame, Position, &g)), "5:3.08");
        assert_eq!(shown(step(n, -8, Step::Frame, Position, &g)), "5:2.14");
    }

    #[test]
    fn drag_steps_stay_inside_short_beats() {
        let g = odd();
        // Beat 0 has 15 frames (0..=14), beat 1 only 14 (15..=28).
        let n = 14;
        assert_eq!(step(n, 1, Step::Beat, Position, &g), 28);
        assert_eq!(format(time_of(28, 30), Position, &g), "1:2.13");
    }

    #[test]
    fn stored_times_are_frame_times() {
        assert_eq!(time_of(45, 30), 1.5);
        assert_eq!(time_of(-3, 30), 0.0);
    }

    #[test]
    fn grid_from_a_project() {
        let mut p = Project::default();
        p.tempo.bpm = 128.0;
        p.tempo.first_beat = 0.25;
        p.padding.head = 1.0;
        p.output.fps = 60;
        let g = Grid::of(&p);
        assert_eq!(g.fps, 60);
        assert_eq!(g.first_beat, 1.25);
        assert!((g.beat_len - 60.0 / 128.0).abs() < 1e-12);
        assert_eq!(format(1.25, Position, &g), "1:1.00");
    }

    #[test]
    fn set_keeps_timing_valid() {
        let t = Timing {
            in_: 1.0,
            out: Some(2.0),
            ..Timing::default()
        };
        assert_eq!(Field::In.set(&t, Some(90), 30).in_, 2.0, "in stops at out");
        assert_eq!(
            Field::Out.set(&t, Some(3), 30).out,
            Some(1.0),
            "out stops at in"
        );
        assert_eq!(Field::Out.set(&t, None, 30).out, None);
        assert_eq!(Field::In.set(&t, Some(-5), 30).in_, 0.0);
        assert_eq!(Field::FadeIn.set(&t, Some(15), 30).fade_in, 0.5);
        assert_eq!(Field::FadeOut.set(&t, Some(-1), 30).fade_out, 0.0);
        let open = Timing::default();
        assert_eq!(Field::In.set(&open, Some(300), 30).in_, 10.0);
    }
}
