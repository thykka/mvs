//! Tier 1 tests for modulation (`features/modulation.md`): guardrail #16
//! (seek equivalence) and the acceptance criteria that don't need a GPU.

use mvs_core::modulation::rate::{Clock, rate_path};
use mvs_core::modulation::{
    AudioFeature, AudioFeatures, Ease, Key, KeyValue, Lfo, ModulationState, Modulator, NoAudio,
    Random, Shape, Slew, Source,
};
use mvs_core::project::{Content, ImageContent, Layer, Project};
use mvs_core::testkit::seek::check_seek_within;
use mvs_core::time::frame_time;

const FPS: u32 = 30;

/// A deterministic stand-in for an analysis track: busy, with silent gaps.
struct Track;

impl AudioFeatures for Track {
    fn feature(&self, n: u64, feature: &AudioFeature) -> f64 {
        let x = n as f64;
        let k = match feature {
            AudioFeature::Bass => 0.21,
            AudioFeature::Treble => 0.93,
            _ => 0.47,
        };
        let gate = if (n / 45) % 4 == 3 { 0.0 } else { 1.0 };
        gate * ((x * k).sin() * (x * 0.013).cos()).abs()
    }
}

fn project(mods: Vec<(&str, Modulator)>) -> Project {
    let mut p = Project::default();
    p.output.fps = FPS;
    p.tempo.bpm = 128.0;
    p.tempo.first_beat = 0.234;
    p.padding.head = 1.5;
    let id = p.alloc_layer_id();
    let mut layer = Layer::new(id, "a", 1, Content::Image(ImageContent::default()));
    layer.compositing.opacity = 0.0;
    for (path, m) in mods {
        layer.modulation.insert(path.into(), m);
    }
    p.layers.push(layer);
    p
}

/// Every modulated value of the project at frame `n`, divided by its
/// modulator's amount: the shaped signal's share of it, so one tolerance fits
/// all.
fn values(state: &ModulationState, p: &Project, n: u64) -> Vec<f64> {
    let e = state.effective(p, &Track, n);
    let l = &e.layers[0];
    let amount = |path: &str| l.modulation.get(path).map_or(1.0, |m| m.amount);
    vec![
        l.compositing.opacity / amount("compositing.opacity"),
        l.compositing.transform.x / amount("compositing.transform.x"),
        l.compositing.transform.rotation / amount("compositing.transform.rotation"),
    ]
}

/// Five time constants leave `e^−5 ≈ 0.0067` of a slew's starting error.
const EPS: f64 = 0.01;

fn stateful_project() -> Project {
    let mut bass = Modulator::new(Source::Audio(AudioFeature::Bass), 1.0);
    bass.slew = Slew {
        attack: 0.01,
        release: 0.25,
    };
    bass.average.window = 0.3;
    let mut band = Modulator::new(
        Source::Audio(AudioFeature::Band {
            lo_hz: 60.0,
            hi_hz: 120.0,
        }),
        200.0,
    );
    band.slew = Slew {
        attack: 0.5,
        release: 1.5,
    };
    let mut lfo = Modulator::new(Source::Lfo(Lfo::default()), 30.0);
    lfo.average.window = 1.0;
    project(vec![
        ("compositing.opacity", bass),
        ("compositing.transform.x", band),
        ("compositing.transform.rotation", lfo),
    ])
}

/// #16: after a seek to frame N, warming up matches a continuous run from 0.
#[test]
fn seek_warmup_matches_a_continuous_run() {
    let p = stateful_project();
    let longest = p.layers[0]
        .modulation
        .values()
        .map(Modulator::warmup)
        .fold(0.0, f64::max);
    let warmup = (longest * f64::from(FPS)).ceil() as u32;
    let step = |s: &mut ModulationState, n: u32| {
        s.step(&p, &Track, u64::from(n));
        values(s, &p, u64::from(n))
    };
    for frame in [0, 7, warmup, warmup + 1, 400, 1234] {
        check_seek_within(ModulationState::default, frame, warmup, step, EPS).unwrap();
    }
}

