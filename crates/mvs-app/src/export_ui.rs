//! The export dialog and progress (`features/export.md` → Export dialog,
//! Render). Export is modal: while the dialog or an export is open, the app
//! takes no other input and the preview pauses.

// Wall-clock time is only used for the ETA and speed readout; the export
// itself never reads it.
#![allow(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;

use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mvs_audio::DecodedAudio;
use mvs_audio::analysis::AnalysisTrack;
use mvs_audio::data::AudioData;
use mvs_core::modulation::Source;
use mvs_core::project::{Encoder, Project, Quality};
use mvs_export::ffmpeg::{AudioInput, Detected, detect};
use mvs_export::job::{ExportJob, ExportRequest, Outcome, Target};

use crate::dialog::{self, Escape};
use crate::position::timecode;

/// `<project name><suffix>` next to the project file, such as
/// `My Song.mp4`. A project not saved yet is named after its audio file,
/// next to it.
pub fn default_output(
    project_path: Option<&Path>,
    audio: Option<&str>,
    base_dir: &Path,
    suffix: &str,
) -> PathBuf {
    let strip = |name: &str| {
        let lower = name.to_lowercase();
        let cut = [".mvs.json", ".json"]
            .iter()
            .find(|ext| lower.ends_with(*ext))
            .map_or(name.len(), |ext| name.len() - ext.len());
        name[..cut].to_string()
    };
    let stem = match (project_path, audio) {
        (Some(p), _) => p.file_name().map(|n| strip(&n.to_string_lossy())),
        (None, Some(a)) => Path::new(a)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned()),
        (None, None) => None,
    };
    let dir = project_path.and_then(Path::parent).unwrap_or(base_dir);
    dir.join(format!(
        "{}{suffix}",
        stem.unwrap_or_else(|| "export".into())
    ))
}

/// Whether any modulator, script or user shader reads the audio analysis
/// (with audio to analyze).
pub fn needs_analysis(project: &Project) -> bool {
    let reads_audio = |l: &mvs_core::project::Layer| {
        matches!(l.content, mvs_core::project::Content::Script(_))
            || l.content.user_shader().is_some()
            || l.modulation
                .values()
                .any(|m| matches!(m.source, Source::Audio(_)))
    };
    project.audio.is_some() && project.layers.iter().any(reads_audio)
}

/// What the dialog needs from the app.
pub struct ExportContext<'a> {
    pub project: &'a Project,
    pub project_path: Option<&'a Path>,
    pub base_dir: &'a Path,
    /// The decoded audio's length; `None` while the audio is still decoding.
    pub audio_len: Option<f64>,
    /// The analysis track, once computed.
    pub analysis: Option<&'a Arc<AnalysisTrack>>,
    /// The decoded samples, which scripts read.
    pub decoded: Option<&'a Arc<DecodedAudio>>,
    pub render_state: Option<&'a RenderState>,
}

enum Detection {
    Pending(Receiver<Result<Detected, String>>),
    Done(Result<Detected, String>),
}

impl Detection {
    fn start(ffmpeg: &Path) -> Self {
        let (tx, rx) = channel();
        let ffmpeg = ffmpeg.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(detect(&ffmpeg));
        });
        Self::Pending(rx)
    }
}

struct Dialog {
    output: String,
    encoder: Encoder,
    quality: Quality,
}

struct Running {
    job: ExportJob,
    output: PathBuf,
    fps: u32,
    started: Instant,
    /// The frame, for a still.
    still: Option<u64>,
}

/// What the app should do after showing the export UI.
pub enum Action {
    None,
    /// Browse… was clicked: the app opens this save dialog and hands the
    /// path back with [`ExportUi::set_output`].
    Browse(rfd::AsyncFileDialog),
    /// An export started; the app stores the settings in the project. The
    /// encoder is `None` when x264 was forced by missing NVENC, which isn't a
    /// choice, so the project keeps its setting.
    Started {
        encoder: Option<Encoder>,
        quality: Quality,
    },
}

pub struct ExportUi {
    /// The ffmpeg setting, used to decode video layers for a still when
    /// detection didn't find ffmpeg.
    ffmpeg: PathBuf,
    detection: Detection,
    dialog: Option<Dialog>,
    /// A still asked for (output, frame), waiting for the audio and its
    /// analysis before it starts.
    still: Option<(PathBuf, u64)>,
    running: Option<Running>,
    /// The last export's outcome, shown until dismissed.
    result: Option<String>,
}

