//! Keyed LFO and random rate (`features/keyframes.md` → Evaluation, Keyed
//! rate): the source's phase becomes the integral of `1 / rate` over beats,
//! so a rate change speeds the source up or slows it down without a jump.
//!
//! - The rate is interpolated in log space between keys, in frame time like
//!   every key, and clamped to at least [`MIN_RATE`].
//! - [`Clock`] is built once per evaluation from the keys: the phase each key
//!   has accumulated is computed then, and within a segment the phase is
//!   integrated with a fixed step count. So the source stays a stateless,
//!   deterministic function of the beat, and seeks and export stay exact.
//! - Without rate keys, the phase is `beat / rate`.

use super::keyframes::{Ease, Key, key_frame, modulator_field};
use super::{MIN_RATE, Modulator, Source};
use crate::project::{Layer, Project};

/// Simpson intervals per integral (even).
const STEPS: usize = 64;

/// The path of a modulator's keyed source `rate`.
pub fn rate_path(param: &str) -> String {
    format!("modulation.{param}.source.rate")
}

/// Whether `path` is a modulator's `source.rate`.
pub fn is_rate_path(path: &str) -> bool {
    modulator_field(path).is_some_and(|(_, field)| field == "source.rate")
}

/// The source's rate, when it has one.
pub fn source_rate(source: &Source) -> Option<f64> {
    match source {
        Source::Lfo(l) => Some(l.rate),
        Source::Random(r) => Some(r.rate),
        Source::Audio(_) => None,
    }
}

/// A key's rate where it takes effect.
#[derive(Clone, Debug)]
struct Point {
    /// The beat at the start of the key's frame.
    beat: f64,
    /// `ln(rate)`.
    log_rate: f64,
    ease: Ease,
    /// The phase accumulated from beat 0 to `beat`.
    phase: f64,
}

/// A source's phase as a function of the beat: `beat / rate`, or the
/// integral of `1 / rate` while the rate is keyed.
#[derive(Clone, Debug)]
pub struct Clock {
    /// The stored rate, used while there are no keys.
    rate: f64,
    /// The keys, by beat; empty when the rate isn't keyed.
    points: Vec<Point>,
}

impl Clock {
    /// The clock of a source with stored rate `rate` and the path's rate
    /// keys. The stored rate is ignored while there are keys.
    pub fn new(rate: f64, keys: Option<&[Key]>, project: &Project) -> Self {
        let plain = Clock {
            rate,
            points: Vec::new(),
        };
        let Some(keys) = keys.filter(|k| !k.is_empty()) else {
            return plain;
        };
        let fps = f64::from(project.output.fps.max(1));
        let mut points: Vec<Point> = Vec::with_capacity(keys.len());
        for key in keys {
            let Some(r) = key.value.as_number() else {
                continue;
            };
            let frame = key_frame(project, key.beat);
            let point = Point {
                beat: project.beat_at(frame as f64 / fps),
                log_rate: r.max(MIN_RATE).ln(),
                ease: key.ease,
                phase: 0.0,
            };
            // Keys sharing a frame (after a tempo change) resolve to the
            // later one, as in `keyframes::value_at`.
            match points.last_mut() {
                Some(last) if last.beat >= point.beat => *last = point,
                _ => points.push(point),
            }
        }
        let Some(first) = points.first_mut() else {
            return plain;
        };
        first.phase = first.beat * (-first.log_rate).exp();
        for i in 1..points.len() {
            let (a, b) = (&points[i - 1], &points[i]);
            let phase = a.phase + segment(a, b, b.beat);
            points[i].phase = phase;
        }
        Clock { rate, points }
    }

    /// The clock of modulator `m` on `layer`'s parameter `param`.
    pub fn of(layer: &Layer, param: &str, m: &Modulator, project: &Project) -> Self {
        let rate = source_rate(&m.source).unwrap_or(1.0);
        if layer.keyframes.is_empty() {
            return Clock::new(rate, None, project);
        }
        let keys = layer.keyframes.get(&rate_path(param)).map(Vec::as_slice);
        Clock::new(rate, keys, project)
    }

    /// The phase at fractional beat `beat`, in periods.
    pub fn phase(&self, beat: f64) -> f64 {
        let points = &self.points;
        if points.is_empty() {
            return beat / self.rate;
        }
        let i = points.partition_point(|p| p.beat <= beat);
        match i {
            0 => beat * (-points[0].log_rate).exp(),
            i if i == points.len() => {
                let last = &points[i - 1];
                last.phase + (beat - last.beat) * (-last.log_rate).exp()
            }
            i => {
                let a = &points[i - 1];
                a.phase + segment(a, &points[i], beat)
            }
        }
    }

    /// The rate in beats at fractional beat `beat`.
    pub fn rate(&self, beat: f64) -> f64 {
        let points = &self.points;
        if points.is_empty() {
            return self.rate;
        }
        let i = points.partition_point(|p| p.beat <= beat);
        let log_rate = match i {
            0 => points[0].log_rate,
            i if i == points.len() => points[i - 1].log_rate,
            i => log_rate_in(&points[i - 1], &points[i], beat),
        };
        log_rate.exp().max(MIN_RATE)
    }
}

/// `ln(rate)` at `beat` within the segment from `a` to `b`.
fn log_rate_in(a: &Point, b: &Point, beat: f64) -> f64 {
    let Ease::Eased(easing) = a.ease else {
        return a.log_rate;
    };
    let u = ((beat - a.beat) / (b.beat - a.beat)).clamp(0.0, 1.0);
    let log_rate = a.log_rate + (b.log_rate - a.log_rate) * easing.apply(u);
    log_rate.max(MIN_RATE.ln())
}

