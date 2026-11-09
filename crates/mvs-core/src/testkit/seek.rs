//! Guardrail #16: seek equivalence.
//!
//! A stateful per-frame process (modulator slew and average, a script in
//! resimulate mode) is seeked to frame `n` by starting fresh at
//! `n - warmup` and stepping up to `n`. Its output at `n` must match a
//! continuous run from frame 0.

use std::fmt::Debug;

/// Steps `0..=frame` continuously, and `frame - warmup..=frame` from a fresh
/// state built by `make`, and returns both outputs at `frame`.
fn run_both<S, O, M, F>(make: M, frame: u32, warmup: u32, mut step: F) -> (O, O)
where
    M: Fn() -> S,
    F: FnMut(&mut S, u32) -> O,
{
    let mut run = |from: u32| {
        let mut state = make();
        let mut out = None;
        for f in from..=frame {
            out = Some(step(&mut state, f));
        }
        out.expect("the range always includes `frame`")
    };
    (run(0), run(frame.saturating_sub(warmup)))
}

/// Seek equivalence for float outputs (modulators): every value of the seeked
/// output is within `eps` of the continuous one.
pub fn check_seek_within<S, M, F>(
    make: M,
    frame: u32,
    warmup: u32,
    step: F,
    eps: f64,
) -> Result<(), String>
where
    M: Fn() -> S,
    F: FnMut(&mut S, u32) -> Vec<f64>,
{
    let (continuous, seeked) = run_both(make, frame, warmup, step);
    if continuous.len() != seeked.len() {
        return Err(format!(
            "seek to frame {frame}: {} values after seeking, {} in a continuous run",
            seeked.len(),
            continuous.len()
        ));
    }
    for (i, (c, s)) in continuous.iter().zip(&seeked).enumerate() {
        // NaN fails too: it's never `<= eps`.
        if (c - s).abs().partial_cmp(&eps).is_none_or(|o| o.is_gt()) {
            return Err(format!(
                "seek to frame {frame} with {warmup} warm-up frames: value {i} is {s}, \
                 continuous run gives {c} (ε = {eps})"
            ));
        }
    }
    Ok(())
}

/// Seek equivalence for exact outputs (script state and draw-list hashes).
pub fn check_seek_exact<S, O, M, F>(make: M, frame: u32, warmup: u32, step: F) -> Result<(), String>
where
    O: PartialEq + Debug,
    M: Fn() -> S,
    F: FnMut(&mut S, u32) -> O,
{
    let (continuous, seeked) = run_both(make, frame, warmup, step);
    if continuous == seeked {
        Ok(())
    } else {
        Err(format!(
            "seek to frame {frame} with {warmup} warm-up frames gives {seeked:?}, \
             continuous run gives {continuous:?}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::determinism::StableHasher;

    const FPS: f64 = 30.0;

    /// A one-pole slew of a deterministic input, like the modulation chain.
    struct Slew {
        y: f64,
        tau: f64,
    }

    fn input(frame: u32) -> f64 {
        (f64::from(frame) * 0.37).sin().abs()
    }

    fn step(s: &mut Slew, frame: u32) -> Vec<f64> {
        let k = 1.0 - (-1.0 / (FPS * s.tau)).exp();
        s.y += (input(frame) - s.y) * k;
        vec![s.y]
    }

    fn slew() -> Slew {
        Slew { y: 0.0, tau: 0.25 }
    }

    #[test]
    fn enough_warmup_matches() {
        // The modulation spec warms up for 5 time constants.
        let warmup = (5.0 * 0.25 * FPS).ceil() as u32;
        for frame in [0, 5, warmup, 300] {
            check_seek_within(slew, frame, warmup, step, 1e-2).unwrap();
        }
    }

    #[test]
    fn short_warmup_is_caught() {
        let err = check_seek_within(slew, 300, 2, step, 1e-2).unwrap_err();
        assert!(err.contains("frame 300"), "{err}");
    }

    #[test]
    fn nan_is_caught() {
        let nan = |_: &mut (), _| vec![f64::NAN];
        assert!(check_seek_within(|| (), 10, 10, nan, 1.0).is_err());
    }

    #[test]
    fn exact_mode() {
        // A hash over every frame so far: only a full resimulate matches.
        let step = |h: &mut StableHasher, f: u32| {
            h.write(&f.to_le_bytes());
            h.finish()
        };
        check_seek_exact(StableHasher::default, 50, 50, step).unwrap();
        assert!(check_seek_exact(StableHasher::default, 50, 49, step).is_err());
    }
}
