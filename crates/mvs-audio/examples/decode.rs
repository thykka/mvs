//! Decodes audio files and prints what mvs sees: sample rate, length and peaks.
//!
//! `cargo run -p mvs-audio --example decode -- song.mp3 other.flac`

use std::path::Path;
use std::sync::atomic::AtomicBool;

use mvs_audio::decode::decode_file;
use mvs_audio::peaks::PeakOverview;

fn main() {
    for arg in std::env::args().skip(1) {
        match decode_file(Path::new(&arg), &AtomicBool::new(false), |_| {}) {
            Ok(a) => {
                let peaks = PeakOverview::build(&a);
                let lo = peaks.min.iter().copied().fold(0.0, f32::min);
                let hi = peaks.max.iter().copied().fold(0.0, f32::max);
                println!(
                    "{arg}: {} Hz, {} frames ({:.3} s), peaks {lo:.3}…{hi:.3}, first nonzero frame {:?}",
                    a.sample_rate,
                    a.frames(),
                    a.duration(),
                    a.left.iter().position(|&s| s != 0.0),
                );
            }
            Err(e) => println!("{e}"),
        }
    }
}
