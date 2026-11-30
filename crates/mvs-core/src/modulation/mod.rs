//! Modulation (`features/modulation.md`): a numeric layer parameter follows
//! the audio or the tempo through a shapeable chain.
//!
//! - [`Modulator`] is the stored data, one per parameter path in
//!   `Layer::modulation`.
//! - [`params`] lists the modulatable parameters with their ranges.
//! - [`eval`] computes sources and the chain, and holds the per-frame state
//!   that slew and average keep ([`ModulationState`]).
//! - [`keyframes`] animates parameters and modulator amounts by hand; keys
//!   give a parameter its base value before modulation adds to it.
//! - [`rate`] turns an LFO's or random source's keyed rate into its phase.

pub mod easing;
pub mod eval;
pub mod keyframes;
pub mod params;
pub mod rate;

use serde::{Deserialize, Serialize};

use crate::determinism::hash_bytes;
use crate::rng::SeededRng;

pub use easing::Easing;
pub use eval::{AudioFeatures, ModulationState, NoAudio, Reading};
pub use keyframes::{Ease, Key, KeyValue};

/// Seek warm-up never simulates more than this many seconds.
pub const MAX_WARMUP: f64 = 30.0;
/// The longest average window, in seconds.
pub const MAX_WINDOW: f64 = MAX_WARMUP;
/// LFO and random rates are at least this many beats.
pub const MIN_RATE: f64 = 1.0 / 64.0;

/// How one parameter is modulated.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Modulator {
    pub source: Source,
    pub slew: Slew,
    pub average: Average,
    pub curve: Curve,
    /// Swing around the base value instead of pushing one way from it.
    pub bipolar: bool,
    /// In the parameter's own stored units.
    pub amount: f64,
}

impl Default for Modulator {
    fn default() -> Self {
        Self::new(Source::Audio(AudioFeature::Bass), 0.0)
    }
}

impl Modulator {
    /// A modulator with neutral stages and the source's default polarity.
    pub fn new(source: Source, amount: f64) -> Self {
        Self {
            bipolar: source.default_bipolar(),
            source,
            slew: Slew::default(),
            average: Average::default(),
            curve: Curve::default(),
            amount,
        }
    }

    /// Whether slew or average keep state between frames.
    pub fn is_stateful(&self) -> bool {
        !self.slew.is_neutral() || !self.average.is_neutral()
    }

    /// Seconds of simulation a seek needs before the stateful stages match a
    /// continuous run: five time constants of the slower slew, plus the
    /// average window, at most [`MAX_WARMUP`].
    pub fn warmup(&self) -> f64 {
        let slew = 5.0 * self.slew.attack.max(self.slew.release);
        (slew + self.average.window).min(MAX_WARMUP)
    }

    /// Checks the values the evaluation relies on.
    pub fn validate(&self) -> Result<(), String> {
        let finite = |what: &str, v: f64| {
            if v.is_finite() {
                Ok(())
            } else {
                Err(format!("{what} must be a finite number"))
            }
        };
        let rate = |r: f64| {
            if r.is_finite() && r >= MIN_RATE {
                Ok(())
            } else {
                Err(format!("rate must be at least {MIN_RATE} beats"))
            }
        };
        match &self.source {
            Source::Audio(AudioFeature::Band { lo_hz, hi_hz }) => {
                if !(lo_hz.is_finite() && hi_hz.is_finite() && *lo_hz >= 0.0 && lo_hz < hi_hz) {
                    return Err("band: need 0 ≤ lo_hz < hi_hz".into());
                }
            }
            Source::Audio(_) => {}
            Source::Lfo(lfo) => {
                rate(lfo.rate)?;
                finite("phase", lfo.phase)?;
                if !(0.0..=1.0).contains(&lfo.width) {
                    return Err("width must be 0…1".into());
                }
                if !(lfo.decay.is_finite() && lfo.decay >= 0.0) {
                    return Err("decay must be zero or more".into());
                }
            }
            Source::Random(r) => rate(r.rate)?,
        }
        let s = &self.slew;
        for (what, v) in [("attack", s.attack), ("release", s.release)] {
            if !(v.is_finite() && v >= 0.0) {
                return Err(format!("{what} must be zero or more seconds"));
            }
        }
        let w = self.average.window;
        if !(w.is_finite() && (0.0..=MAX_WINDOW).contains(&w)) {
            return Err(format!("average window must be 0…{MAX_WINDOW} seconds"));
        }
        let c = &self.curve;
        finite("in_min", c.in_min)?;
        finite("in_max", c.in_max)?;
        if c.in_min == c.in_max {
            return Err("in_min and in_max must differ".into());
        }
        finite("amount", self.amount)
    }
}

