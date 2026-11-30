//! Evaluating modulators (`features/modulation.md` → Sources, The chain,
//! Evaluation and state).
//!
//! Sources and the curve are stateless functions of the frame. Slew and
//! average keep state, held by [`ModulationState`] and stepped once per frame
//! like scripts. After a reset (a seek) or a change to a modulator's
//! stateful settings, a filter warms up by simulating the frames from
//! `t − warmup` to `t`; export steps from frame 0, so it's exact.

use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::PI;

use super::keyframes::{self, Key};
use super::params;
use super::rate::{Clock, rate_path};
use super::{AudioFeature, Average, Lfo, Modulator, Random, Shape, Slew, Source};
use crate::project::{Layer, LayerId, Project};
use crate::rng::SeededRng;
use crate::tempo::Tempo;
use crate::time::frame_time;

/// The analysis track, as modulation reads it.
pub trait AudioFeatures {
    /// The feature at frame `n`, in `0..=1`. Silence (0) where there's no
    /// analysis.
    fn feature(&self, n: u64, feature: &AudioFeature) -> f64;
}

/// No audio, or no analysis yet: every feature reads 0.
pub struct NoAudio;

impl AudioFeatures for NoAudio {
    fn feature(&self, _: u64, _: &AudioFeature) -> f64 {
        0.0
    }
}

/// Fractional part, in `[0, 1)` also for negative values.
fn fract(x: f64) -> f64 {
    let p = x - x.floor();
    if p >= 1.0 { 0.0 } else { p }
}

/// An LFO at fractional beat `beat`. The position in the period is
/// `beat / rate + phase`.
pub fn lfo_value(lfo: &Lfo, beat: f64) -> f64 {
    lfo_at(lfo, beat / lfo.rate)
}

/// An LFO at clock phase `x` (periods since beat 0, [`Clock::phase`]).
fn lfo_at(lfo: &Lfo, x: f64) -> f64 {
    let p = fract(x + lfo.phase);
    match lfo.shape {
        Shape::Sine => 0.5 + 0.5 * (2.0 * PI * p).sin(),
        Shape::Triangle => 1.0 - (2.0 * p - 1.0).abs(),
        Shape::Saw => p,
        Shape::ReverseSaw => 1.0 - p,
        Shape::Square => {
            if p < lfo.width {
                1.0
            } else {
                0.0
            }
        }
        Shape::Pulse => (-p * lfo.decay).exp(),
    }
}

/// The random value of step `k`, in `[0, 1)`.
fn random_step(seed: u64, k: i64) -> f64 {
    let mixed = SeededRng::new(k as u64).next_u64() ^ seed;
    SeededRng::new(mixed).next_f64()
}

/// Random at fractional beat `beat`: step `k = floor(beat / rate)`, gliding
/// to step `k + 1` with a cosine when smooth.
pub fn random_value(r: &Random, beat: f64) -> f64 {
    random_at(r, beat / r.rate)
}

/// Random at clock phase `x`: step `k = floor(x)`.
fn random_at(r: &Random, x: f64) -> f64 {
    let k = x.floor();
    let a = random_step(r.seed, k as i64);
    if !r.smooth {
        return a;
    }
    let b = random_step(r.seed, k as i64 + 1);
    let f = (1.0 - (PI * (x - k)).cos()) / 2.0;
    a + (b - a) * f
}

/// A source's value at frame `n`, in `0..=1`. `clock` gives LFO and random
/// their phase ([`Clock::of`]); audio ignores it.
pub fn source_value(
    source: &Source,
    clock: &Clock,
    project: &Project,
    audio: &dyn AudioFeatures,
    n: u64,
) -> f64 {
    let phase = || clock.phase(project.beat_at(frame_time(n, project.output.fps.max(1))));
    match source {
        Source::Audio(f) => audio.feature(n, f),
        Source::Lfo(lfo) => lfo_at(lfo, phase()),
        Source::Random(r) => random_at(r, phase()),
    }
}

