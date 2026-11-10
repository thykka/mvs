//! Fixed-step simulation planning (`features/preview-playback.md` →
//! Fixed-step simulation).
//!
//! Stateful content advances one frame at a time, exactly as in export. Each
//! UI tick asks [`plan_tick`] which frames to step and which one to draw.

use std::ops::Range;

/// At most this many simulation steps per UI tick. Past it, frames are
/// skipped and state jumps forward.
pub const CATCH_UP_CAP: u64 = 8;

/// What one UI tick does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickPlan {
    /// State starts fresh before stepping (a seek, or nothing simulated yet).
    /// Stateful layers then follow their seek mode.
    pub reset: bool,
    /// Frames to step with `update`, in order, without drawing. May be empty.
    pub steps: Range<u64>,
    /// The frame to draw once the steps are done.
    pub draw: u64,
    /// Frames skipped because the catch-up cap was hit. Nonzero means preview
    /// state may now differ from export: one "drift" event.
    pub skipped: u64,
}

impl TickPlan {
    pub fn drifted(&self) -> bool {
        self.skipped > 0
    }
}

/// Plans a tick that shows frame `target`, given the last simulated frame
/// (`None` after a seek or before the first frame).
///
/// - Nothing simulated, or `target` is behind: reset, then step `target`.
/// - `target` already simulated: no steps, just draw.
/// - Otherwise step `last + 1 ..= target`, but at most `cap` frames: the
///   last `cap` of them, so the drawn frame is always simulated.
pub fn plan_tick(last_simulated: Option<u64>, target: u64, cap: u64) -> TickPlan {
    let cap = cap.max(1);
    match last_simulated {
        Some(last) if last == target => TickPlan {
            reset: false,
            steps: target + 1..target + 1,
            draw: target,
            skipped: 0,
        },
        Some(last) if last < target => {
            let needed = target - last;
            let skipped = needed.saturating_sub(cap);
            TickPlan {
                reset: false,
                steps: last + 1 + skipped..target + 1,
                draw: target,
                skipped,
            }
        }
        _ => TickPlan {
            reset: true,
            steps: target..target + 1,
            draw: target,
            skipped: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_tick_resets_and_steps_the_target() {
        let p = plan_tick(None, 5, CATCH_UP_CAP);
        assert!(p.reset);
        assert_eq!(p.steps, 5..6);
        assert_eq!(p.draw, 5);
        assert!(!p.drifted());
    }

    #[test]
    fn same_frame_only_redraws() {
        let p = plan_tick(Some(7), 7, CATCH_UP_CAP);
        assert!(!p.reset);
        assert!(p.steps.is_empty());
        assert_eq!(p.draw, 7);
    }

    #[test]
    fn steps_every_frame_up_to_the_target() {
        let p = plan_tick(Some(10), 13, CATCH_UP_CAP);
        assert!(!p.reset);
        assert_eq!(p.steps, 11..14);
        assert_eq!(p.draw, 13);
        assert_eq!(p.skipped, 0);
    }

    #[test]
    fn exactly_the_cap_is_not_drift() {
        let p = plan_tick(Some(0), 8, 8);
        assert_eq!(p.steps, 1..9);
        assert!(!p.drifted());
    }

    #[test]
    fn past_the_cap_skips_and_steps_the_last_frames() {
        let p = plan_tick(Some(0), 20, 8);
        assert_eq!(p.skipped, 12);
        assert_eq!(p.steps, 13..21);
        assert_eq!(p.steps.clone().count(), 8);
        assert_eq!(p.draw, 20);
        assert!(p.drifted());
    }

    #[test]
    fn going_backwards_resets() {
        let p = plan_tick(Some(30), 12, CATCH_UP_CAP);
        assert!(p.reset);
        assert_eq!(p.steps, 12..13);
        assert_eq!(p.skipped, 0);
    }

    #[test]
    fn a_zero_cap_still_steps_the_drawn_frame() {
        let p = plan_tick(Some(0), 3, 0);
        assert_eq!(p.steps, 3..4);
        assert_eq!(p.skipped, 2);
    }

    #[test]
    fn stepping_one_frame_at_a_time_matches_a_straight_run() {
        // Equivalent to export's loop: every frame stepped once, in order.
        let mut last = None;
        let mut stepped = Vec::new();
        for target in 0..50 {
            let p = plan_tick(last, target, CATCH_UP_CAP);
            stepped.extend(p.steps);
            last = Some(p.draw);
        }
        assert_eq!(stepped, (0..50).collect::<Vec<_>>());
    }
}
