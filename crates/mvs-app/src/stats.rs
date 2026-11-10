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
