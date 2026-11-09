//! Guardrail #5 (analysis side): analysis tracks computed from the same
//! samples hash identically, whatever the thread count, and every stored
//! frame equals a fresh single-frame computation (what preview and export
//! call).

use std::sync::atomic::{AtomicBool, AtomicU64};

use mvs_audio::DecodedAudio;
use mvs_audio::analysis::{AnalysisParams, AnalysisTrack, Analyzer, FrameFeatures};
use mvs_core::determinism::hash_bytes;
use mvs_core::project::Analysis;
use mvs_core::rng::SeededRng;

const RATE: u32 = 44_100;

fn audio() -> DecodedAudio {
    let mut rng = SeededRng::new(7);
    let n = 2 * RATE as usize;
    let left: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            let tone = 0.4 * (t * 110.0 * std::f64::consts::TAU).sin();
            (tone + 0.2 * (rng.next_f64() - 0.5)) as f32
        })
        .collect();
    let right = left.iter().map(|s| s * 0.5).collect();
    DecodedAudio::new(RATE, left, right)
}

fn params() -> AnalysisParams {
    AnalysisParams {
        fps: 60,
        head: 0.5,
        frames: 180,
        crossovers: Analysis::default(),
    }
}

fn hash(track: &AnalysisTrack) -> u64 {
    let mut bytes = Vec::new();
    track.frames.iter().for_each(|f| f.write_bytes(&mut bytes));
    hash_bytes(&bytes)
}

#[test]
fn analysis_track_is_deterministic() {
    let audio = audio();
    let p = params();
    let run = |threads| {
        AnalysisTrack::compute(
            &audio,
            &p,
            threads,
            &AtomicBool::new(false),
            &AtomicU64::new(0),
        )
        .expect("not cancelled")
    };
    let a = run(1);
    assert_eq!(hash(&a), hash(&run(1)), "two runs hash identically");
    assert_eq!(hash(&a), hash(&run(3)), "thread count changes nothing");

    let mut analyzer = Analyzer::new(RATE);
    for n in [0, 29, 30, 31, 100, 179] {
        assert_eq!(a.get(n), analyzer.features(&audio, &p, n), "frame {n}");
    }
    assert_eq!(a.get(0), FrameFeatures::default(), "head padding is silent");
    assert!(a.get(100).bass > 0.5, "the tone reads as bass");
}