/// Where the signal comes from. Every source gives values in `0..=1`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Audio(AudioFeature),
    Lfo(Lfo),
    Random(Random),
}

impl Source {
    /// Audio pushes one way from the base; LFOs and random swing around it.
    pub fn default_bipolar(&self) -> bool {
        !matches!(self, Source::Audio(_))
    }
}

/// A feature of the analysis track (`audio.md`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "feature", rename_all = "snake_case")]
pub enum AudioFeature {
    Rms,
    Bass,
    Mid,
    Treble,
    /// The mean of the log-spectrum bands that overlap `lo_hz…hi_hz`.
    Band {
        lo_hz: f64,
        hi_hz: f64,
    },
}

/// A tempo LFO: a stateless function of the beat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lfo {
    pub shape: Shape,
    /// The period, in beats.
    pub rate: f64,
    /// Added to the position in the period, 0…1.
    pub phase: f64,
    /// The share of the period a square is high.
    pub width: f64,
    /// How fast a pulse falls: `exp(−phase × decay)`.
    pub decay: f64,
}

impl Default for Lfo {
    fn default() -> Self {
        Self {
            shape: Shape::Sine,
            rate: 1.0,
            phase: 0.0,
            width: 0.5,
            decay: 5.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Sine,
    Triangle,
    Saw,
    /// A saw that falls: 1 at the period start, down to 0.
    ReverseSaw,
    Square,
    /// A decaying envelope: 1 at each period start.
    Pulse,
}

impl Shape {
    pub const ALL: [Shape; 6] = [
        Shape::Sine,
        Shape::Triangle,
        Shape::Saw,
        Shape::ReverseSaw,
        Shape::Square,
        Shape::Pulse,
    ];
}

/// Seeded random steps at a tempo-based rate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Random {
    /// Beats per step.
    pub rate: f64,
    pub seed: u64,
    /// Glide between steps (cosine) instead of sample-and-hold.
    pub smooth: bool,
}

impl Default for Random {
    fn default() -> Self {
        Self {
            rate: 1.0,
            seed: 0,
            smooth: false,
        }
    }
}

/// Random modulator seeds the UI hands out stay at or below this: short
/// enough to read and type, and plenty for different patterns.
pub const MAX_SEED: u64 = (1 << 24) - 1;

/// The seed a new random modulator gets: derived from the layer's seed and
/// the parameter path, so two layers with the same settings don't move in
/// lockstep.
pub fn default_seed(layer_seed: u64, path: &str) -> u64 {
    SeededRng::new(layer_seed ^ hash_bytes(path.as_bytes())).next_u64() & MAX_SEED
}

/// A one-pole filter with separate attack (rising) and release (falling)
/// time constants, in seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slew {
    pub attack: f64,
    pub release: f64,
}

impl Slew {
    pub fn is_neutral(&self) -> bool {
        self.attack == 0.0 && self.release == 0.0
    }
}

/// A moving average over the last `window` seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Average {
    pub window: f64,
}

impl Average {
    pub fn is_neutral(&self) -> bool {
        self.window == 0.0
    }
}

/// Input range, easing and invert.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Curve {
    pub in_min: f64,
    pub in_max: f64,
    pub easing: Easing,
    pub invert: bool,
}

impl Default for Curve {
    fn default() -> Self {
        Self {
            in_min: 0.0,
            in_max: 1.0,
            easing: Easing::Linear,
            invert: false,
        }
    }
}

impl Curve {
    pub fn is_neutral(&self) -> bool {
        *self == Curve::default()
    }