/// What a filter's state was computed from. A change starts it fresh.
#[derive(Clone, Debug, PartialEq)]
struct Inputs {
    source: Source,
    slew: Slew,
    average: Average,
    fps: u32,
    tempo: Tempo,
    head: f64,
    /// The source's rate keys.
    rate: Option<Vec<Key>>,
}

impl Inputs {
    fn of(layer: &Layer, path: &str, m: &Modulator, project: &Project) -> Self {
        Self {
            rate: layer.keyframes.get(&rate_path(path)).cloned(),
            source: m.source.clone(),
            slew: m.slew.clone(),
            average: m.average.clone(),
            fps: project.output.fps.max(1),
            tempo: project.tempo.clone(),
            head: project.padding.head,
        }
    }
}

/// The slew and average state of one modulator.
#[derive(Clone, Debug)]
struct Filter {
    inputs: Inputs,
    /// The last frame stepped.
    last: u64,
    /// The slew output; `None` before the first frame.
    y: Option<f64>,
    /// The last `window` frames of slew output, when averaging.
    ring: VecDeque<f64>,
    window: usize,
    clock: Clock,
}

impl Filter {
    /// A filter stepped from `n − warmup` to `n`.
    fn warmed(
        layer: &Layer,
        path: &str,
        m: &Modulator,
        project: &Project,
        audio: &dyn AudioFeatures,
        n: u64,
    ) -> Self {
        let inputs = Inputs::of(layer, path, m, project);
        let fps = f64::from(inputs.fps);
        let window = if m.average.is_neutral() {
            0
        } else {
            ((m.average.window * fps).round() as usize).max(1)
        };
        let warmup = (m.warmup() * fps).ceil() as u64;
        let from = n.saturating_sub(warmup);
        let mut f = Self {
            inputs,
            last: from,
            y: None,
            ring: VecDeque::with_capacity(window),
            window,
            clock: Clock::of(layer, path, m, project),
        };
        f.run(m, project, audio, from, n);
        f
    }

    /// Steps frames `from..=to`.
    fn run(
        &mut self,
        m: &Modulator,
        project: &Project,
        audio: &dyn AudioFeatures,
        from: u64,
        to: u64,
    ) {
        let dt = 1.0 / f64::from(self.inputs.fps);
        for n in from..=to {
            let x = source_value(&m.source, &self.clock, project, audio, n);
            let y = match self.y {
                None => x,
                Some(y) => {
                    let tau = if x > y { m.slew.attack } else { m.slew.release };
                    if tau > 0.0 {
                        y + (x - y) * (1.0 - (-dt / tau).exp())
                    } else {
                        x
                    }
                }
            };
            self.y = Some(y);
            if self.window > 0 {
                if self.ring.len() == self.window {
                    self.ring.pop_front();
                }
                self.ring.push_back(y);
            }
        }
        self.last = to;
    }

    /// The slewed and averaged signal at the last frame stepped.
    fn output(&self) -> f64 {
        if self.window > 0 && !self.ring.is_empty() {
            self.ring.iter().sum::<f64>() / self.ring.len() as f64
        } else {
            self.y.unwrap_or(0.0)
        }
    }
}

/// One modulator's values at a frame, for the inspector's meter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// After the curve: 0…1, except where back and elastic overshoot.
    pub shaped: f64,
    /// The parameter's effective value.
    pub value: f64,
}

/// The effective value of a parameter with base value `base`.
pub fn apply(m: &Modulator, param: &params::Param, base: f64, shaped: f64) -> f64 {
    let push = if m.bipolar {
        2.0 * shaped - 1.0
    } else {
        shaped
    };
    param.clamp(base + m.amount * push)
}

/// The state of every stateful modulator in a render, by layer and
/// parameter path. One per frame pipeline.
#[derive(Default)]
pub struct ModulationState {
    filters: BTreeMap<(LayerId, String), Filter>,
}

impl ModulationState {
    /// Starts state fresh: the next step warms up.
    pub fn reset(&mut self) {
        self.filters.clear();
    }

