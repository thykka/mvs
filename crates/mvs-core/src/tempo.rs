//! Tempo and beat math (`features/project-model.md` → Tempo).
//!
//! The MVP has one constant BPM. Callers only use the methods here, so this
//! can become a tempo map later without touching them.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tempo {
    pub bpm: f64,
    /// Time of beat 0, in audio time (seconds).
    pub first_beat: f64,
    /// Defaults to 4. No UI in the MVP.
    pub beats_per_bar: u32,
}

impl Default for Tempo {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            first_beat: 0.0,
            beats_per_bar: 4,
        }
    }
}

impl Tempo {
    /// Fractional beat at audio time `t_audio`; negative before the first beat.
    pub fn beat_at(&self, t_audio: f64) -> f64 {
        (t_audio - self.first_beat) * self.bpm / 60.0
    }

    /// Audio time of a (fractional) beat. The inverse of [`Tempo::beat_at`].
    pub fn time_at_beat(&self, beat: f64) -> f64 {
        self.first_beat + beat * 60.0 / self.bpm
    }

    /// Fractional bar at audio time `t_audio`.
    pub fn bar_at(&self, t_audio: f64) -> f64 {
        self.beat_at(t_audio) / f64::from(self.beats_per_bar)
    }

    /// Position within the current beat, in `[0, 1)`.
    pub fn beat_phase(&self, t_audio: f64) -> f64 {
        phase(self.beat_at(t_audio))
    }

    /// Position within the current bar, in `[0, 1)`.
    pub fn bar_phase(&self, t_audio: f64) -> f64 {
        phase(self.bar_at(t_audio))
    }

    /// Whether the values make sense (positive BPM and bar length).
    pub fn validate(&self) -> Result<(), String> {
        if !(self.bpm.is_finite() && self.bpm > 0.0) {
            return Err(format!("tempo.bpm must be positive, not {}", self.bpm));
        }
        if !self.first_beat.is_finite() {
            return Err("tempo.first_beat must be a finite number".into());
        }
        if self.beats_per_bar == 0 {
            return Err("tempo.beats_per_bar must be at least 1".into());
        }
        Ok(())
    }
}

/// Fractional part, always in `[0, 1)`, also for negative values.
fn phase(x: f64) -> f64 {
    let p = x - x.floor();
    if p >= 1.0 { 0.0 } else { p }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempo(bpm: f64, first_beat: f64) -> Tempo {
        Tempo {
            bpm,
            first_beat,
            beats_per_bar: 4,
        }
    }

    #[test]
    fn beats_and_bars() {
        let t = tempo(120.0, 0.5);
        assert_eq!(t.beat_at(0.5), 0.0);
        assert_eq!(t.beat_at(1.0), 1.0);
        assert_eq!(t.beat_at(0.0), -1.0, "negative before the first beat");
        assert_eq!(t.bar_at(2.5), 1.0);
        assert_eq!(t.beat_phase(0.75), 0.5);
        assert_eq!(t.bar_phase(1.5), 0.5);
        assert_eq!(t.beat_phase(0.25), 0.5, "phase wraps below zero");
    }

    #[test]
    fn beat_at_and_time_at_beat_are_inverses() {
        for t in [tempo(120.0, 0.0), tempo(97.3, 0.137), tempo(174.0, -2.0)] {
            for beat in [-3.5, 0.0, 0.25, 1.0, 17.75, 1000.0] {
                let back = t.beat_at(t.time_at_beat(beat));
                assert!((back - beat).abs() < 1e-9, "{t:?}: {beat} → {back}");
            }
            for secs in [0.0, 0.1, 59.9, 240.0] {
                let back = t.time_at_beat(t.beat_at(secs));
                assert!((back - secs).abs() < 1e-9, "{t:?}: {secs} → {back}");
            }
        }
    }

    #[test]
    fn validation() {
        assert!(Tempo::default().validate().is_ok());
        assert!(tempo(0.0, 0.0).validate().is_err());
        assert!(tempo(f64::NAN, 0.0).validate().is_err());
        let no_bar = Tempo {
            beats_per_bar: 0,
            ..Tempo::default()
        };
        assert!(no_bar.validate().is_err());
    }
}