impl ExportUi {
    /// Starts looking for `ffmpeg` (a path, or a name on PATH) and NVENC
    /// in the background.
    pub fn new(ffmpeg: &Path) -> Self {
        Self {
            ffmpeg: ffmpeg.to_path_buf(),
            detection: Detection::start(ffmpeg),
            dialog: None,
            still: None,
            running: None,
            result: None,
        }
    }

    /// Looks for ffmpeg again, after its path changed in the settings.
    pub fn redetect(&mut self, ffmpeg: &Path) {
        self.ffmpeg = ffmpeg.to_path_buf();
        self.detection = Detection::start(ffmpeg);
    }

    /// What ffmpeg detection found: `None` while it runs.
    pub fn detected(&mut self) -> Option<&Result<Detected, String>> {
        self.poll_detection();
        self.ffmpeg()
    }

    /// Whether the export UI is open, so the rest of the app takes no input.
    pub fn is_modal(&self) -> bool {
        self.dialog.is_some()
            || self.still.is_some()
            || self.running.is_some()
            || self.result.is_some()
    }

    /// Sets the open dialog's output path (from Browse…).
    pub fn set_output(&mut self, path: &Path) {
        if let Some(dialog) = &mut self.dialog {
            dialog.output = path.display().to_string();
        }
    }

