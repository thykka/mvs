//! Exports a project without the app, on a headless GPU:
//! `cargo run --release -p mvs-export --example export -- project.mvs.json out.mp4 [x264|nvenc]`.
//! Uses `ffmpeg` from PATH; without an encoder argument, NVENC if ffmpeg
//! lists it, x264 otherwise.

// Wall-clock time only reports how long the export took; and as a tool that
// owns its process, it opens its own GPU device (guardrail #18).
#![allow(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::{Duration, Instant};

use mvs_audio::analysis::{AnalysisParams, AnalysisTrack};
use mvs_audio::data::AudioData;
use mvs_audio::decode::decode_file;
use mvs_core::media_path;
use mvs_core::project::{Encoder, file};
use mvs_export::ffmpeg::detect;
use mvs_export::job::{ExportJob, ExportRequest, Outcome, Target};
use mvs_render::gpu::Gpu;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [project_path, output, rest @ ..] = args.as_slice() else {
        return Err("usage: export project.mvs.json out.mp4 [x264|nvenc]".into());
    };
    let project_path = std::path::absolute(project_path).map_err(|e| e.to_string())?;
    let base_dir = project_path
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let loaded = file::load_file(&project_path).map_err(|e| e.to_string())?;
    for w in &loaded.warnings {
        eprintln!("warning: {w}");
    }
    let project = loaded.project;

    // The audio's length, and the samples and analysis that audio
    // modulators and scripts read.
    let (audio_len, audio) = match &project.audio {
        Some(a) => {
            let path = media_path::resolve(&base_dir.to_string_lossy(), &a.path);
            let audio = decode_file(Path::new(&path), &AtomicBool::new(false), |_| {})
                .map_err(|e| e.to_string())?;
            let params = AnalysisParams::for_project(&project, audio.duration());
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let track = AnalysisTrack::compute(
                &audio,
                &params,
                threads,
                &AtomicBool::new(false),
                &AtomicU64::new(0),
            )
            .ok_or("analysis was cancelled")?;
            let len = audio.duration();
            let data = AudioData {
                track: Some(Arc::new(track)),
                decoded: Some(Arc::new(audio)),
            };
            (len, data)
        }
        None => (0.0, AudioData::silent()),
    };
    let ffmpeg = detect(Path::new("ffmpeg"))?;
    let encoder = match rest.first().map(String::as_str) {
        Some("x264") => Encoder::X264,
        Some("nvenc") => Encoder::Nvenc,
        Some(other) => return Err(format!("unknown encoder {other}")),
        None if ffmpeg.nvenc => Encoder::Nvenc,
        None => Encoder::X264,
    };
    let request_quality = project.export.quality;
    let request = ExportRequest {
        project,
        base_dir,
        audio_len,
        audio,
        output: PathBuf::from(output),
        ffmpeg: ffmpeg.path,
        target: Target::Video {
            encoder,
            quality: request_quality,
        },
    };
    let gpu = Gpu::headless()?;
    let start = Instant::now();
    let job = ExportJob::spawn(gpu.device.clone(), gpu.queue.clone(), request);
    let result = loop {
        if let Some(result) = job.poll() {
            break result;
        }
        eprint!("\r{} / {} frames", job.written(), job.frames());
        std::thread::sleep(Duration::from_millis(200));
    };
    eprintln!();
    let secs = start.elapsed().as_secs_f64();
    match result? {
        Outcome::Done => eprintln!("wrote {output} ({encoder:?}) in {secs:.1} s"),
        Outcome::Cancelled => eprintln!("cancelled"),
    }
    Ok(())
}
