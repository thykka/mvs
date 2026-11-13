//! The timeline strip's math (`features/timeline-strip.md`): the visible
//! window of project time, zooming and panning it, the beat and bar grid with
//! its thinning, frame and beat snapping, and dragging a layer's in/out edges.
//! The widget itself is [`crate::strip`].
//!
//! x coordinates here are pixels from the strip's left edge.

use mvs_core::time::{Timing, frame_count, frame_time};

use crate::time_field::Grid;

/// Zoomed all the way in, a frame is this many pixels wide.
pub const MAX_PX_PER_FRAME: f64 = 16.0;
/// Gridlines closer than this are thinned out.
pub const MIN_LINE_GAP_PX: f64 = 6.0;
/// Bar labels closer than this are thinned out.
pub const MIN_LABEL_GAP_PX: f64 = 40.0;

/// Values within this distance of an integer count as that integer.
const EPS: f64 = 1e-9;

/// The window of project time the strip shows: the time at its left edge and
/// the seconds per pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub start: f64,
    pub secs_per_px: f64,
}

/// The finest zoom: [`MAX_PX_PER_FRAME`].
pub fn min_secs_per_px(fps: u32) -> f64 {
    1.0 / (MAX_PX_PER_FRAME * f64::from(fps.max(1)))
}

/// The coarsest zoom: the whole project fits `width`. Never finer than
/// [`min_secs_per_px`], so a project shorter than the strip doesn't stretch
/// past it.
pub fn max_secs_per_px(end: f64, width: f32, fps: u32) -> f64 {
    (end.max(0.0) / f64::from(width.max(1.0))).max(min_secs_per_px(fps))
}

impl View {
    /// Zoomed out: the whole project fits `width`.
    pub fn fit(end: f64, width: f32, fps: u32) -> Self {
        Self {
            start: 0.0,
            secs_per_px: max_secs_per_px(end, width, fps),
        }
    }

    pub fn x_of(&self, t: f64) -> f32 {
        ((t - self.start) / self.secs_per_px) as f32
    }

    pub fn t_at(&self, x: f32) -> f64 {
        self.start + f64::from(x) * self.secs_per_px
    }

    /// Seconds across `width`.
    pub fn span(&self, width: f32) -> f64 {
        f64::from(width) * self.secs_per_px
    }

    /// Whether this is the coarsest zoom.
    pub fn is_fit(&self, end: f64, width: f32, fps: u32) -> bool {
        self.secs_per_px >= max_secs_per_px(end, width, fps) * (1.0 - EPS)
    }

    /// Within the zoom limits, and never scrolled past either end.
    pub fn clamped(self, end: f64, width: f32, fps: u32) -> Self {
        let secs_per_px = self
            .secs_per_px
            .clamp(min_secs_per_px(fps), max_secs_per_px(end, width, fps));
        let last_start = (end - f64::from(width) * secs_per_px).max(0.0);
        Self {
            start: self.start.clamp(0.0, last_start),
            secs_per_px,
        }
    }

    /// Zooms in by `factor` (out below 1) around `x`, keeping the time under
    /// `x` where it is, unless that would scroll past an end.
    pub fn zoom_at(self, x: f32, factor: f64, end: f64, width: f32, fps: u32) -> Self {
        let t = self.t_at(x);
        let secs_per_px = (self.secs_per_px / factor)
            .clamp(min_secs_per_px(fps), max_secs_per_px(end, width, fps));
        Self {
            start: t - f64::from(x) * secs_per_px,
            secs_per_px,
        }
        .clamped(end, width, fps)
    }

    /// Moves the content `dx` pixels to the right (the view to the left).
    pub fn pan(self, dx: f32, end: f64, width: f32, fps: u32) -> Self {
        Self {
            start: self.start - f64::from(dx) * self.secs_per_px,
            ..self
        }
        .clamped(end, width, fps)
    }