    /// Whether frames are being rendered: the preview pauses.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    fn ffmpeg(&self) -> Option<&Result<Detected, String>> {
        match &self.detection {
            Detection::Done(d) => Some(d),
            Detection::Pending(_) => None,
        }
    }

    /// Opens the dialog with the project's encoder preselected, or x264 if
    /// NVENC isn't available.
    pub fn open(&mut self, ctx: &ExportContext) {
        if self.is_modal() {
            return;
        }
        let nvenc = matches!(self.ffmpeg(), Some(Ok(d)) if d.nvenc);
        let encoder = match ctx.project.export.encoder {
            Encoder::Nvenc if !nvenc => Encoder::X264,
            e => e,
        };
        let output = default_output(
            ctx.project_path,
            ctx.project.audio.as_ref().map(|a| a.path.as_str()),
            ctx.base_dir,
            ".mp4",
        );
        self.dialog = Some(Dialog {
            output: output.display().to_string(),
            encoder,
            quality: ctx.project.export.quality,
        });
    }

    fn poll(&mut self) {
        self.poll_detection();
        let Some(run) = &self.running else {
            return;
        };
        let Some(result) = run.job.poll() else {
            return;
        };
        let secs = run.started.elapsed().as_secs_f64();
        self.result = Some(match (result, run.still) {
            (Ok(Outcome::Done), Some(frame)) => {
                format!("Exported frame {frame} to {}.", run.output.display())
            }
            (Ok(Outcome::Cancelled), Some(_)) => "Frame export cancelled.".into(),
            (Err(e), Some(_)) => format!("Frame export failed.\n\n{e}"),
            (Ok(Outcome::Done), None) => format!(
                "Exported {} in {}.",
                run.output.display(),
                duration_text(secs)
            ),
            (Ok(Outcome::Cancelled), None) => {
                "Export cancelled. The partial file was deleted.".into()
            }
            (Err(e), None) => format!("Export failed.\n\n{e}"),
        });
        self.running = None;
    }

    fn poll_detection(&mut self) {
        if let Detection::Pending(rx) = &self.detection {
            match rx.try_recv() {
                Ok(d) => self.detection = Detection::Done(d),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.detection = Detection::Done(Err("ffmpeg detection stopped".into()))
                }
            }
        }
    }

    /// Shows whichever part of the export UI is open.
    pub fn show(&mut self, egui_ctx: &egui::Context, ctx: &ExportContext) -> Action {
        self.poll();
        let mut action = Action::None;
        if self.dialog.is_some() {
            action = self.dialog_ui(egui_ctx, ctx);
        }
        if self.still.is_some() {
            self.still_ui(egui_ctx, ctx);
        }
        if let Some(run) = &self.running {
            let title = if run.still.is_some() {
                "Exporting a frame"
            } else {
                "Exporting"
            };
            let (cancel, close) = dialog::show(
                egui_ctx,
                "export progress",
                title,
                400.0,
                Escape::Ignored,
                |ui| progress_ui(ui, run),
            );
            if cancel || close {
                run.job.cancel();
            }
            egui_ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(text) = &self.result {
            let (ok, close) = dialog::show(
                egui_ctx,
                "export result",
                "Export",
                520.0,
                Escape::Closes,
                |ui| {
                    ui.label(text);
                    ui.button("OK").clicked()
                },
            );
            if ok || close {
                self.result = None;
            }
        }
        action
    }

    fn dialog_ui(&mut self, egui_ctx: &egui::Context, ctx: &ExportContext) -> Action {
        let ffmpeg = match &self.detection {
            Detection::Done(d) => Some(d.clone()),
            Detection::Pending(_) => None,
        };
        let Some(dialog) = &mut self.dialog else {
            return Action::None;
        };
        let mut start = false;
        let mut browse = false;
        let out = &ctx.project.output;
        let fps = out.fps.max(1);
        let ((), close) = dialog::show(
            egui_ctx,
            "export dialog",
            "Export video",
            520.0,
            Escape::Closes,
            |ui| {
                ui.horizontal(|ui| {
                    ui.label("Output:");
                    ui.add(egui::TextEdit::singleline(&mut dialog.output).desired_width(360.0));
                    browse = ui.button("Browse…").clicked();
                });
                let nvenc = matches!(&ffmpeg, Some(Ok(d)) if d.nvenc);
                ui.horizontal(|ui| {
                    ui.label("Encoder:");
                    ui.add_enabled_ui(nvenc, |ui| {
                        ui.radio_value(&mut dialog.encoder, Encoder::Nvenc, "NVENC (GPU)");
                    });
                    ui.radio_value(&mut dialog.encoder, Encoder::X264, "x264 (CPU, slower)");
                });
                ui.horizontal(|ui| {
                    ui.label("Quality:");
                    for (q, name, tip) in [
                        (
                            Quality::Standard,
                            "Standard",
                            "Smaller files; fine for most uploads",
                        ),
                        (
                            Quality::High,
                            "High",
                            "The default: a good balance for YouTube uploads",
                        ),
                        (
                            Quality::Maximum,
                            "Maximum",
                            "Biggest files; for archiving or further editing",
                        ),
                    ] {
                        ui.radio_value(&mut dialog.quality, q, name)
                            .on_hover_text(tip);
                    }
                });
                ui.label(
                "Quality sets a constant-quality target: still or simple content stays small, busy content gets more bits (up to a cap).",
            );
                match &ffmpeg {
                    None => {
                        ui.label("Looking for ffmpeg…");
                    }
                    Some(Err(e)) => {
                        ui.colored_label(
                        ui.visuals().error_fg_color,
                        format!("ffmpeg wasn't found ({e}). Install it with `winget install ffmpeg`, or set its path in Settings…"),
                    );
                    }
                    Some(Ok(d)) if !d.nvenc => {
                        ui.label("NVENC isn't available here (no NVIDIA GPU or driver, or ffmpeg was built without it), so x264 is used.");
                    }
                    Some(Ok(_)) => {}
                }
                ui.separator();
                ui.label(format!("{} × {} at {fps} fps", out.width, out.height));
                match ctx.audio_len {
                    Some(len) => {
                        let duration = ctx.project.duration(len);
                        let frames = mvs_core::time::frame_count(duration, fps);
                        ui.label(format!(
                            "Duration {} ({frames} frames)",
                            timecode(frames, fps)
                        ));
                    }
                    None => {
                        ui.label("Waiting for the audio to decode…");
                    }
                }
                ui.label(audio_text(ctx.project));
                let waiting = waiting_for_analysis(ctx);
                if waiting {
                    ui.label(ANALYSIS_WAIT);
                }
                ui.separator();
                let ready = matches!(&ffmpeg, Some(Ok(_)))
                    && ctx.audio_len.is_some()
                    && !waiting
                    && ctx.render_state.is_some()
                    && !dialog.output.trim().is_empty();
                start = ui.add_enabled(ready, egui::Button::new("Export")).clicked();
            },
        );
        if close {
            self.dialog = None;
            return Action::None;
        }
        if browse {
            return Action::Browse(save_dialog(&dialog.output));
        }
        let (true, Some(Ok(ffmpeg)), Some(audio_len), Some(rs)) =
            (start, ffmpeg, ctx.audio_len, ctx.render_state)
        else {
            return Action::None;
        };
        let encoder = dialog.encoder;
        let chosen = ffmpeg.nvenc.then_some(encoder);
        let quality = dialog.quality;
        let output = PathBuf::from(dialog.output.trim());
        let request = ExportRequest {
            project: ctx.project.clone(),
            base_dir: ctx.base_dir.to_path_buf(),
            audio_len,
            audio: AudioData {
                track: ctx.analysis.cloned(),
                decoded: ctx.decoded.cloned(),
            },
            output: output.clone(),
            ffmpeg: ffmpeg.path,
            target: Target::Video { encoder, quality },
        };
        self.dialog = None;
        self.running = Some(Running {
            job: ExportJob::spawn(rs.device.clone(), rs.queue.clone(), request),
            output,
            fps,
            started: Instant::now(),
            still: None,
        });
        Action::Started {
            encoder: chosen,
            quality,
        }
    }
}

