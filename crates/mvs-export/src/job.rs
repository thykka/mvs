//! An export running on a background thread (`features/export.md` → Render),
//! so the progress dialog stays responsive. Cancelling, or a failure, stops
//! ffmpeg and deletes the partial file.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use mvs_audio::analysis::AnalysisTrack;
use mvs_core::media_path;
use mvs_core::modulation::{AudioFeatures, NoAudio};
use mvs_core::project::{Encoder, Project, Quality};
use mvs_core::time::frame_count;

use mvs_render::{FrameSettings, PreviewScale, Scene};

use crate::ffmpeg::{AudioInput, FfmpegProcess, FfmpegSettings, ffmpeg_args};
use crate::render::{LoadedMedia, render_frames};

/// What to export.
#[derive(Clone, Debug)]
pub struct ExportRequest {
    pub project: Project,
    /// The folder relative media paths resolve against.
    pub base_dir: PathBuf,
    /// The decoded audio's length in seconds, 0 without audio.
    pub audio_len: f64,
    /// The analysis track audio modulators read. `None` reads silence.
    pub analysis: Option<Arc<AnalysisTrack>>,
    pub output: PathBuf,
    pub ffmpeg: PathBuf,
    pub encoder: Encoder,
    pub quality: Quality,
}

impl ExportRequest {
    /// The number of frames the export writes.
    pub fn frames(&self) -> u64 {
        let fps = self.project.output.fps.max(1);
        frame_count(self.project.duration(self.audio_len), fps)
    }

    /// The ffmpeg command line for this export.
    pub fn ffmpeg_settings(&self) -> FfmpegSettings {
        let size = FrameSettings::for_project(&self.project, PreviewScale::Full).size;
        let base = self.base_dir.to_string_lossy();
        FfmpegSettings {
            width: size.width,
            height: size.height,
            fps: self.project.output.fps.max(1),
            frames: self.frames(),
            encoder: self.encoder,
            quality: self.quality,
            audio: self.project.audio.as_ref().map(|a| {
                AudioInput::new(
                    &media_path::resolve(&base, &a.path),
                    self.project.padding.head,
                )
            }),
            output: self.output.to_string_lossy().into_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Cancelled,
}

pub struct ExportJob {
    frames: u64,
    written: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<Outcome, String>>,
}

impl ExportJob {
    /// Starts the export. The device can be shared with the app; the export
    /// uses its own compositor and loads its own images.
    pub fn spawn(device: wgpu::Device, queue: wgpu::Queue, request: ExportRequest) -> Self {
        let written = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let frames = request.frames();
        let (w, c) = (written.clone(), cancel.clone());
        std::thread::spawn(move || {
            let result = run(&device, &queue, &request, &w, &c);
            if result != Ok(Outcome::Done) {
                // Cancelled or failed: no partial file is left behind.
                let _ = std::fs::remove_file(&request.output);
            }
            let _ = tx.send(result);
        });
        Self {
            frames,
            written,
            cancel,
            rx,
        }
    }

    /// The total number of frames.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Frames handed to ffmpeg so far.
    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// The result, once the export has ended.
    pub fn poll(&self) -> Option<Result<Outcome, String>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the export thread stopped".into())),
        }
    }
}

impl Drop for ExportJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn run(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    request: &ExportRequest,
    written: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<Outcome, String> {
    let media = LoadedMedia::load(device, queue, &request.project, &request.base_dir)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(Outcome::Cancelled);
    }
    let args = ffmpeg_args(&request.ffmpeg_settings());
    let mut ffmpeg = FfmpegProcess::spawn(&request.ffmpeg, &args)?;
    let scene = Scene {
        project: &request.project,
        end: request.project.duration(request.audio_len),
        media: &media,
        audio: match &request.analysis {
            Some(track) => track.as_ref() as &dyn AudioFeatures,
            None => &NoAudio,
        },
    };
    let mut keep_going = |n: u64| {
        written.store(n, Ordering::Relaxed);
        !cancel.load(Ordering::Relaxed)
    };
    match render_frames(
        device,
        queue,
        &scene,
        0..request.frames(),
        &mut ffmpeg,
        &mut keep_going,
    ) {
        Ok(true) => {
            written.store(request.frames(), Ordering::Relaxed);
            ffmpeg.finish().map(|()| Outcome::Done)
        }
        Ok(false) => {
            ffmpeg.kill();
            Ok(Outcome::Cancelled)
        }
        // A write fails when ffmpeg has quit; its stderr says why.
        Err(e) => Err(match ffmpeg.finish() {
            Err(ffmpeg_error) => ffmpeg_error,
            Ok(()) => e,
        }),
    }
}
