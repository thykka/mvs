//! An export running on a background thread (`features/export.md` → Render,
//! Single frame), so the progress dialog stays responsive. Cancelling, or a
//! failure, stops ffmpeg and deletes the partial file.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use mvs_audio::data::AudioData;
use mvs_core::media_path;
use mvs_core::project::{Encoder, Project, Quality};
use mvs_core::time::frame_count;

use mvs_render::{FrameSettings, PreviewScale, Scene};

use crate::ffmpeg::{AudioInput, FfmpegProcess, FfmpegSettings, ffmpeg_args};
use crate::render::{FrameSink, LoadedMedia, render_frames};
use mvs_render::readback::Frame;

/// What an export writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The whole project as a video, through ffmpeg.
    Video { encoder: Encoder, quality: Quality },
    /// One frame as a PNG, simulated from frame 0 like the video.
    Still { frame: u64 },
}

/// What to export.
#[derive(Clone, Debug)]
pub struct ExportRequest {
    pub project: Project,
    /// The folder relative media paths resolve against.
    pub base_dir: PathBuf,
    /// The decoded audio's length in seconds, 0 without audio.
    pub audio_len: f64,
    /// The analysis track and samples that audio modulators and scripts
    /// read. Missing parts read silence.
    pub audio: AudioData,
    pub output: PathBuf,
    /// ffmpeg, which also decodes video layers.
    pub ffmpeg: PathBuf,
    pub target: Target,
}

impl ExportRequest {
    /// The number of frames in the video.
    pub fn video_frames(&self) -> u64 {
        let fps = self.project.output.fps.max(1);
        frame_count(self.project.duration(self.audio_len), fps)
    }

    /// The frames the export renders: the video's, or a still's frame (at
    /// most the video's last) and the frames simulated before it.
    pub fn frames(&self) -> Range<u64> {
        let all = self.video_frames();
        match self.target {
            Target::Video { .. } => 0..all,
            Target::Still { frame } => {
                let n = frame.min(all.saturating_sub(1));
                n..n + 1
            }
        }
    }

    /// The ffmpeg command line for a video export.
    pub fn ffmpeg_settings(&self, encoder: Encoder, quality: Quality) -> FfmpegSettings {
        let size = FrameSettings::for_project(&self.project, PreviewScale::Full).size;
        let base = self.base_dir.to_string_lossy();
        FfmpegSettings {
            width: size.width,
            height: size.height,
            fps: self.project.output.fps.max(1),
            frames: self.video_frames(),
            encoder,
            quality,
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
        let frames = request.frames().end;
        let (w, c) = (written.clone(), cancel.clone());
        std::thread::spawn(move || {
            let result = run(&device, &queue, &request, &w, &c);
            // Cancelled or failed: no partial video is left behind. A still
            // writes its file only at the end, so a file already there stays.
            if result != Ok(Outcome::Done) && matches!(request.target, Target::Video { .. }) {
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

    /// The total number of frames to render, counting those a still
    /// simulates before its frame.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Frames rendered so far.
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
    let media = LoadedMedia::load(
        device,
        queue,
        &request.project,
        &request.base_dir,
        &request.ffmpeg,
    )?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(Outcome::Cancelled);
    }
    let scene = Scene {
        project: &request.project,
        end: request.project.duration(request.audio_len),
        media: &media,
        audio: &request.audio,
    };
    let frames = request.frames();
    let mut keep_going = |n: u64| {
        written.store(n, Ordering::Relaxed);
        !cancel.load(Ordering::Relaxed)
    };
    let (encoder, quality) = match request.target {
        Target::Video { encoder, quality } => (encoder, quality),
        Target::Still { .. } => {
            let mut still = Still(None);
            if !render_frames(
                device,
                queue,
                &scene,
                frames.clone(),
                &mut still,
                &mut keep_going,
            )? {
                return Ok(Outcome::Cancelled);
            }
            let frame = still.0.ok_or("the frame wasn't rendered")?;
            written.store(frames.end, Ordering::Relaxed);
            return write_png(&request.output, frame).map(|()| Outcome::Done);
        }
    };
    let args = ffmpeg_args(&request.ffmpeg_settings(encoder, quality));
    let mut ffmpeg = FfmpegProcess::spawn(&request.ffmpeg, &args)?;
    match render_frames(
        device,
        queue,
        &scene,
        frames.clone(),
        &mut ffmpeg,
        &mut keep_going,
    ) {
        Ok(true) => {
            written.store(frames.end, Ordering::Relaxed);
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

/// Keeps the one frame a still renders.
struct Still(Option<Frame>);

impl FrameSink for Still {
    fn write(&mut self, frame: &Frame) -> Result<(), String> {
        self.0 = Some(frame.clone());
        Ok(())
    }
}

/// Writes `frame` as an RGB PNG. The video drops alpha the same way, so the
/// still shows what the video shows.
fn write_png(path: &Path, frame: Frame) -> Result<(), String> {
    let rgb: Vec<u8> = frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, _]| [r, g, b])
        .collect();
    image::save_buffer_with_format(
        path,
        &rgb,
        frame.width,
        frame.height,
        image::ColorType::Rgb8,
        image::ImageFormat::Png,
    )
    .map_err(|e| {
        let _ = std::fs::remove_file(path);
        format!("couldn't write {}: {e}", path.display())
    })
}