impl ExportUi {
    /// Exports `frame` to the PNG `output` (`features/export.md` → Single
    /// frame). It starts once the audio and its analysis are ready.
    pub fn export_frame(&mut self, output: PathBuf, frame: u64) {
        if !self.is_modal() {
            self.still = Some((output, frame));
        }
    }

    /// Starts the asked-for still when it can, or shows what it waits for.
    fn still_ui(&mut self, egui_ctx: &egui::Context, ctx: &ExportContext) {
        let Some((output, frame)) = &self.still else {
            return;
        };
        let waiting = waiting_for_analysis(ctx);
        if let (false, Some(audio_len), Some(rs)) = (waiting, ctx.audio_len, ctx.render_state) {
            // Video layers need ffmpeg; without them the path isn't used.
            let ffmpeg = match self.ffmpeg() {
                Some(Ok(d)) => d.path.clone(),
                _ => self.ffmpeg.clone(),
            };
            let request = ExportRequest {
                project: ctx.project.clone(),
                base_dir: ctx.base_dir.to_path_buf(),
                audio_len,
                audio: AudioData {
                    track: ctx.analysis.cloned(),
                    decoded: ctx.decoded.cloned(),
                },
                output: output.clone(),
                ffmpeg,
                target: Target::Still { frame: *frame },
            };
            let frame = request.frames().start;
            self.running = Some(Running {
                job: ExportJob::spawn(rs.device.clone(), rs.queue.clone(), request),
                output: output.clone(),
                fps: ctx.project.output.fps.max(1),
                started: Instant::now(),
                still: Some(frame),
            });
            self.still = None;
            return;
        }
        let (cancel, close) = dialog::show(
            egui_ctx,
            "export frame wait",
            "Exporting a frame",
            400.0,
            Escape::Closes,
            |ui| {
                ui.label(if waiting {
                    ANALYSIS_WAIT
                } else {
                    "Waiting for the audio to decode…"
                });
                ui.button("Cancel").clicked()
            },
        );
        if cancel || close {
            self.still = None;
        }
        egui_ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

const ANALYSIS_WAIT: &str =
    "Waiting for the audio analysis (audio modulators and scripts read it)…";

/// Whether the export has to wait for the audio analysis.
fn waiting_for_analysis(ctx: &ExportContext) -> bool {
    needs_analysis(ctx.project) && ctx.analysis.is_none()
}

/// The planned audio handling, for the dialog.
fn audio_text(project: &Project) -> String {
    let Some(audio) = &project.audio else {
        return "No audio.".into();
    };
    let head = project.padding.head;
    if AudioInput::new(&audio.path, head).copy {
        "Audio: the MP3 is copied unchanged.".into()
    } else if head > 0.0 {
        format!("Audio: encoded as AAC 384 kbps, delayed {head} s for the head padding.")
    } else {
        "Audio: encoded as AAC 384 kbps.".into()
    }
}

/// The Browse… dialog, starting at the current output path.
fn save_dialog(current: &str) -> rfd::AsyncFileDialog {
    let current = Path::new(current);
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title("Export to")
        .add_filter("MP4 video", &["mp4"]);
    if let Some(dir) = current.parent().filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(dir);
    }
    if let Some(name) = current.file_name() {
        dialog = dialog.set_file_name(name.to_string_lossy());
    }
    dialog
}

/// Seconds as `1 min 05 s` or `12.3 s`.
fn duration_text(secs: f64) -> String {
    if secs >= 60.0 {
        let s = secs.round() as u64;
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{secs:.1} s")
    }
}

/// The frame counter, ETA and speed. Returns whether Cancel was clicked.
fn progress_ui(ui: &mut egui::Ui, run: &Running) -> bool {
    let (done, total) = (run.job.written(), run.job.frames().max(1));
    let secs = run.started.elapsed().as_secs_f64();
    let text = match run.still {
        Some(frame) if done < frame => format!("simulating frame {done} / {frame}"),
        Some(frame) => format!("rendering frame {frame}"),
        None => format!("frame {done} / {total}"),
    };
    ui.add(
        egui::ProgressBar::new(done as f32 / total as f32)
            .text(text)
            .desired_width(400.0),
    );
    if done > 0 && secs > 0.0 {
        let eta = secs * (total - done.min(total)) as f64 / done as f64;
        let speed = done as f64 / f64::from(run.fps) / secs;
        ui.label(format!(
            "{speed:.2}× realtime, about {} left",
            duration_text(eta)
        ));
    } else {
        ui.label("Starting…");
    }
    ui.label(run.output.display().to_string());
    ui.button("Cancel").clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_named_after_the_project_file() {
        let p = default_output(
            Some(Path::new("/music/My Song.mvs.json")),
            Some("track.mp3"),
            Path::new("/music"),
            ".mp4",
        );
        assert_eq!(p, Path::new("/music/My Song.mp4"));
        let p = default_output(
            Some(Path::new("/a/b/x.JSON")),
            None,
            Path::new("/z"),
            ".mp4",
        );
        assert_eq!(p, Path::new("/a/b/x.mp4"));
        let p = default_output(None, Some("a.mp3"), Path::new("/m"), " frame 42.png");
        assert_eq!(p, Path::new("/m/a frame 42.png"));
    }

    #[test]
    fn unsaved_projects_are_named_after_the_audio() {
        let p = default_output(None, Some("Track 01.flac"), Path::new("/music"), ".mp4");
        assert_eq!(p, Path::new("/music/Track 01.mp4"));
        let p = default_output(None, None, Path::new("/tmp"), ".mp4");
        assert_eq!(p, Path::new("/tmp/export.mp4"));
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration_text(12.34), "12.3 s");
        assert_eq!(duration_text(65.4), "1 min 05 s");
    }

