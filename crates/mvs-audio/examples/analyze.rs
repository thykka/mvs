//! Times the analysis track at 60 fps and prints a few frames.
//!
//! `cargo run --release -p mvs-audio --example analyze -- song.mp3 other.flac`
//! A number instead of a path analyzes that many minutes of synthetic noise.

// Wall-clock time is only used to report how long the analysis took.
#![allow(clippy::disallowed_methods)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Instant;

use mvs_audio::DecodedAudio;
use mvs_audio::analysis::{AnalysisParams, AnalysisTrack};
use mvs_audio::decode::decode_file;
use mvs_core::project::Project;
use mvs_core::rng::SeededRng;

fn main() {
    let mut project = Project::default();
    project.output.fps = 60;
    for arg in std::env::args().skip(1) {
        let audio = match arg.parse::<f64>() {
            Ok(minutes) => {
                let mut rng = SeededRng::new(1);
                let n = (minutes * 60.0 * 48_000.0) as usize;
                let left: Vec<f32> = (0..n).map(|_| (rng.next_f64() - 0.5) as f32).collect();
                DecodedAudio::new(48_000, left.clone(), left)
            }
            Err(_) => match decode_file(Path::new(&arg), &AtomicBool::new(false), |_| {}) {
                Ok(a) => a,
                Err(e) => {
                    println!("{e}");
                    continue;
                }
            },
        };
        let params = AnalysisParams::for_project(&project, audio.duration());
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let start = Instant::now();
        let track = AnalysisTrack::compute(
            &audio,
            &params,
            threads,
            &AtomicBool::new(false),
            &AtomicU64::new(0),
        )
        .expect("not cancelled");
        println!(
            "{arg}: {} frames in {:.2?} on {threads} threads",
            track.frames.len(),
            start.elapsed()
        );
        let step = (track.frames.len() / 5).max(1);
        for n in (0..track.frames.len()).step_by(step) {
            let f = track.get(n as u64);
            println!(
                "  frame {n}: rms {:.2} bass {:.2} mid {:.2} treble {:.2}",
                f.rms, f.bass, f.mid, f.treble
            );
        }
    }
}