    /// Scrolls so `t` is in view. `page` (while playing) jumps a page, so `t`
    /// lands near the left edge and the view then holds still for a while;
    /// otherwise (scrubbing, stepping) it scrolls just enough.
    pub fn follow(self, t: f64, page: bool, end: f64, width: f32, fps: u32) -> Self {
        let span = self.span(width);
        if t >= self.start && t <= self.start + span {
            return self;
        }
        let start = match (page, t > self.start) {
            (true, _) => t - span * 0.05,
            (false, true) => t - span,
            (false, false) => t,
        };
        Self { start, ..self }.clamped(end, width, fps)
    }
}

/// Whether a gridline is on a bar or a beat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Bar,
    Beat,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridLine {
    pub t: f64,
    pub kind: LineKind,
    /// The bar number to print, counted like the transport (no bar 0), on
    /// bars that get a label.
    pub label: Option<i64>,
}

/// The transport's bar number for 0-based bar index `bar`: `1` for bar 0,
/// `-1` for the bar before it.
pub fn bar_number(bar: i64) -> i64 {
    if bar >= 0 { bar + 1 } else { bar }
}

/// The smallest power of two `k` with `gap_px * k >= min_px`.
fn stride(gap_px: f64, min_px: f64) -> i64 {
    let mut k: i64 = 1;
    while gap_px * (k as f64) < min_px && k < 1 << 40 {
        k *= 2;
    }
    k
}

/// The gridlines across `width`. Beats show while they're at least
/// [`MIN_LINE_GAP_PX`] apart; closer than that only bars show, then every
/// 2nd, 4th, … bar. Labels thin the same way at [`MIN_LABEL_GAP_PX`].
pub fn grid_lines(view: &View, width: f32, grid: &Grid) -> Vec<GridLine> {
    let per_bar = i64::from(grid.beats_per_bar.max(1));
    let beat_px = grid.beat_len / view.secs_per_px;
    let bar_px = beat_px * per_bar as f64;
    if !(beat_px.is_finite() && beat_px > 0.0) {
        return Vec::new();
    }
    // Lines every `step` beats; a bar stride `k` means every k-th bar.
    let (step, bar_stride) = if beat_px >= MIN_LINE_GAP_PX {
        (1, 1)
    } else {
        let k = stride(bar_px, MIN_LINE_GAP_PX);
        (per_bar * k, k)
    };
    let label_stride = stride(bar_px, MIN_LABEL_GAP_PX).max(bar_stride);
    let beat_of = |t: f64| (t - grid.first_beat) / grid.beat_len;
    let first = (beat_of(view.start) - EPS).ceil() as i64;
    let last = (beat_of(view.t_at(width)) + EPS).floor() as i64;
    let first = first.div_euclid(step) * step;
    let mut lines = Vec::new();
    let mut b = first;
    while b <= last {
        let t = grid.first_beat + b as f64 * grid.beat_len;
        if t >= view.start - EPS {
            let on_bar = b.rem_euclid(per_bar) == 0;
            let bar = b.div_euclid(per_bar);
            lines.push(GridLine {
                t,
                kind: if on_bar {
                    LineKind::Bar
                } else {
                    LineKind::Beat
                },
                label: (on_bar && bar.rem_euclid(label_stride) == 0).then(|| bar_number(bar)),
            });
        }
        b += step;
    }
    lines
}

/// The frame boundary nearest to `t`, as a time: where a dragged in/out edge
/// lands. Never before 0.
pub fn nearest_frame_time(t: f64, fps: u32) -> f64 {
    let fps = fps.max(1);
    frame_time((t * f64::from(fps)).round().max(0.0) as u64, fps)
}

/// The nearest beat's first frame (the first frame at or after it, as typed
/// beats land in the time fields), as a time. Never before 0.
pub fn nearest_beat_time(t: f64, grid: &Grid) -> f64 {
    let b = ((t - grid.first_beat) / grid.beat_len).round();
    let beat_t = grid.first_beat + b * grid.beat_len;
    frame_time(frame_count(beat_t, grid.fps), grid.fps)
}