    /// Advances every stateful modulator to frame `n`. A filter continues
    /// from its last frame when that's behind `n` by less than its warm-up
    /// (stepping any frames skipped in between), and warms up fresh
    /// otherwise.
    pub fn step(&mut self, project: &Project, audio: &dyn AudioFeatures, n: u64) {
        let mut live = BTreeMap::new();
        for layer in &project.layers {
            for (path, m) in &layer.modulation {
                if m.is_stateful() {
                    live.insert((layer.id, path.clone()), (layer, m));
                }
            }
        }
        self.filters.retain(|key, _| live.contains_key(key));
        for (key, (layer, m)) in live {
            let fps = f64::from(project.output.fps.max(1));
            let warmup = (m.warmup() * fps).ceil() as u64;
            let path = key.1.as_str();
            let same = |f: &Filter| f.inputs == Inputs::of(layer, path, m, project);
            match self.filters.get_mut(&key) {
                Some(f) if same(f) && f.last < n && n - f.last <= warmup.max(1) => {
                    let from = f.last + 1;
                    f.run(m, project, audio, from, n);
                }
                Some(f) if same(f) && f.last == n => {}
                _ => {
                    let f = Filter::warmed(layer, path, m, project, audio, n);
                    self.filters.insert(key, f);
                }
            }
        }
    }

    /// A modulator's output after the curve at frame `n` (see
    /// [`ModulationState::reading`]), for parameters this module can't
    /// look up itself: a script's, whose base value and range the script
    /// declares. Apply it with [`apply`].
    pub fn shaped(
        &self,
        layer: &Layer,
        path: &str,
        m: &Modulator,
        project: &Project,
        audio: &dyn AudioFeatures,
        n: u64,
    ) -> f64 {
        m.curve
            .apply(self.signal(layer, path, m, project, audio, n))
    }

    /// The signal entering the curve at frame `n`: the filter's output when
    /// it was stepped to `n` with these settings, else computed fresh.
    /// The source runs on its keyed rate, when `layer` has rate keys for it.
    fn signal(
        &self,
        layer: &Layer,
        path: &str,
        m: &Modulator,
        project: &Project,
        audio: &dyn AudioFeatures,
        n: u64,
    ) -> f64 {
        if !m.is_stateful() {
            let clock = Clock::of(layer, path, m, project);
            return source_value(&m.source, &clock, project, audio, n);
        }
        let key = (layer.id, path.to_owned());
        match self.filters.get(&key) {
            Some(f) if f.last == n && f.inputs == Inputs::of(layer, path, m, project) => f.output(),
            _ => Filter::warmed(layer, path, m, project, audio, n).output(),
        }
    }

    /// A modulated parameter's reading at frame `n`; `None` when `path`
    /// isn't modulated or isn't modulatable. Keys give the base value and
    /// the amount, as in [`ModulationState::effective`].
    pub fn reading(
        &self,
        project: &Project,
        audio: &dyn AudioFeatures,
        layer: &Layer,
        path: &str,
        n: u64,
    ) -> Option<Reading> {
        let m = layer.modulation.get(path)?;
        let param = params::find(&layer.content, path)?;
        let base = match layer.keyframes.get(path) {
            Some(keys) => keyframes::value_at(keys, project, n)
                .and_then(|v| v.as_number())
                .map(|v| param.clamp(v)),
            None => None,
        };
        let base = base.or_else(|| params::value(layer, path))?;
        let shaped = self.shaped(layer, path, m, project, audio, n);
        let m = keyed(layer, path, m, project, n);
        Some(Reading {
            shaped,
            value: apply(&m, param, base, shaped),
        })
    }