/// The pipeline's own seek: a reset, then one step at the target.
#[test]
fn reset_then_step_matches_a_continuous_run() {
    let p = stateful_project();
    let mut continuous = ModulationState::default();
    let mut seeked = ModulationState::default();
    for n in 0..=900u64 {
        continuous.step(&p, &Track, n);
        if n % 150 == 149 {
            seeked.reset();
            seeked.step(&p, &Track, n);
            let (c, s) = (values(&continuous, &p, n), values(&seeked, &p, n));
            for (a, b) in c.iter().zip(&s) {
                assert!((a - b).abs() < EPS, "frame {n}: {c:?} vs {s:?}");
            }
        }
    }
}

/// #16 with keys (`keyframes.md` → Guardrails): the slewed bass modulator's
/// amount rests at 0, then is keyed up over 8 beats. Its filter keeps
/// stepping while the amount is 0, so a seek matches a continuous run.
#[test]
fn keyed_amount_seeks_like_a_continuous_run() {
    let mut p = stateful_project();
    let key = |beat, v, ease| Key {
        beat,
        value: KeyValue::Number(v),
        ease,
    };
    p.layers[0].keyframes.insert(
        "modulation.compositing.opacity.amount".into(),
        vec![key(8.0, 0.0, Ease::LINEAR), key(16.0, 1.0, Ease::Hold)],
    );
    let mut continuous = ModulationState::default();
    let mut seeked = ModulationState::default();
    let mut moved = false;
    for n in 0..=900u64 {
        continuous.step(&p, &Track, n);
        if n % 50 == 49 {
            seeked.reset();
            seeked.step(&p, &Track, n);
            let (c, s) = (values(&continuous, &p, n), values(&seeked, &p, n));
            moved |= c[0] > 0.0;
            for (a, b) in c.iter().zip(&s) {
                assert!((a - b).abs() < EPS, "frame {n}: {c:?} vs {s:?}");
            }
        }
    }
    assert!(moved, "the keyed amount comes up");
    // Before beat 8, the amount is 0: opacity stays at its base.
    assert_eq!(values(&continuous, &p, 30)[0], 0.0);
}

/// #16 with a keyed rate (`keyframes.md` → Guardrails): the averaged LFO on
/// rotation speeds up from 2 beats to 1/4 over 16 beats. A seek matches a
/// continuous run.
#[test]
fn keyed_rate_seeks_like_a_continuous_run() {
    let mut p = stateful_project();
    let key = |beat, v, ease| Key {
        beat,
        value: KeyValue::Number(v),
        ease,
    };
    p.layers[0].keyframes.insert(
        rate_path("compositing.transform.rotation"),
        vec![key(4.0, 2.0, Ease::LINEAR), key(20.0, 0.25, Ease::LINEAR)],
    );
    let mut continuous = ModulationState::default();
    let mut seeked = ModulationState::default();
    for n in 0..=900u64 {
        continuous.step(&p, &Track, n);
        if n % 50 == 49 {
            seeked.reset();
            seeked.step(&p, &Track, n);
            let (c, s) = (values(&continuous, &p, n), values(&seeked, &p, n));
            for (a, b) in c.iter().zip(&s) {
                assert!((a - b).abs() < EPS, "frame {n}: {c:?} vs {s:?}");
            }
        }
    }
}