/// Where a dragged edge lands for pointer time `t`: the project end itself
/// within `end_tolerance` seconds of it (the end is rarely on a frame, so
/// snapping alone would never reach it), otherwise `snap(t)`.
pub fn snap_edge(t: f64, end: f64, end_tolerance: f64, snap: impl Fn(f64) -> f64) -> f64 {
    if t >= end - end_tolerance {
        end
    } else {
        snap(t)
    }
}

/// A layer's in or out edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    In,
    Out,
}

/// The edge within `tolerance` pixels of `x`, given the edges' positions.
/// When both are (a very short layer), the nearer; on a tie, the out edge
/// when `x` is right of the middle.
pub fn edge_at(x: f32, in_x: f32, out_x: f32, tolerance: f32) -> Option<Edge> {
    let d_in = (x - in_x).abs();
    let d_out = (x - out_x).abs();
    match (d_in <= tolerance, d_out <= tolerance) {
        (false, false) => None,
        (true, false) => Some(Edge::In),
        (false, true) => Some(Edge::Out),
        (true, true) if d_in < d_out => Some(Edge::In),
        (true, true) if d_out < d_in => Some(Edge::Out),
        (true, true) => Some(if x >= (in_x + out_x) / 2.0 {
            Edge::Out
        } else {
            Edge::In
        }),
    }
}

/// `timing` with `edge` moved to `t` (already snapped). In stops at the out
/// point; out stops at in, and dragged to the project end or past it, out
/// becomes the end (`None`), so it follows later length changes.
pub fn drag_edge(timing: &Timing, edge: Edge, t: f64, end: f64) -> Timing {
    let mut new = timing.clone();
    match edge {
        Edge::In => new.in_ = t.clamp(0.0, timing.out_at(end).max(0.0)),
        Edge::Out => {
            new.out = if t >= end - EPS {
                None
            } else {
                Some(t.max(timing.in_))
            };
        }
    }
    new
}

/// A body drag: how many frames a layer whose in point is `in_` moves when
/// its in point is dragged to `target` (already snapped). In stays in
/// `[0, end]`, or where it is when it's already past the end.
pub fn body_delta(in_: f64, target: f64, fps: u32, end: f64) -> i64 {
    let fps = f64::from(fps.max(1));
    let delta = ((target - in_) * fps).round() as i64;
    let min = -((in_ * fps + 1e-6).floor().max(0.0) as i64);
    let max = ((end - in_) * fps + 1e-6).floor().max(0.0) as i64;
    delta.clamp(min, max)
}

/// `t` moved by `delta` frames. A time on a frame lands exactly on the
/// frame `delta` later, as [`frame_time`] gives it.
fn shift_time(t: f64, delta: i64, fps: u32) -> f64 {
    let fps = f64::from(fps.max(1));
    let f = t * fps;
    if (f - f.round()).abs() < 1e-6 {
        (f.round() + delta as f64) / fps
    } else {
        t + delta as f64 / fps
    }
}

