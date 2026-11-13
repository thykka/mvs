//! The stats readout: rendered fps, frame ms and skipped frames
//! (`features/preview-playback.md` → Window layout).
//!
//! This is the preview scheduler's wall-clock use, whitelisted by guardrail
//! #3. It only measures; the time being rendered always comes from the audio
//! clock.
#![allow(clippy::disallowed_methods)]

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Rendered fps is counted over this window.
const WINDOW: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Stats {
    /// When recent frames were drawn, oldest first, within [`WINDOW`].
    drawn: VecDeque<Instant>,
    /// Smoothed CPU time to record and submit a frame, in ms.
    frame_ms: f64,
    /// Frames skipped by the catch-up cap since the last reset.
    pub skipped: u64,
    /// Ticks that skipped frames ("drift" events).
    pub drift_events: u64,
}

/// A started frame measurement.
pub struct FrameTimer(Instant);

impl Stats {
    pub fn start_frame(&self) -> FrameTimer {
        FrameTimer(Instant::now())
    }

    /// Records a drawn frame.
    pub fn end_frame(&mut self, timer: FrameTimer) {
        let now = Instant::now();
        let ms = now.duration_since(timer.0).as_secs_f64() * 1000.0;
        self.frame_ms = if self.drawn.is_empty() {
            ms
        } else {
            self.frame_ms * 0.9 + ms * 0.1
        };
        self.drawn.push_back(now);
        self.trim(now);
    }

    pub fn record_skip(&mut self, skipped: u64) {
        if skipped > 0 {
            self.skipped += skipped;
            self.drift_events += 1;
        }
    }

    /// Frames drawn in the last second.
    pub fn fps(&mut self) -> usize {
        self.trim(Instant::now());
        self.drawn.len()
    }

    pub fn frame_ms(&self) -> f64 {
        self.frame_ms
    }

    fn trim(&mut self, now: Instant) {
        while self
            .drawn
            .front()
            .is_some_and(|t| now.duration_since(*t) > WINDOW)
        {
            self.drawn.pop_front();
        }
    }
}

/// Times a piece of work, for [`Profile`].
pub struct Stopwatch(Instant);

impl Stopwatch {
    pub fn start() -> Self {
        Self(Instant::now())
    }

    pub fn ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

/// One timed phase or counter over the current window.
#[derive(Clone, Copy, Default)]
struct Sample {
    total: f64,
    max: f64,
    calls: u32,
}

/// The profile window's numbers: where each UI pass's time goes, summed
/// over one-second windows, so a slowdown can be read off while using the
/// app.
#[derive(Default)]
pub struct Profile {
    window_start: Option<Instant>,
    last_pass: Option<Instant>,
    /// Phases in the order they were first seen: ms per call.
    phases: Vec<(&'static str, Sample)>,
    /// Counters in the order they were first seen: totals.
    counts: Vec<(&'static str, u64)>,
    report: String,
}

impl Profile {
    /// Call at the start of each UI pass: times the gap since the last,
    /// which it returns.
    pub fn begin_pass(&mut self) -> Option<f64> {
        let now = Instant::now();
        let interval = self
            .last_pass
            .map(|last| now.duration_since(last).as_secs_f64() * 1000.0);
        if let Some(ms) = interval {
            self.add("pass interval", ms);
        }
        self.last_pass = Some(now);
        let start = *self.window_start.get_or_insert(now);
        if now.duration_since(start) >= WINDOW {
            self.report = self.format(now.duration_since(start).as_secs_f64());
            self.phases
                .iter_mut()
                .for_each(|(_, s)| *s = Sample::default());
            self.counts.iter_mut().for_each(|(_, c)| *c = 0);
            self.window_start = Some(now);
        }
        interval
    }

    pub fn add(&mut self, name: &'static str, ms: f64) {
        let i = match self.phases.iter().position(|(n, _)| *n == name) {
            Some(i) => i,
            None => {
                self.phases.push((name, Sample::default()));
                self.phases.len() - 1
            }
        };
        let s = &mut self.phases[i].1;
        s.total += ms;
        s.max = s.max.max(ms);
        s.calls += 1;
    }

    pub fn count(&mut self, name: &'static str, n: u64) {
        match self.counts.iter_mut().find(|(c, _)| *c == name) {
            Some((_, c)) => *c += n,
            None => self.counts.push((name, n)),
        }
    }

    fn format(&self, secs: f64) -> String {
        let mut out = format!(
            "{:<26}{:>8}{:>9}{:>9}\n",
            "per second", "calls", "avg ms", "max ms"
        );
        for (name, s) in &self.phases {
            let avg = if s.calls > 0 {
                s.total / f64::from(s.calls)
            } else {
                0.0
            };
            let calls = f64::from(s.calls) / secs;
            out += &format!("{name:<26}{calls:>8.1}{avg:>9.2}{:>9.2}\n", s.max);
        }
        for (name, n) in &self.counts {
            out += &format!("{name:<26}{:>8.1}\n", *n as f64 / secs);
        }
        out
    }

    /// The last full window's numbers.
    pub fn report(&self) -> &str {
        &self.report
    }
}