/// The phase gained from `a.beat` to `beat`, within the segment from `a` to
/// `b`: the integral of `1 / rate`, by Simpson's rule with [`STEPS`]
/// intervals (exact for a held rate).
fn segment(a: &Point, b: &Point, beat: f64) -> f64 {
    let span = beat - a.beat;
    if span <= 0.0 {
        return 0.0;
    }
    if a.ease == Ease::Hold {
        return span * (-a.log_rate).exp();
    }
    let h = span / STEPS as f64;
    let f = |k: usize| (-log_rate_in(a, b, a.beat + h * k as f64)).exp();
    let mut sum = f(0) + f(STEPS);
    for k in 1..STEPS {
        sum += if k % 2 == 1 { 4.0 } else { 2.0 } * f(k);
    }
    sum * h / 3.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modulation::keyframes::KeyValue;

    fn project() -> Project {
        let mut p = Project::default();
        p.output.fps = 30;
        p.tempo.bpm = 120.0;
        p.tempo.first_beat = 0.0;
        p.padding.head = 0.0;
        p
    }

    fn ease(name: &str) -> Ease {
        Ease::try_from(name.to_owned()).unwrap()
    }

    fn key(beat: f64, rate: f64, ease: Ease) -> Key {
        Key {
            beat,
            value: KeyValue::Number(rate),
            ease,
        }
    }

    /// The phase integral by a fine sum of `1 / rate`.
    fn fine(clock: &Clock, to: f64) -> f64 {
        let n = 200_000;
        let h = to / f64::from(n);
        (0..n)
            .map(|k| h / clock.rate(h * (f64::from(k) + 0.5)))
            .sum()
    }

    #[test]
    fn without_keys_the_phase_is_beat_over_rate() {
        let c = Clock::new(4.0, None, &project());
        assert_eq!(c.phase(10.0), 2.5);
        assert_eq!(c.rate(10.0), 4.0);
        assert!(Clock::new(4.0, Some(&[]), &project()).points.is_empty());
    }

    #[test]
    fn a_single_key_is_a_constant_rate() {
        let keys = [key(8.0, 2.0, Ease::LINEAR)];
        let c = Clock::new(4.0, Some(&keys), &project());
        for beat in [-3.0, 0.0, 5.0, 8.0, 20.0] {
            assert!((c.phase(beat) - beat / 2.0).abs() < 1e-12, "{beat}");
        }
    }

    #[test]
    fn the_rate_is_interpolated_in_log_space() {
        // 4 beats to 1 beat passes 2 halfway.
        let keys = [key(0.0, 4.0, Ease::LINEAR), key(8.0, 1.0, Ease::LINEAR)];
        let c = Clock::new(1.0, Some(&keys), &project());
        assert!((c.rate(4.0) - 2.0).abs() < 1e-12);
        assert_eq!(c.rate(-1.0), 4.0);
        assert!((c.rate(9.0) - 1.0).abs() < 1e-12);
        let held = [key(0.0, 4.0, Ease::Hold), key(8.0, 1.0, Ease::LINEAR)];
        let c = Clock::new(1.0, Some(&held), &project());
        assert_eq!(c.rate(7.9), 4.0);
    }

    /// A thousandth of a period. Elastic snaps to its end value, so its
    /// rate steps by about 2⁻¹⁰ there, and Simpson's rule is off by about
    /// 1e-4 periods; the smooth easings stay well within it.
    const EPS: f64 = 1e-3;

    #[test]
    fn the_phase_integral_matches_a_fine_sum_and_is_continuous() {
        let eases = [
            Ease::LINEAR,
            Ease::Hold,
            ease("cubic_in_out"),
            ease("elastic_out"),
        ];
        for ease in eases {
            let keys = [
                key(2.0, 1.0, ease),
                key(10.0, 0.25, ease),
                key(13.0, 2.0, ease),
            ];
            let c = Clock::new(1.0, Some(&keys), &project());
            for to in [1.0, 2.0, 5.3, 10.0, 12.9, 13.0, 17.0] {
                let want = fine(&c, to);
                let err = c.phase(to) - want;
                assert!(err.abs() < EPS, "{ease}: {to}: off by {err}");
            }
            for b in [2.0, 10.0, 13.0] {
                let jump = c.phase(b + 1e-9) - c.phase(b - 1e-9);
                assert!(jump.abs() < EPS, "{ease}: a jump of {jump} at {b}");
            }
        }
    }

    #[test]
    fn keys_take_effect_on_the_frame_containing_them() {
        // At 120 bpm and 30 fps a frame is 1/15 beat; beat 1.03 is in frame
        // 15, which starts on beat 1.
        let keys = [key(1.03, 1.0, Ease::Hold), key(4.0, 0.5, Ease::Hold)];
        let c = Clock::new(1.0, Some(&keys), &project());
        assert!((c.points[0].beat - 1.0).abs() < 1e-12);
    }

    #[test]
    fn rates_are_clamped_to_the_minimum() {
        let keys = [
            key(0.0, 1.0, ease("back_in")),
            key(4.0, MIN_RATE, Ease::LINEAR),
        ];
        let c = Clock::new(1.0, Some(&keys), &project());
        for k in 0..=40 {
            assert!(c.rate(f64::from(k) / 10.0) >= MIN_RATE);
        }
    }

    #[test]
    fn rate_paths() {
        let p = rate_path("compositing.opacity");
        assert_eq!(p, "modulation.compositing.opacity.source.rate");
        assert!(is_rate_path(&p));
        assert!(!is_rate_path("modulation.compositing.opacity.amount"));
        assert_eq!(
            modulator_field(&p),
            Some(("compositing.opacity", "source.rate"))
        );
    }
}