/// `timing` moved by `delta` frames: in and out together, fades kept. An
/// out at the project end (`None`) stays there.
pub fn moved_timing(timing: &Timing, delta: i64, fps: u32) -> Timing {
    Timing {
        in_: shift_time(timing.in_, delta, fps).max(0.0),
        out: timing.out.map(|o| shift_time(o, delta, fps)),
        ..timing.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 1000.0;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn pixels_and_times_map_both_ways_at_each_zoom() {
        let end = 7200.0;
        let fit = View::fit(end, W, 30);
        assert_eq!(fit.secs_per_px, 7.2);
        assert!(close(fit.t_at(W), end), "the whole project fits");
        let mut v = fit;
        for _ in 0..40 {
            for x in [0.0, 1.0, 333.5, W] {
                assert!((v.x_of(v.t_at(x)) - x).abs() < 1e-3, "{v:?} at {x}");
            }
            v = v.zoom_at(500.0, 2.0, end, W, 30);
        }
        assert!(close(v.secs_per_px, min_secs_per_px(30)));
        assert!(close(1.0 / 30.0 / v.secs_per_px, MAX_PX_PER_FRAME));
    }

    #[test]
    fn zoom_keeps_the_time_under_the_pointer() {
        let end = 600.0;
        let v = View {
            start: 100.0,
            secs_per_px: 0.1,
        };
        for (x, factor) in [(250.0, 2.0), (900.0, 1.19), (10.0, 0.5), (500.0, 8.0)] {
            let z = v.zoom_at(x, factor, end, W, 30);
            assert!(close(z.t_at(x), v.t_at(x)), "{x} × {factor}: {z:?}");
            assert!(close(z.secs_per_px, 0.1 / factor));
        }
    }

    #[test]
    fn zoom_stops_at_both_limits_and_never_scrolls_past_an_end() {
        let end = 100.0;
        let v = View::fit(end, W, 60);
        // Zooming out past the fit stays fit.
        let out = v.zoom_at(300.0, 0.25, end, W, 60);
        assert_eq!(out, v);
        assert!(out.is_fit(end, W, 60));
        // Zooming out at the end keeps the end at the right edge at most.
        let near_end = View {
            start: 98.0,
            secs_per_px: 0.002,
        }
        .clamped(end, W, 60);
        assert!(close(near_end.start, 98.0));
        let z = near_end.zoom_at(500.0, 0.5, end, W, 60);
        assert!(close(z.t_at(W), end), "{z:?}");
        assert!(z.start >= 0.0);
        // A project shorter than the strip at the finest zoom.
        let tiny = View::fit(0.5, W, 30);
        assert!(close(tiny.secs_per_px, min_secs_per_px(30)));
        assert_eq!(tiny.zoom_at(10.0, 4.0, 0.5, W, 30), tiny);
    }

    #[test]
    fn pan_moves_the_content_and_clamps() {
        let end = 100.0;
        let v = View {
            start: 10.0,
            secs_per_px: 0.01,
        };
        assert!(close(v.pan(-100.0, end, W, 30).start, 11.0));
        assert!(close(v.pan(100.0, end, W, 30).start, 9.0));
        assert_eq!(v.pan(1e6, end, W, 30).start, 0.0);
        assert!(close(v.pan(-1e6, end, W, 30).start, 90.0));
    }

    #[test]
    fn follow_scrolls_to_the_playhead() {
        let end = 100.0;
        let v = View {
            start: 10.0,
            secs_per_px: 0.01,
        };
        // In view: no change.
        assert_eq!(v.follow(15.0, true, end, W, 30), v);
        assert_eq!(v.follow(20.0, false, end, W, 30), v);
        // Playing past the right edge pages.
        assert!(close(v.follow(20.5, true, end, W, 30).start, 20.0));
        // Scrubbing scrolls just enough, either way.
        assert!(close(v.follow(20.5, false, end, W, 30).start, 10.5));
        assert!(close(v.follow(9.0, false, end, W, 30).start, 9.0));
        // Never past the end.
        assert!(close(v.follow(99.9, true, end, W, 30).start, 90.0));
    }

    /// 120 BPM, 4/4, beat 0 at 0, 30 fps.
    fn grid() -> Grid {
        Grid {
            fps: 30,
            beat_len: 0.5,
            beats_per_bar: 4,
            first_beat: 0.0,
        }
    }

    fn view(start: f64, secs_per_px: f64) -> View {
        View { start, secs_per_px }
    }

    #[test]
    fn grid_shows_beats_and_bars_when_there_is_room() {
        // 10 px per beat, 4 s across 80 px: beats 0..=8.
        let lines = grid_lines(&view(0.0, 0.05), 80.0, &grid());
        assert_eq!(lines.len(), 9);
        let bars: Vec<_> = lines
            .iter()
            .filter(|l| l.kind == LineKind::Bar)
            .map(|l| l.t)
            .collect();
        assert_eq!(bars, vec![0.0, 2.0, 4.0]);
        // 40 px per bar: every bar is labelled, counting from 1.
        let labels: Vec<_> = lines.iter().filter_map(|l| l.label).collect();
        assert_eq!(labels, vec![1, 2, 3]);
    }

    #[test]
    fn grid_thins_beats_then_bars() {
        // 5 px per beat: beats hide, bars (20 px) stay; labels every 2nd bar.
        let lines = grid_lines(&view(0.0, 0.1), 200.0, &grid());
        assert!(lines.iter().all(|l| l.kind == LineKind::Bar));
        assert_eq!(lines.len(), 11);
        let labels: Vec<_> = lines.iter().filter_map(|l| l.label).collect();
        assert_eq!(labels, vec![1, 3, 5, 7, 9, 11]);
        // 1 px per beat, 4 px per bar: every 2nd bar (8 px).
        let lines = grid_lines(&view(0.0, 0.5), 400.0, &grid());
        let ts: Vec<_> = lines.iter().take(3).map(|l| l.t).collect();
        assert_eq!(ts, vec![0.0, 4.0, 8.0]);
        // An hour at 1000 px: 0.56 px per bar, so every 16th bar (8.9 px).
        let lines = grid_lines(&view(0.0, 3.6), 1000.0, &grid());
        assert!(close(lines[1].t - lines[0].t, 32.0));
        for pair in lines.windows(2) {
            let gap = (pair[1].t - pair[0].t) / 3.6;
            assert!(gap >= MIN_LINE_GAP_PX, "{gap}");
        }
    }

    #[test]
    fn grid_counts_bars_like_the_transport_before_the_first_beat() {
        let g = Grid {
            first_beat: 4.0,
            ..grid()
        };
        // 0..4 s: bars -2 and -1 (index -2, -1), then bar 1 at 4 s.
        let lines = grid_lines(&view(0.0, 0.05), 100.0, &g);
        let labels: Vec<_> = lines.iter().filter_map(|l| l.label).collect();
        assert_eq!(labels, vec![-2, -1, 1]);
        assert_eq!(bar_number(0), 1);
        assert_eq!(bar_number(-1), -1);
    }

    #[test]
    fn grid_starts_at_the_view_not_before() {
        let lines = grid_lines(&view(1.2, 0.05), 100.0, &grid());
        assert_eq!(lines.first().map(|l| l.t), Some(1.5));
        assert_eq!(lines.last().map(|l| l.t), Some(6.0));
    }

    #[test]
    fn edges_snap_to_the_nearest_frame() {
        assert_eq!(nearest_frame_time(1.0, 30), 1.0);
        assert!(close(nearest_frame_time(1.01, 30), 1.0));
        assert!(close(nearest_frame_time(1.02, 30), 31.0 / 30.0));
        assert_eq!(nearest_frame_time(-0.5, 30), 0.0);
    }

    #[test]
    fn beat_snap_lands_on_the_beats_first_frame() {
        assert_eq!(nearest_beat_time(1.2, &grid()), 1.0);
        assert_eq!(nearest_beat_time(1.3, &grid()), 1.5);
        // 128 BPM: beat 1 at 0.46875 s, between frames 14 and 15.
        let g = Grid {
            beat_len: 60.0 / 128.0,
            ..grid()
        };
        assert!(close(nearest_beat_time(0.4, &g), 15.0 / 30.0));
        // Beats before 0 (head padding before beat 0) clamp to 0.
        let g = Grid {
            first_beat: 0.4,
            ..grid()
        };
        assert_eq!(nearest_beat_time(0.0, &g), 0.0);
    }

    #[test]
    fn edges_reach_the_project_end_off_the_frame_grid() {
        // A 10.01 s project: its nearest frame boundary is 10.0 s.
        let snap = |t| nearest_frame_time(t, 30);
        assert_eq!(snap_edge(10.008, 10.01, 0.004, snap), 10.01);
        assert_eq!(snap_edge(10.01, 10.01, 0.0, snap), 10.01);
        assert_eq!(snap_edge(9.99, 10.01, 0.004, snap), 10.0);
        let t = Timing {
            in_: 2.0,
            out: Some(5.0),
            ..Timing::default()
        };
        let out = snap_edge(10.008, 10.01, 0.004, snap);
        assert_eq!(drag_edge(&t, Edge::Out, out, 10.01).out, None);
    }

    #[test]
    fn edge_hit_testing() {
        assert_eq!(edge_at(100.0, 102.0, 300.0, 4.0), Some(Edge::In));
        assert_eq!(edge_at(297.0, 102.0, 300.0, 4.0), Some(Edge::Out));
        assert_eq!(edge_at(200.0, 102.0, 300.0, 4.0), None);
        // A short layer: the nearer edge, or by side on a tie.
        assert_eq!(edge_at(100.5, 100.0, 102.0, 4.0), Some(Edge::In));
        assert_eq!(edge_at(101.6, 100.0, 102.0, 4.0), Some(Edge::Out));
        assert_eq!(edge_at(101.0, 101.0, 101.0, 4.0), Some(Edge::Out));
        assert_eq!(edge_at(99.0, 101.0, 101.0, 4.0), Some(Edge::In));
    }

    #[test]
    fn dragged_edges_keep_the_timing_valid() {
        let t = Timing {
            in_: 2.0,
            out: Some(5.0),
            ..Timing::default()
        };
        assert_eq!(drag_edge(&t, Edge::In, 3.0, 10.0).in_, 3.0);
        assert_eq!(drag_edge(&t, Edge::In, 6.0, 10.0).in_, 5.0, "stops at out");
        assert_eq!(drag_edge(&t, Edge::Out, 1.0, 10.0).out, Some(2.0), "at in");
        assert_eq!(drag_edge(&t, Edge::Out, 7.0, 10.0).out, Some(7.0));
        assert_eq!(drag_edge(&t, Edge::Out, 10.0, 10.0).out, None, "to the end");
        // A whole-track layer: in stops at the project end.
        let whole = Timing::default();
        assert_eq!(drag_edge(&whole, Edge::In, 12.0, 10.0).in_, 10.0);
        // Fades are left alone.
        let faded = Timing {
            fade_in: 1.0,
            ..t.clone()
        };
        assert_eq!(drag_edge(&faded, Edge::In, 3.0, 10.0).fade_in, 1.0);
    }

    #[test]
    fn body_drags_move_by_whole_frames_inside_the_project() {
        let fps = 30;
        let f = |n: u64| frame_time(n, fps);
        assert_eq!(body_delta(f(30), f(45), fps, 10.0), 15);
        assert_eq!(body_delta(f(30), f(20), fps, 10.0), -10);
        // In stops at 0 and at the end.
        assert_eq!(body_delta(f(30), 0.0, fps, 10.0), -30);
        assert_eq!(body_delta(f(30), f(1), fps, 10.0), -29);
        assert_eq!(body_delta(f(30), 20.0, fps, 10.0), 270);
        // Already past the end: it can come back, but goes no further.
        assert_eq!(body_delta(12.0, 13.0, fps, 10.0), 0);
        assert_eq!(body_delta(12.0, 11.0, fps, 10.0), -30);
    }

    #[test]
    fn moved_timing_keeps_frames_exact_and_a_null_out() {
        let fps = 30;
        let f = |n: u64| frame_time(n, fps);
        let t = Timing {
            in_: f(7),
            out: Some(f(100)),
            fade_in: 0.5,
            fade_out: 0.25,
        };
        let m = moved_timing(&t, 13, fps);
        assert_eq!(m.in_, f(20));
        assert_eq!(m.out, Some(f(113)));
        assert_eq!((m.fade_in, m.fade_out), (0.5, 0.25));
        let open = Timing {
            in_: f(7),
            ..Timing::default()
        };
        let m = moved_timing(&open, -7, fps);
        assert_eq!((m.in_, m.out), (0.0, None));
        // Off the frame grid, the offset is kept.
        let m = moved_timing(&Timing { in_: 0.01, ..open }, 3, fps);
        assert!(close(m.in_, 0.11));
    }
}