    /// The project with every keyed parameter at its keyed value and every
    /// modulated one at its effective value, at frame `n`: keys give the
    /// base value (and a modulator's amount), and modulation adds to it.
    /// Borrowed, at no cost, when nothing is keyed or modulated.
    pub fn effective<'p>(
        &self,
        project: &'p Project,
        audio: &dyn AudioFeatures,
        n: u64,
    ) -> Cow<'p, Project> {
        if project
            .layers
            .iter()
            .all(|l| l.modulation.is_empty() && l.keyframes.is_empty())
        {
            return Cow::Borrowed(project);
        }
        let mut out = project.clone();
        for layer in &mut out.layers {
            keyframes::resolve(layer, project, n);
            if layer.modulation.is_empty() {
                continue;
            }
            let mods = std::mem::take(&mut layer.modulation);
            for (path, m) in &mods {
                let Some(param) = params::find(&layer.content, path) else {
                    continue;
                };
                let shaped = self.shaped(layer, path, m, project, audio, n);
                let m = keyed(layer, path, m, project, n);
                if let Some(v) = params::slot(layer, path) {
                    *v = apply(&m, param, *v, shaped);
                }
            }
            layer.modulation = mods;
        }
        Cow::Owned(out)
    }
}

/// `m` with its keyed amount at frame `n`; borrowed when it isn't keyed.
/// Only the amount: the filter keeps stepping whatever it is, so a
/// modulator keyed to 0 doesn't jump when it comes back.
pub fn keyed<'m>(
    layer: &Layer,
    path: &str,
    m: &'m Modulator,
    project: &Project,
    n: u64,
) -> Cow<'m, Modulator> {
    let amount = keyframes::amount_at(layer, path, m.amount, project, n);
    if amount == m.amount {
        Cow::Borrowed(m)
    } else {
        Cow::Owned(Modulator {
            amount,
            ..m.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modulation::{AudioFeature, Curve, default_seed};
    use crate::project::{Content, ImageContent};

    const FPS: u32 = 30;

    fn project() -> Project {
        let mut p = Project::default();
        p.output.fps = FPS;
        let id = p.alloc_layer_id();
        p.layers.push(Layer::new(
            id,
            "a",
            1,
            Content::Image(ImageContent::default()),
        ));
        p
    }

    /// An audio feature that's a step: 0 before frame 30, 1 from it.
    struct Step;
    impl AudioFeatures for Step {
        fn feature(&self, n: u64, _: &AudioFeature) -> f64 {
            if n >= 30 { 1.0 } else { 0.0 }
        }
    }

    /// A deterministic, busy audio feature.
    struct Busy;
    impl AudioFeatures for Busy {
        fn feature(&self, n: u64, _: &AudioFeature) -> f64 {
            ((n as f64 * 0.37).sin() * (n as f64 * 0.011).cos()).abs()
        }
    }

    fn plain(source: &Source) -> Clock {
        let rate = crate::modulation::rate::source_rate(source).unwrap_or(1.0);
        Clock::new(rate, None, &project())
    }

    fn modulated(p: &mut Project, path: &str, m: Modulator) {
        p.layers[0].modulation.insert(path.into(), m);
    }

    fn opacity_at(state: &ModulationState, p: &Project, audio: &dyn AudioFeatures, n: u64) -> f64 {
        state.effective(p, audio, n).layers[0].compositing.opacity
    }

    #[test]
    fn slew_step_response_follows_attack_and_release() {
        let mut p = project();
        p.layers[0].compositing.opacity = 0.0;
        let mut m = Modulator::new(Source::Audio(AudioFeature::Bass), 1.0);
        m.slew = Slew {
            attack: 0.1,
            release: 0.5,
        };
        modulated(&mut p, "compositing.opacity", m);
        let mut s = ModulationState::default();
        let mut at = |n| {
            s.step(&p, &Step, n);
            opacity_at(&s, &p, &Step, n)
        };
        for n in 0..30 {
            assert_eq!(at(n), 0.0);
        }
        // One time constant (3 frames at 30 fps) after the step: 1 − 1/e.
        let mut v = 0.0;
        for n in 30..33 {
            v = at(n);
        }
        let expected = 1.0 - (-1.0f64).exp();
        assert!((v - expected).abs() < 1e-9, "{v} vs {expected}");
        // Release is slower: feed silence from a settled 1.0.
        let mut q = project();
        let mut m = Modulator::new(Source::Audio(AudioFeature::Bass), 1.0);
        m.slew = Slew {
            attack: 0.0,
            release: 0.5,
        };
        modulated(&mut q, "compositing.opacity", m);
        q.layers[0].compositing.opacity = 0.0;
        struct Fall;
        impl AudioFeatures for Fall {
            fn feature(&self, n: u64, _: &AudioFeature) -> f64 {
                if n < 30 { 1.0 } else { 0.0 }
            }
        }
        let mut s = ModulationState::default();
        let mut v = 0.0;
        for n in 0..45 {
            s.step(&q, &Fall, n);
            v = opacity_at(&s, &q, &Fall, n);
        }
        // 15 frames = one release time constant.
        assert!((v - (-1.0f64).exp()).abs() < 1e-9, "{v}");
    }

    #[test]
    fn moving_average_is_the_mean_of_the_window() {
        let mut p = project();
        p.layers[0].compositing.opacity = 0.0;
        let mut m = Modulator::new(Source::Audio(AudioFeature::Bass), 1.0);
        m.average.window = 10.0 / f64::from(FPS);
        modulated(&mut p, "compositing.opacity", m);
        let mut s = ModulationState::default();
        let mut values = Vec::new();
        for n in 0..45 {
            s.step(&p, &Step, n);
            values.push(opacity_at(&s, &p, &Step, n));
        }
        assert_eq!(values[29], 0.0);
        assert!((values[30] - 0.1).abs() < 1e-12);
        assert!((values[34] - 0.5).abs() < 1e-12);
        assert!((values[39] - 1.0).abs() < 1e-12);
    }

    #[test]
    fn unipolar_and_bipolar_mapping() {
        let mut p = project();
        p.layers[0].compositing.transform.rotation = 10.0;
        let lfo = Lfo {
            shape: Shape::Saw,
            ..Lfo::default()
        };
        let mut m = Modulator::new(Source::Lfo(lfo), 30.0);
        m.bipolar = false;
        modulated(&mut p, "compositing.transform.rotation", m.clone());
        let s = ModulationState::default();
        // 120 bpm at 30 fps: frame 0 is beat 0, frame 7.5 would be beat 0.5.
        let rot = |p: &Project, n| {
            s.effective(p, &NoAudio, n).layers[0]
                .compositing
                .transform
                .rotation
        };
        assert!((rot(&p, 0) - 10.0).abs() < 1e-9);
        assert!((rot(&p, 3) - (10.0 + 30.0 * 0.2)).abs() < 1e-9);
        m.bipolar = true;
        modulated(&mut p, "compositing.transform.rotation", m);
        assert!((rot(&p, 0) - (10.0 - 30.0)).abs() < 1e-9);
        assert!((rot(&p, 3) - (10.0 + 30.0 * (0.4 - 1.0))).abs() < 1e-9);
    }

    #[test]
    fn bipolar_sine_on_rotation_swings_both_ways() {
        // Acceptance: base 0°, amount 30° swings between −30° and +30°.
        let mut p = project();
        modulated(
            &mut p,
            "compositing.transform.rotation",
            Modulator::new(Source::Lfo(Lfo::default()), 30.0),
        );
        let s = ModulationState::default();
        let all: Vec<f64> = (0..60)
            .map(|n| {
                s.effective(&p, &NoAudio, n).layers[0]
                    .compositing
                    .transform
                    .rotation
            })
            .collect();
        let max = all.iter().cloned().fold(f64::MIN, f64::max);
        let min = all.iter().cloned().fold(f64::MAX, f64::min);
        assert!(
            (max - 30.0).abs() < 0.5 && (min + 30.0).abs() < 0.5,
            "{min}…{max}"
        );
    }

    #[test]
    fn effective_values_are_clamped() {
        let mut p = project();
        p.layers[0].compositing.opacity = 0.8;
        let m = Modulator::new(
            Source::Lfo(Lfo {
                shape: Shape::Square,
                ..Lfo::default()
            }),
            0.5,
        );
        modulated(
            &mut p,
            "compositing.opacity",
            Modulator {
                bipolar: false,
                ..m
            },
        );
        let s = ModulationState::default();
        assert_eq!(opacity_at(&s, &p, &NoAudio, 0), 1.0);
    }

    #[test]
    fn lfo_phase_follows_beats_and_first_beat_offset() {
        let mut p = project();
        p.tempo.bpm = 120.0;
        p.tempo.first_beat = 0.25;
        p.padding.head = 0.5;
        let pulse = Lfo {
            shape: Shape::Pulse,
            ..Lfo::default()
        };
        let src = Source::Lfo(pulse);
        // Beat k is at project time 0.75 + 0.5k s: at 40 fps, frame 30 + 20k.
        p.output.fps = 40;
        for k in 0..4 {
            let n = 30 + 20 * k;
            assert!(
                (source_value(&src, &plain(&src), &p, &NoAudio, n) - 1.0).abs() < 1e-9,
                "beat {k}"
            );
            assert!(source_value(&src, &plain(&src), &p, &NoAudio, n + 10) < 0.2);
        }
        // Phase shifts the period.
        let half = Source::Lfo(Lfo {
            shape: Shape::Saw,
            phase: 0.5,
            ..Lfo::default()
        });
        assert!((source_value(&half, &plain(&half), &p, &NoAudio, 30) - 0.5).abs() < 1e-9);
        // Rate 4 beats: the saw climbs a quarter per beat.
        let slow = Source::Lfo(Lfo {
            shape: Shape::Saw,
            rate: 4.0,
            ..Lfo::default()
        });
        assert!((source_value(&slow, &plain(&slow), &p, &NoAudio, 50) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn lfo_shapes() {
        let l = |shape| Lfo {
            shape,
            ..Lfo::default()
        };
        assert!((lfo_value(&l(Shape::Sine), 0.25) - 1.0).abs() < 1e-12);
        assert!((lfo_value(&l(Shape::Triangle), 0.5) - 1.0).abs() < 1e-12);
        assert_eq!(lfo_value(&l(Shape::Triangle), 0.0), 0.0);
        assert_eq!(lfo_value(&l(Shape::ReverseSaw), 0.0), 1.0);
        assert!((lfo_value(&l(Shape::ReverseSaw), 0.25) - 0.75).abs() < 1e-12);
        assert_eq!(lfo_value(&l(Shape::Square), 0.4), 1.0);
        assert_eq!(lfo_value(&l(Shape::Square), 0.6), 0.0);
        let narrow = Lfo {
            shape: Shape::Square,
            width: 0.25,
            ..Lfo::default()
        };
        assert_eq!(lfo_value(&narrow, 0.3), 0.0);
        assert_eq!(lfo_value(&l(Shape::Pulse), 3.0), 1.0);
        assert!((lfo_value(&l(Shape::Pulse), 0.5) - (-2.5f64).exp()).abs() < 1e-12);
        // Before the first beat, the phase still runs forward.
        assert!((lfo_value(&l(Shape::Saw), -0.25) - 0.75).abs() < 1e-12);
    }

    #[test]
    fn random_changes_exactly_at_step_boundaries_and_is_seeded() {
        let r = Random {
            rate: 1.0,
            seed: 42,
            smooth: false,
        };
        let at = |beat| random_value(&r, beat);
        for k in 0..20 {
            let b = f64::from(k);
            assert_eq!(at(b), at(b + 0.999), "within beat {k}");
            assert_ne!(at(b), at(b + 1.0), "across beat {k}");
            assert!((0.0..1.0).contains(&at(b)));
        }
        let again = Random {
            rate: 1.0,
            seed: 42,
            smooth: false,
        };
        assert_eq!(random_value(&again, 5.5), at(5.5));
        let other = Random { seed: 43, ..again };
        assert_ne!(random_value(&other, 5.5), at(5.5));
        // Rate 0.5: two steps per beat.
        let fast = Random {
            rate: 0.5,
            ..r.clone()
        };
        assert_ne!(random_value(&fast, 0.0), random_value(&fast, 0.5));
    }

    #[test]
    fn smooth_random_glides_between_steps() {
        let hold = Random {
            rate: 1.0,
            seed: 9,
            smooth: false,
        };
        let glide = Random {
            smooth: true,
            ..hold.clone()
        };
        assert_eq!(random_value(&glide, 3.0), random_value(&hold, 3.0));
        let (a, b) = (random_value(&hold, 3.0), random_value(&hold, 4.0));
        assert!((random_value(&glide, 3.5) - (a + b) / 2.0).abs() < 1e-12);
        assert!(
            (random_value(&glide, 3.999_999) - b).abs() < 1e-6,
            "continuous at the next step"
        );
    }

    #[test]
    fn unmodulated_projects_are_borrowed() {
        let p = project();
        let s = ModulationState::default();
        assert!(matches!(s.effective(&p, &NoAudio, 5), Cow::Borrowed(_)));
    }

    #[test]
    fn unknown_paths_are_ignored() {
        let mut p = project();
        modulated(
            &mut p,
            "content.size",
            Modulator::new(Source::Lfo(Lfo::default()), 1.0),
        );
        let s = ModulationState::default();
        assert_eq!(s.effective(&p, &NoAudio, 3).layers[0], p.layers[0]);
    }

    #[test]
    fn reading_reports_shaped_and_value() {
        let mut p = project();
        p.layers[0].compositing.opacity = 0.2;
        let mut m = Modulator::new(
            Source::Lfo(Lfo {
                shape: Shape::Saw,
                ..Lfo::default()
            }),
            0.5,
        );
        m.bipolar = false;
        m.curve = Curve {
            invert: true,
            ..Curve::default()
        };
        modulated(&mut p, "compositing.opacity", m);
        let s = ModulationState::default();
        let r = s
            .reading(&p, &NoAudio, &p.layers[0], "compositing.opacity", 3)
            .unwrap();
        assert!((r.shaped - 0.8).abs() < 1e-9);
        assert!((r.value - 0.6).abs() < 1e-9);
        assert!(
            s.reading(&p, &NoAudio, &p.layers[0], "compositing.transform.x", 3)
                .is_none()
        );
    }

    #[test]
    fn skipped_frames_are_stepped_and_drawing_unstepped_frames_warms_up() {
        let mut p = project();
        let mut m = Modulator::new(Source::Audio(AudioFeature::Bass), 1.0);
        m.slew = Slew {
            attack: 0.2,
            release: 0.3,
        };
        m.average.window = 0.2;
        modulated(&mut p, "compositing.opacity", m);
        p.layers[0].compositing.opacity = 0.0;
        let mut continuous = ModulationState::default();
        for n in 0..=100 {
            continuous.step(&p, &Busy, n);
        }
        let want = opacity_at(&continuous, &p, &Busy, 100);
        let mut skipping = ModulationState::default();
        for n in (0..=100).step_by(7).chain([100]) {
            skipping.step(&p, &Busy, n);
        }
        assert_eq!(
            opacity_at(&skipping, &p, &Busy, 100),
            want,
            "skipped frames are stepped"
        );
        let fresh = ModulationState::default();
        assert!((opacity_at(&fresh, &p, &Busy, 100) - want).abs() < 1e-2);
    }

    #[test]
    fn changed_settings_start_fresh() {
        let mut p = project();
        let mut m = Modulator::new(Source::Audio(AudioFeature::Bass), 1.0);
        m.slew = Slew {
            attack: 1.0,
            release: 1.0,
        };
        modulated(&mut p, "compositing.opacity", m.clone());
        p.layers[0].compositing.opacity = 0.0;
        let mut s = ModulationState::default();
        for n in 0..40 {
            s.step(&p, &Step, n);
        }
        m.slew = Slew::default();
        m.average.window = 0.1;
        modulated(&mut p, "compositing.opacity", m);
        s.step(&p, &Step, 40);
        assert_eq!(opacity_at(&s, &p, &Step, 40), 1.0);
        // Removed modulators drop their state.
        p.layers[0].modulation.clear();
        s.step(&p, &Step, 41);
        assert!(s.filters.is_empty());
    }

    #[test]
    fn default_seed_is_stable() {
        assert_eq!(default_seed(5, "x"), default_seed(5, "x"));
    }
}