    /// Maps `in_min…in_max` to 0…1 and clamps, eases, then inverts.
    pub fn apply(&self, x: f64) -> f64 {
        let t = ((x - self.in_min) / (self.in_max - self.in_min)).clamp(0.0, 1.0);
        let y = self.easing.apply(t);
        if self.invert { 1.0 - y } else { y }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn spec_example_round_trips() {
        let text = json!({
            "source": { "type": "audio", "feature": "bass" },
            "slew": { "attack": 0.01, "release": 0.25 },
            "average": { "window": 0.0 },
            "curve": { "in_min": 0.0, "in_max": 1.0, "easing": "quad_out", "invert": false },
            "bipolar": false,
            "amount": 0.5
        });
        let m: Modulator = serde_json::from_value(text.clone()).unwrap();
        assert_eq!(m.source, Source::Audio(AudioFeature::Bass));
        assert_eq!(m.slew.release, 0.25);
        assert_eq!(serde_json::to_value(&m).unwrap(), text);
        m.validate().unwrap();
    }

    #[test]
    fn every_source_round_trips() {
        let sources = [
            Source::Audio(AudioFeature::Rms),
            Source::Audio(AudioFeature::Band {
                lo_hz: 60.0,
                hi_hz: 120.0,
            }),
            Source::Lfo(Lfo {
                shape: Shape::Pulse,
                ..Lfo::default()
            }),
            Source::Random(Random {
                seed: 7,
                smooth: true,
                ..Random::default()
            }),
        ];
        for s in sources {
            let json = serde_json::to_value(&s).unwrap();
            assert_eq!(serde_json::from_value::<Source>(json.clone()).unwrap(), s);
            assert!(json.get("type").is_some(), "{json}");
        }
        let band = serde_json::to_value(Source::Audio(AudioFeature::Band {
            lo_hz: 1.0,
            hi_hz: 2.0,
        }))
        .unwrap();
        assert_eq!(
            band,
            json!({"type": "audio", "feature": "band", "lo_hz": 1.0, "hi_hz": 2.0})
        );
    }

    #[test]
    fn missing_fields_use_defaults() {
        let m: Modulator =
            serde_json::from_value(json!({"source": {"type": "lfo"}, "amount": 2.0})).unwrap();
        assert_eq!(m.source, Source::Lfo(Lfo::default()));
        assert!(m.slew.is_neutral() && m.average.is_neutral() && m.curve.is_neutral());
        assert!(!m.bipolar, "a missing field is false, whatever the source");
    }

    #[test]
    fn polarity_defaults_by_source() {
        assert!(!Modulator::new(Source::Audio(AudioFeature::Bass), 1.0).bipolar);
        assert!(Modulator::new(Source::Lfo(Lfo::default()), 1.0).bipolar);
        assert!(Modulator::new(Source::Random(Random::default()), 1.0).bipolar);
    }

    #[test]
    fn validation() {
        let ok = Modulator::new(Source::Lfo(Lfo::default()), 1.0);
        ok.validate().unwrap();
        let bad = |f: fn(&mut Modulator)| {
            let mut m = ok.clone();
            f(&mut m);
            m.validate().unwrap_err()
        };
        bad(|m| m.amount = f64::NAN);
        bad(|m| m.slew.attack = -1.0);
        bad(|m| m.average.window = 31.0);
        bad(|m| m.curve.in_max = 0.0);
        bad(|m| {
            m.source = Source::Lfo(Lfo {
                rate: 0.0,
                ..Lfo::default()
            })
        });
        bad(|m| {
            m.source = Source::Audio(AudioFeature::Band {
                lo_hz: 200.0,
                hi_hz: 100.0,
            })
        });
    }

    #[test]
    fn warmup_covers_slew_and_window_up_to_the_cap() {
        let mut m = Modulator::default();
        assert_eq!(m.warmup(), 0.0);
        m.slew = Slew {
            attack: 0.01,
            release: 0.25,
        };
        m.average.window = 0.5;
        assert!((m.warmup() - 1.75).abs() < 1e-12);
        m.slew.release = 100.0;
        assert_eq!(m.warmup(), MAX_WARMUP);
    }

    #[test]
    fn curve_maps_range_then_eases_then_inverts() {
        let mut c = Curve {
            in_min: 0.2,
            in_max: 0.6,
            ..Curve::default()
        };
        assert_eq!(c.apply(0.0), 0.0);
        assert!((c.apply(0.4) - 0.5).abs() < 1e-12);
        assert_eq!(c.apply(0.9), 1.0);
        c.invert = true;
        assert_eq!(c.apply(0.9), 0.0);
        // A reversed range works too.
        let r = Curve {
            in_min: 1.0,
            in_max: 0.0,
            ..Curve::default()
        };
        assert!((r.apply(0.25) - 0.75).abs() < 1e-12);
    }

    #[test]
    fn default_seeds_differ_by_layer_and_path() {
        let a = default_seed(1, "compositing.opacity");
        assert_eq!(a, default_seed(1, "compositing.opacity"));
        assert_ne!(a, default_seed(2, "compositing.opacity"));
        assert_ne!(a, default_seed(1, "compositing.transform.x"));
        assert!(a <= MAX_SEED);
    }
}