/// Acceptance: a pulse LFO keyed from 1 beat to 1/4 over 8 bars speeds up
/// smoothly. Its phase gains `∫ 4^(b/32) db = 96 / ln 4` periods over the
/// ramp, and every period is shorter than the one before.
#[test]
fn keyed_rate_speeds_a_pulse_up_smoothly() {
    let lfo = Lfo {
        shape: Shape::Pulse,
        ..Lfo::default()
    };
    let mut m = Modulator::new(Source::Lfo(lfo), 1.0);
    m.bipolar = false;
    let mut p = project(vec![("compositing.opacity", m)]);
    // Keys on frame starts: 120 bpm at 30 fps, beat 0 on frame 0.
    p.tempo.bpm = 120.0;
    p.tempo.first_beat = 0.0;
    p.padding.head = 0.0;
    let key = |beat, v| Key {
        beat,
        value: KeyValue::Number(v),
        ease: Ease::LINEAR,
    };
    let path = rate_path("compositing.opacity");
    let keys = vec![key(16.0, 1.0), key(48.0, 0.25)];
    let clock = Clock::new(1.0, Some(&keys), &p);
    let gained = clock.phase(48.0) - clock.phase(16.0);
    let want = 96.0 / 4f64.ln();
    assert!((gained - want).abs() < 1e-6, "{gained} vs {want}");
    // Period starts, where the phase crosses an integer, found on a fine grid.
    let mut starts = Vec::new();
    let mut beat = 16.0;
    while beat < 48.0 {
        let next = beat + 1e-3;
        if clock.phase(next).floor() > clock.phase(beat).floor() {
            starts.push(next);
        }
        beat = next;
    }
    let periods: Vec<f64> = starts.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(
        periods.windows(2).all(|w| w[1] <= w[0] + 2e-3),
        "{periods:?}"
    );
    // The pipeline uses the keyed clock: the pulse peaks on period starts.
    p.layers[0].keyframes.insert(path, keys);
    let s = ModulationState::default();
    let fps = f64::from(FPS);
    let mut peaks = 0;
    for n in 0..1200u64 {
        let b = p.beat_at(frame_time(n, FPS));
        let v = values(&s, &p, n)[0];
        let x = clock.phase(b);
        assert!(
            (v - (-(x - x.floor()) * 5.0).exp()).abs() < 1e-9,
            "frame {n}: {v}"
        );
        peaks += usize::from(v > (-5.0 * 2.0 / fps).exp());
    }
    assert!(peaks > 0);
}

/// Acceptance: a pulse LFO at rate 1 hits exactly on the beat grid.
#[test]
fn pulse_hits_the_beat_grid() {
    let lfo = Lfo {
        shape: Shape::Pulse,
        ..Lfo::default()
    };
    let mut m = Modulator::new(Source::Lfo(lfo), 1.0);
    m.bipolar = false;
    let mut p = project(vec![("compositing.opacity", m)]);
    // 120 bpm at 30 fps: a beat every 15 frames, beat 0 at 0.5 s + 1.5 s head.
    p.tempo.bpm = 120.0;
    p.tempo.first_beat = 0.5;
    let s = ModulationState::default();
    for n in 0..300u64 {
        let on_beat = n >= 60 && (n - 60) % 15 == 0 || n < 60 && (60 - n) % 15 == 0;
        let v = values(&s, &p, n)[0];
        assert_eq!(v == 1.0, on_beat, "frame {n} (beat {:.3}): {v}", {
            p.beat_at(frame_time(n, FPS))
        });
    }
}

/// Acceptance: random at rate 1 changes once per beat, and the same seed
/// gives the same pattern.
#[test]
fn random_changes_once_per_beat_and_repeats_by_seed() {
    let r = |seed| {
        let mut m = Modulator::new(
            Source::Random(Random {
                rate: 1.0,
                seed,
                smooth: false,
            }),
            1.0,
        );
        m.bipolar = false;
        project(vec![("compositing.opacity", m)])
    };
    let mut p = r(5);
    p.tempo.bpm = 120.0;
    p.tempo.first_beat = 0.0;
    p.padding.head = 0.0;
    let s = ModulationState::default();
    let series: Vec<f64> = (0..150).map(|n| values(&s, &p, n)[0]).collect();
    let changes: Vec<usize> = (1..series.len())
        .filter(|&i| series[i] != series[i - 1])
        .collect();
    let beats: Vec<usize> = (1..150).filter(|i| i % 15 == 0).collect();
    assert_eq!(changes, beats);
    let mut q = r(5);
    q.tempo = p.tempo.clone();
    q.padding = p.padding.clone();
    let again: Vec<f64> = (0..150).map(|n| values(&s, &q, n)[0]).collect();
    assert_eq!(series, again);
}

/// Acceptance: a project without modulators is passed through untouched.
#[test]
fn no_modulators_no_cost() {
    let p = project(vec![]);
    let mut s = ModulationState::default();
    s.step(&p, &NoAudio, 10);
    assert!(std::ptr::eq(&*s.effective(&p, &NoAudio, 10), &p));
}