    #[test]
    fn audio_handling_is_described() {
        let mut p = Project::default();
        assert_eq!(audio_text(&p), "No audio.");
        p.audio = Some(mvs_core::project::AudioRef {
            path: "a.mp3".into(),
        });
        p.padding.head = 0.0;
        assert!(audio_text(&p).contains("copied unchanged"));
        p.padding.head = 2.0;
        assert!(audio_text(&p).contains("delayed 2 s"));
    }

    #[test]
    fn export_waits_for_analysis_only_with_audio_modulators_or_scripts() {
        use mvs_core::modulation::{AudioFeature, Lfo, Modulator};
        use mvs_core::project::{AudioRef, Content, ImageContent, Layer, LayerId};
        let mut p = Project::default();
        let mut layer = Layer::new(LayerId(1), "", 1, Content::Image(ImageContent::default()));
        layer.modulation.insert(
            "compositing.opacity".into(),
            Modulator::new(Source::Lfo(Lfo::default()), 0.5),
        );
        p.layers.push(layer);
        p.next_layer_id = 2;
        p.audio = Some(AudioRef {
            path: "a.flac".into(),
        });
        assert!(!needs_analysis(&p), "an LFO doesn't read the audio");
        p.layers[0].modulation.insert(
            "compositing.transform.x".into(),
            Modulator::new(Source::Audio(AudioFeature::Bass), 10.0),
        );
        assert!(needs_analysis(&p));
        p.layers[0].modulation.clear();
        assert!(!needs_analysis(&p));
        let script = Content::Script(mvs_core::project::ScriptContent::default());
        p.layers.push(Layer::new(LayerId(2), "", 1, script));
        p.next_layer_id = 3;
        assert!(needs_analysis(&p), "scripts read the audio");
        p.layers[1].content = Content::Shader(mvs_core::project::ShaderContent {
            source: "s.wgsl".into(),
            ..Default::default()
        });
        assert!(needs_analysis(&p), "user shaders can read the audio");
        p.audio = None;
        assert!(!needs_analysis(&p), "no audio, nothing to wait for");
    }
}
