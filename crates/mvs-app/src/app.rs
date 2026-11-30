//! The app shell (`features/preview-playback.md`): the preview canvas, the
//! transport bar with the timeline strip under it (`features/timeline-strip.md`),
//! the stats readout and the keyboard shortcuts, and the right-hand panel with
//! the layer list above the inspector (`features/layer-list-inspector.md`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;
use eframe::egui::emath::GuiRounding as _;
use eframe::egui_wgpu::RenderState;
use mvs_audio::analysis::{AnalysisJob, AnalysisParams, AnalysisTrack};
use mvs_audio::data::AudioData;
use mvs_audio::decode::{DecodeJob, LoadedAudio};
use mvs_audio::engine::LoopBuf;
use mvs_audio::output::{AudioOutput, Recovery, WATCHDOG_INTERVAL};
use mvs_core::media_path;
use mvs_core::modulation::{AudioFeatures, NoAudio, Reading};
use mvs_core::project::{
    AudioRef, Command, Content, Document, FilterContent, FilterScope, Fit, ImageContent, Layer,
    LayerId, Project, ScriptContent, ShaderContent, TextContent, VideoContent, file,
};
use mvs_core::time::Timing;
use mvs_core::time::{frame_at, frame_count, frame_time};
use mvs_render::filter::user::{self, ShaderStatus};
use mvs_render::scripts::{Declared, declared_reading};
use mvs_render::{PreviewScale, RenderSize, Scene};
use mvs_video::probe::ProbeError;

use crate::export_ui::{Action, ExportContext, ExportUi, default_output};
use crate::families::Families;
use crate::file_dialog::{FileDialogs, Mode};
use crate::images::ImageCache;
use crate::inspector::{Edit, Inspected, Inspector, TimeContext, new_seed};
use crate::layer_list::{
    LayerList, ListAction, MediaState, Move, chain_at, chain_move_target, chain_moves,
    duplicate_name, insert_index, layer_error, media_layer_name, move_target, native_scale,
    selection_after,
};
use crate::media::{FontFiles, Media, ScriptFiles};
use crate::position::{bar_beat, beat_step, timecode};
use crate::preview::{Preview, PreviewSize, fixed_size, letterbox};
use crate::project_view::{self, ProjectEdit, ProjectInfo, RESTART_PATHS, SongInfo};
use crate::settings::{self, Settings};
use crate::settings_ui::{SettingsAction, SettingsWindow};
use crate::stats::{Profile, Stats, Stopwatch};
use crate::strip::{Strip, StripAction, StripContext};
use crate::tick::{CATCH_UP_CAP, plan_tick};
use crate::time_field::Grid;
use crate::unsaved::{After, Choice, UnsavedPrompt};
use crate::videos::VideoFiles;

/// The file types Video… and a video layer's Replace… offer.
const VIDEO_TYPES: [&str; 5] = ["mp4", "mov", "mkv", "webm", "avi"];

/// What the canvas texture currently shows. A new frame is rendered only when
/// one of these changes.
/// What audio modulators read: the analysis track, or silence until it's
/// computed.
fn audio_features(analysis: &Option<Arc<AnalysisTrack>>) -> &dyn AudioFeatures {
    match analysis {
        Some(track) => track.as_ref(),
        None => &NoAudio,
    }
}

/// A project has started once it has a song, or layers of its own (a
/// project saved without one). Until then only Open is offered: the layer
/// panel, the transport with the timeline, and Export are hidden, and layers
/// added there would be lost when a song opens (it starts a new project).
fn is_started(project: &Project) -> bool {
    project.audio.is_some() || !project.layers.is_empty()
}

struct Shown {
    frame: u64,
    scale: PreviewScale,
    project: Project,
    /// The project end, which depends on the decoded audio's length.
    end: f64,
    /// [`ImageCache::version`], [`FontFiles::version`],
    /// [`ScriptFiles::version`] and [`VideoFiles::version`]: which media
    /// were loaded.
    media: (u64, u64, u64, u64),
    /// The pipeline's script version: script state the frame showed.
    scripts: u64,
    texture: egui::TextureId,
    size: RenderSize,
}

pub struct App {
    doc: Document,
    /// The `.mvs.json` file, once the project has one.
    project_path: Option<PathBuf>,
    /// The folder relative media paths resolve against: the project file's
    /// folder, or the audio file's for a project not saved yet.
    base_dir: PathBuf,

    decode: Option<DecodeJob>,
    loaded: Option<LoadedAudio>,
    output: Option<AudioOutput>,
    /// The padding last sent to the audio engine.
    padding_sent: Option<(f64, f64)>,
    analysis_job: Option<AnalysisJob>,
    /// Parameters of the running job, or of `analysis` once it's done.
    analysis_params: Option<AnalysisParams>,
    /// The analysis track audio modulators read, once computed.
    analysis: Option<Arc<AnalysisTrack>>,

    /// The playhead when there's no audio output to keep it.
    local_t: f64,
    preview: Option<Preview>,
    images: ImageCache,
    fonts: FontFiles,
    scripts: ScriptFiles,
    videos: VideoFiles,
    /// A video file being probed for Video… or Replace….
    pending_video: Option<PendingVideo>,
    export: ExportUi,
    scale: PreviewScale,
    /// A seek made while playing. The audio clock reports it only from the
    /// next audio callback, so until then the preview shows this frame
    /// instead of the stale clock.
    pending_seek: Option<u64>,
    shown: Option<Shown>,
    stats: Stats,
    /// The profile window's numbers, and whether it's open (a click on the
    /// stats readout).
    profile: Profile,
    show_profile: bool,
    /// The last UI pass's length, to tell what happens outside it.
    last_pass_ms: Option<f64>,
    /// How long after submission the GPU finished preview frames, in ms.
    gpu_done: Arc<std::sync::Mutex<Vec<f64>>>,
    /// The selected layer: app state, not undoable, not saved. `None` is the
    /// Project row (`features/project-settings.md`).
    selected: Option<LayerId>,
    /// The open Project view gesture, if any.
    project_gesture: Option<ProjectGesture>,
    layer_list: LayerList,
    inspector: Inspector,
    families: Families,
    strip: Strip,
    /// App settings (`settings.json`), not part of the project.
    settings: Settings,
    /// Where they're kept, if anywhere, and what was last written there.
    settings_path: Option<PathBuf>,
    settings_saved: Settings,
    settings_window: SettingsWindow,

    /// The open file dialog, if any.
    dialogs: FileDialogs<Pick>,
    /// Asks before closing or Open drops unsaved changes.
    unsaved: UnsavedPrompt,

    messages: Vec<String>,
    title: String,
}

/// A Project view gesture (a drag, a preset) while it's open.
struct ProjectGesture {
    /// The project when it began: a head padding drag moves the layers
    /// from where they were then.
    base: Project,
    /// It changed the output size or fps, so the script layers restart
    /// when it ends.
    restart: bool,
}

/// A video file chosen for a layer, waiting for its probe: its length
/// decides the clip's.
struct PendingVideo {
    resolved: String,
    stored: String,
    /// `None`: add a new layer. `Some`: replace this layer's file.
    replace: Option<LayerId>,
}

/// What a file dialog's chosen path is for.
enum Pick {
    Open,
    AddImage,
    AddVideo,
    AddScript,
    /// A user shader file, as a filter.
    AddFilterFile,
    /// A user shader file, as a shader layer.
    AddShader,
    /// The new file of this layer's image, script or shader.
    Replace(LayerId),
    ExportTo,
    /// Where to save this frame as a PNG.
    ExportFrame(u64),
    Ffmpeg,
}

impl App {
    /// Opens `path` (a `.mvs.json` project or an audio file), or starts an
    /// empty project.
    pub fn new(cc: &eframe::CreationContext, path: Option<PathBuf>) -> Self {
        let settings_path = settings::settings_path();
        let (settings, warning) = settings_path
            .as_deref()
            .map_or((Settings::default(), None), settings::load);
        let ffmpeg = settings.ffmpeg_command();
        let mut videos = VideoFiles::new(Some(cc.egui_ctx.clone()));
        videos.set_ffmpeg(&ffmpeg);
        videos.set_proxy_cap(settings.proxy_cap_bytes());
        let mut app = Self {
            doc: Document::new(Project::default()),
            project_path: None,
            base_dir: std::env::current_dir().unwrap_or_default(),
            decode: None,
            loaded: None,
            output: None,
            padding_sent: None,
            analysis_job: None,
            analysis_params: None,
            analysis: None,
            local_t: 0.0,
            preview: cc.wgpu_render_state.as_ref().map(Preview::new),
            images: ImageCache::default(),
            fonts: FontFiles::default(),
            scripts: ScriptFiles::new(Some(cc.egui_ctx.clone())),
            videos,
            pending_video: None,
            export: ExportUi::new(&ffmpeg),
            scale: PreviewScale::default(),
            pending_seek: None,
            shown: None,
            stats: Stats::default(),
            profile: Profile::default(),
            show_profile: false,
            last_pass_ms: None,
            gpu_done: Arc::default(),
            selected: None,
            project_gesture: None,
            layer_list: LayerList::default(),
            inspector: Inspector::default(),
            families: Families::scan(),
            strip: Strip::default(),
            settings_saved: settings.clone(),
            settings,
            settings_path,
            settings_window: SettingsWindow::default(),
            dialogs: FileDialogs::default(),
            unsaved: UnsavedPrompt::default(),
            messages: warning.into_iter().collect(),
            title: String::new(),
        };
        if app.preview.is_none() {
            app.messages
                .push("No wgpu device: the preview canvas is off.".into());
        }
        if let Some(path) = path {
            app.open(&path);
        }
        app
    }

    fn open(&mut self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let is_project = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        let project = if is_project {
            match file::load_file(&path) {
                Ok(loaded) => {
                    self.messages = loaded.warnings.iter().map(|w| w.to_string()).collect();
                    loaded.project
                }
                Err(e) => {
                    self.messages = vec![format!("Couldn't open {}: {e}", path.display())];
                    return;
                }
            }
        } else {
            // A new project around this audio file, saved next to it.
            self.messages.clear();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            Project {
                audio: name.map(|path| AudioRef { path }),
                ..Project::default()
            }
        };
        self.doc = Document::new(project);
        // The topmost layer, or nothing without layers.
        self.selected = self.doc.project().layers.last().map(|l| l.id);
        self.layer_list = LayerList::default();
        self.inspector = Inspector::default();
        self.project_path = is_project.then_some(path);
        self.base_dir = dir;
        self.images = ImageCache::default();
        self.fonts = FontFiles::default();
        self.loaded = None;
        self.decode = None;
        self.analysis_job = None;
        self.analysis_params = None;
        self.analysis = None;
        self.padding_sent = None;
        self.local_t = 0.0;
        self.pending_seek = None;
        self.seek_reset();
        if let Some(audio) = &self.doc.project().audio {
            let base = self.base_dir.to_string_lossy();
            let resolved = media_path::resolve(&base, &audio.path);
            self.decode = Some(DecodeJob::spawn(PathBuf::from(resolved)));
        }
    }

    /// Ctrl+S: saves to the project file, or for a new project to
    /// `<audio name>.mvs.json` next to the audio, never over an existing file.
    fn save(&mut self) {
        let path = match &self.project_path {
            Some(p) => p.clone(),
            None => {
                let stem = self
                    .doc
                    .project()
                    .audio
                    .as_ref()
                    .and_then(|a| Path::new(&a.path).file_stem())
                    .map_or("untitled".into(), |s| s.to_string_lossy().into_owned());
                let path = self.base_dir.join(format!("{stem}.mvs.json"));
                if path.exists() {
                    self.messages = vec![format!(
                        "Not saved: {} already exists. Open it instead.",
                        path.display()
                    )];
                    return;
                }
                path
            }
        };
        match file::save_file(self.doc.project(), &path, Some(&self.base_dir)) {
            Ok(written) => {
                self.doc.mark_saved(written);
                self.base_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
                self.messages = vec![format!("Saved {}", path.display())];
                self.project_path = Some(path);
            }
            Err(e) => self.messages = vec![format!("Couldn't save {}: {e}", path.display())],
        }
    }

    fn poll_jobs(&mut self) {
        if let Some(result) = self.decode.as_ref().and_then(DecodeJob::poll) {
            self.decode = None;
            match result {
                Ok(loaded) => {
                    if self.output.is_none() {
                        match AudioOutput::open_default() {
                            Ok(out) => self.output = Some(out),
                            Err(e) => self.messages.push(format!("No audio output: {e}")),
                        }
                    }
                    if let Some(out) = &mut self.output {
                        out.load(loaded.audio.clone());
                        self.padding_sent = None;
                    }
                    self.loaded = Some(loaded);
                    self.seek_reset();
                }
                Err(e) => self.messages.push(format!("Couldn't load the audio: {e}")),
            }
        }
        if let Some(result) = self.analysis_job.as_ref().and_then(AnalysisJob::poll) {
            self.analysis_job = None;
            match result {
                Ok(track) => {
                    self.analysis = Some(Arc::new(track));
                    // Audio modulators read it from now on: warm up again.
                    self.seek_reset();
                }
                Err(e) => self.messages.push(format!("Audio analysis failed: {e}")),
            }
        }
    }

    /// The decoded audio's length for export: 0 without audio, `None` while
    /// it isn't decoded.
    fn export_audio_len(&self) -> Option<f64> {
        match &self.doc.project().audio {
            None => Some(0.0),
            Some(_) => self.loaded.as_ref().map(|l| l.audio.duration()),
        }
    }

    /// Ctrl+E: opens the export dialog.
    fn open_export(&mut self) {
        let audio_len = self.export_audio_len();
        self.export.open(&ExportContext {
            project: self.doc.project(),
            project_path: self.project_path.as_deref(),
            base_dir: &self.base_dir,
            audio_len,
            analysis: self.analysis.as_ref(),
            decoded: self.loaded.as_ref().map(|l| &l.audio),
            render_state: None,
        });
    }

    /// Ctrl+Shift+E: picks where to save the playhead's frame as a PNG
    /// (`features/export.md` → Single frame).
    fn export_frame_dialog(&mut self) {
        let frame = self.current_frame();
        let project = self.doc.project();
        let output = default_output(
            self.project_path.as_deref(),
            project.audio.as_ref().map(|a| a.path.as_str()),
            &self.base_dir,
            &format!(" frame {frame}.png"),
        );
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title("Export the frame to")
            .add_filter("PNG image", &["png"]);
        if let Some(dir) = output.parent().filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(name) = output.file_name() {
            dialog = dialog.set_file_name(name.to_string_lossy());
        }
        self.dialogs
            .request(Pick::ExportFrame(frame), dialog, Mode::Save);
    }

    /// Shows the export dialog and progress while they're open.
    fn export_ui(&mut self, ctx: &egui::Context, rs: Option<&RenderState>) {
        let audio_len = self.export_audio_len();
        let action = self.export.show(
            ctx,
            &ExportContext {
                project: self.doc.project(),
                project_path: self.project_path.as_deref(),
                base_dir: &self.base_dir,
                audio_len,
                analysis: self.analysis.as_ref(),
                decoded: self.loaded.as_ref().map(|l| &l.audio),
                render_state: rs,
            },
        );
        let (encoder, quality) = match action {
            Action::None => return,
            Action::Browse(dialog) => {
                self.dialogs.request(Pick::ExportTo, dialog, Mode::Save);
                return;
            }
            Action::Started { encoder, quality } => (encoder, quality),
        };
        if self.is_playing() {
            self.toggle_play();
        }
        let export = &self.doc.project().export;
        let set = |path: &str, value: serde_json::Value| Command::SetProjectSetting {
            path: path.into(),
            value,
        };
        let mut changes = Vec::new();
        if let Some(e) = encoder.filter(|e| *e != export.encoder) {
            changes.push(set(
                "export.encoder",
                serde_json::to_value(e).unwrap_or_default(),
            ));
        }
        if quality != export.quality {
            changes.push(set(
                "export.quality",
                serde_json::to_value(quality).unwrap_or_default(),
            ));
        }
        if !changes.is_empty()
            && let Err(e) = self.doc.apply(Command::Batch(changes))
        {
            self.messages
                .push(format!("Export settings not saved: {e}"));
        }
    }

    /// Loads the images, fonts, scripts and videos the project's layers use
    /// and uploads finished images. `now` is the egui time.
    fn sync_media(&mut self, rs: Option<&RenderState>, now: f64) {
        let errors = self.fonts.sync(self.doc.project(), &self.base_dir);
        self.messages.extend(errors);
        let assets = self.preview.as_ref().map(|p| p.pipeline.script_assets());
        let errors = self.scripts.sync(
            self.doc.project(),
            &self.base_dir,
            assets.unwrap_or_default(),
        );
        self.messages.extend(errors);
        let changed = self.scripts.take_changed_assets();
        if let Some(preview) = &mut self.preview {
            preview.pipeline.script_assets_changed(&changed);
        }
        self.images.sync(self.doc.project(), &self.base_dir);
        if let Some(rs) = rs {
            let errors = self.images.poll(&rs.device, &rs.queue);
            self.messages.extend(errors);
        }
        self.videos.sync(self.doc.project(), &self.base_dir);
        let watch = Stopwatch::start();
        let messages = self.videos.poll(now, rs.map(|rs| (&rs.device, &rs.queue)));
        self.profile.add("videos poll", watch.ms());
        self.messages.extend(messages);
        self.finish_pending_video();
    }

    /// Adds the layer, or replaces the file, once the chosen video's probe
    /// is done.
    fn finish_pending_video(&mut self) {
        let Some(pending) = &self.pending_video else {
            return;
        };
        let Some(result) = self.videos.probe(&pending.resolved) else {
            return;
        };
        let Some(pending) = self.pending_video.take() else {
            return;
        };
        self.videos.forget(&pending.resolved);
        let info = match result {
            Ok(info) => info,
            Err(ProbeError::NoFfprobe(e)) => {
                self.messages = vec![format!(
                    "ffmpeg wasn't found ({e}). Install it with `winget install ffmpeg`, or set its path in Settings…"
                )];
                return;
            }
            Err(ProbeError::Failed(e)) => {
                self.messages = vec![format!("Couldn't open the video {}: {e}", pending.resolved)];
                return;
            }
        };
        match pending.replace {
            None => self.add_video(pending.stored, info.duration),
            Some(id) => self.replace_video(id, pending.stored, info.duration),
        }
    }

    /// Adds a video layer that starts at the playhead and runs for the
    /// whole source, `cover`-fitted.
    fn add_video(&mut self, stored: String, duration: f64) {
        let in_ = frame_time(self.current_frame(), self.fps());
        let content = VideoContent {
            path: stored.clone(),
            ..VideoContent::default()
        };
        let id = self.doc.alloc_layer_id();
        let mut layer = Layer::new(id, media_layer_name(&stored), 1, Content::Video(content));
        layer.timing = Timing {
            in_,
            out: Some(in_ + duration),
            ..Timing::default()
        };
        self.add_layer(layer);
    }

    /// Replace… on a video layer: the new file, with the clip clamped to
    /// its length, as one undo step.
    fn replace_video(&mut self, id: LayerId, stored: String, duration: f64) {
        let Some(layer) = self.doc.project().layer(id) else {
            return;
        };
        let Content::Video(v) = &layer.content else {
            return;
        };
        let (timing, source_in) = mvs_core::video::replaced(&layer.timing, v.source_in, duration);
        let set = |path: &str, value: serde_json::Value| Command::SetParam {
            layer: id,
            path: path.into(),
            value,
        };
        let cmd = Command::Batch(vec![
            set("content.path", stored.into()),
            set("content.source_in", source_in.into()),
            Command::SetTiming { id, timing },
        ]);
        if let Err(e) = self.doc.apply(cmd) {
            self.messages = vec![format!("Not changed: {e}")];
        }
    }

    /// The command that sets a layer's timing. A video layer's is clamped
    /// to its source first (`features/video-layer.md` → Data model), with
    /// its `source_in` in the same step when that moves too.
    fn timing_command(&self, id: LayerId, timing: Timing) -> Command {
        self.clip_command(id, timing, None)
    }

    /// [`Self::timing_command`] for a video clip given a new `source_in`
    /// too (a trimmed in edge).
    fn clip_command(&self, id: LayerId, timing: Timing, source_in: Option<f64>) -> Command {
        let project = self.doc.project();
        let Some(layer) = project.layer(id) else {
            return Command::SetTiming { id, timing };
        };
        let Content::Video(v) = &layer.content else {
            return Command::SetTiming { id, timing };
        };
        let new_source_in = source_in.unwrap_or(v.source_in);
        let (timing, source_in) = match self.videos.info(&v.path) {
            Some(info) => mvs_core::video::clamp(&timing, new_source_in, info.duration),
            None => {
                // Not probed: keep the out it has rather than none.
                let out = timing.out.or(layer.timing.out);
                (Timing { out, ..timing }, new_source_in.max(0.0))
            }
        };
        let set_timing = Command::SetTiming { id, timing };
        if source_in == v.source_in {
            return set_timing;
        }
        Command::Batch(vec![
            Command::SetParam {
                layer: id,
                path: "content.source_in".into(),
                value: source_in.into(),
            },
            set_timing,
        ])
    }

    /// Reopens the audio device if its stream stopped (another app, such as
    /// OBS Studio, reset it), and says so.
    fn recover_audio(&mut self) {
        let Some(out) = &mut self.output else {
            return;
        };
        match out.recover() {
            Some(Recovery::Reopened { device }) => {
                self.pending_seek = None;
                self.messages
                    .push(format!("Audio device reset; reopened {device}"));
            }
            Some(Recovery::Lost(e)) => {
                self.messages = vec![format!("Audio device lost, retrying: {e}")];
            }
            None => {}
        }
    }

    /// Keeps the audio engine's padding and the analysis track in step with
    /// the project.
    fn sync_audio(&mut self) {
        let Some(loaded) = &self.loaded else {
            return;
        };
        let project = self.doc.project();
        let padding = (project.padding.head, project.padding.tail);
        if let Some(out) = &mut self.output
            && self.padding_sent != Some(padding)
        {
            out.set_padding(padding.0, padding.1);
            self.padding_sent = Some(padding);
        }
        let params = AnalysisParams::for_project(project, loaded.audio.duration());
        // A drag of fps, head padding or a crossover analyses once, when
        // it ends (`features/project-settings.md` → Side effects).
        if self.analysis_params.as_ref() != Some(&params) && !self.doc.in_gesture() {
            self.analysis_job = Some(AnalysisJob::spawn(loaded.audio.clone(), params.clone()));
            self.analysis_params = Some(params);
            if self.analysis.take().is_some() {
                // Audio modulators read silence until the new track is done.
                self.seek_reset();
            }
        }
    }

    /// Each script layer's problem, for the layer list and the inspector.
    fn script_problems(&self) -> BTreeMap<LayerId, String> {
        let pipeline = self.preview.as_ref().map(|p| &p.pipeline);
        self.doc
            .project()
            .layers
            .iter()
            .filter_map(|l| {
                let Content::Script(s) = &l.content else {
                    return None;
                };
                let problem = self.scripts.error(&s.path, "script").or_else(|| {
                    let view = pipeline?.script_view(l.id)?;
                    view.problem()
                        .map(|p| p.lines().next().unwrap_or_default().to_string())
                })?;
                Some((l.id, problem))
            })
            .collect()
    }

    /// Each user shader file's status, for the layer list and the
    /// inspector: the version running, and why the current one doesn't
    /// (the file can't be read, or it doesn't compile).
    fn shader_statuses(&self) -> BTreeMap<String, ShaderStatus> {
        let pipeline = self.preview.as_ref().map(|p| &p.pipeline);
        // A file the preview hasn't drawn yet has no status.
        user::sources(self.doc.project())
            .into_iter()
            .filter_map(|path| {
                let status = pipeline.and_then(|p| p.shader_status(path)).cloned();
                let status = match self.scripts.error(path, "shader") {
                    Some(e) => ShaderStatus {
                        error: Some(e),
                        ..status.unwrap_or_default()
                    },
                    None => status?,
                };
                Some((path.to_owned(), status))
            })
            .collect()
    }

    fn audio_len(&self) -> f64 {
        self.loaded.as_ref().map_or(0.0, |l| l.audio.duration())
    }

    /// Project end in seconds.
    fn project_end(&self) -> f64 {
        self.doc.project().duration(self.audio_len())
    }

    fn last_frame(&self) -> u64 {
        frame_count(self.project_end(), self.fps()).saturating_sub(1)
    }

    fn fps(&self) -> u32 {
        self.doc.project().output.fps.max(1)
    }

    fn clock(&self) -> f64 {
        self.output
            .as_ref()
            .filter(|_| self.loaded.is_some())
            .map_or(self.local_t, AudioOutput::clock)
    }

    fn is_playing(&self) -> bool {
        self.output.as_ref().is_some_and(AudioOutput::is_playing)
    }

    fn clock_frame(&self) -> u64 {
        frame_at(self.clock(), self.fps()).min(self.last_frame())
    }

    /// Whether the audio clock has caught up with a seek made while playing.
    fn seek_arrived(&self, pending: u64) -> bool {
        !self.is_playing() || (pending..=pending + CATCH_UP_CAP).contains(&self.clock_frame())
    }

    fn current_frame(&self) -> u64 {
        match self.pending_seek {
            Some(p) if !self.seek_arrived(p) => p,
            _ => self.clock_frame(),
        }
    }

    fn toggle_play(&mut self) {
        let Some(out) = self.output.as_ref().filter(|_| self.loaded.is_some()) else {
            return;
        };
        if out.is_playing() {
            out.pause();
        } else {
            out.play();
        }
    }

    fn move_playhead(&mut self, t: f64, scrub: bool) {
        let t = t.clamp(0.0, self.project_end());
        match self.output.as_ref().filter(|_| self.loaded.is_some()) {
            Some(out) if scrub => out.scrub(t),
            Some(out) => out.seek(t),
            None => self.local_t = t,
        }
    }

    /// A seek: stateful layers follow their seek mode.
    fn seek(&mut self, t: f64, scrub: bool) {
        self.move_playhead(t, scrub);
        if self.is_playing() {
            let t = t.clamp(0.0, self.project_end());
            self.pending_seek = Some(frame_at(t, self.fps()).min(self.last_frame()));
        }
        self.seek_reset();
    }

    fn seek_reset(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.pipeline.reset();
        }
    }

    /// The selected layer's modulated parameters at the frame on screen, for
    /// the inspector's meters.
    fn readings(&self) -> BTreeMap<String, Reading> {
        let project = self.doc.project();
        let (Some(layer), Some(preview)) = (
            self.selected.and_then(|id| project.layer(id)),
            self.preview.as_ref(),
        ) else {
            return BTreeMap::new();
        };
        let frame = self
            .shown
            .as_ref()
            .map_or_else(|| self.current_frame(), |s| s.frame);
        let audio = audio_features(&self.analysis);
        let pipeline = &preview.pipeline;
        let modulation = pipeline.modulation();
        let declared = pipeline
            .declarations(layer)
            .zip(layer.content.declared_params())
            .map(|(d, stored)| Declared {
                params: d.params,
                stored,
            });
        layer
            .modulation
            .keys()
            .filter_map(|path| {
                let r = modulation
                    .reading(project, audio, layer, path, frame)
                    .or_else(|| {
                        declared_reading(project, audio, layer, declared?, modulation, path, frame)
                    })?;
                Some((path.clone(), r))
            })
            .collect()
    }

    fn seek_frame(&mut self, n: u64) {
        self.seek(frame_time(n, self.fps()), false);
    }

    /// A seek that plays a scrub snippet at `n` while paused (frame and beat
    /// steps), so the playhead can be placed by ear.
    fn seek_frame_audible(&mut self, n: u64) {
        self.seek(frame_time(n, self.fps()), true);
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input()
            || self.export.is_modal()
            || self.dialogs.is_busy()
            || self.unsaved.is_open()
        {
            return;
        }
        use egui::{Key, Modifiers};
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        let shift = Modifiers::SHIFT;
        let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        if pressed(Modifiers::NONE, Key::Space) {
            self.toggle_play();
        }
        if pressed(Modifiers::NONE, Key::Home) {
            self.seek_frame(0);
        }
        if pressed(Modifiers::NONE, Key::End) {
            self.seek_frame(self.last_frame());
        }
        // Most specific first: `consume_key` ignores extra Shift.
        if pressed(shift, Key::ArrowRight) {
            let n = beat_step(
                self.doc.project(),
                self.current_frame(),
                true,
                self.last_frame(),
            );
            self.seek_frame_audible(n);
        }
        if pressed(shift, Key::ArrowLeft) {
            let n = beat_step(
                self.doc.project(),
                self.current_frame(),
                false,
                self.last_frame(),
            );
            self.seek_frame_audible(n);
        }
        if pressed(Modifiers::NONE, Key::ArrowRight) {
            // A forward step simulates one frame, like export; not a seek.
            // While paused it plays a scrub snippet there.
            let n = (self.current_frame() + 1).min(self.last_frame());
            self.move_playhead(frame_time(n, self.fps()), true);
        }
        if pressed(Modifiers::NONE, Key::ArrowLeft) {
            let n = self.current_frame().saturating_sub(1);
            self.seek_frame_audible(n);
        }
        if pressed(cmd_shift, Key::Z) {
            self.history(Document::redo);
        }
        if pressed(Modifiers::COMMAND, Key::Z) {
            self.history(Document::undo);
        }
        // Selected keys take Delete before the selected layer.
        if self.strip.has_selected_keys() && pressed(Modifiers::NONE, Key::Delete) {
            let actions = self.strip.delete_keys(self.doc.project());
            let playhead = frame_time(self.current_frame(), self.fps());
            self.strip_actions(actions, playhead);
        }
        if let Some(id) = self.selected {
            if pressed(Modifiers::NONE, Key::Delete) {
                self.list_action(ListAction::Remove(id));
            }
            if pressed(Modifiers::COMMAND, Key::D) {
                self.list_action(ListAction::Duplicate(id));
            }
            if pressed(Modifiers::NONE, Key::S) {
                self.split_selected();
            }
            for (key, step) in [
                (Key::ArrowUp, Move::Up),
                (Key::ArrowDown, Move::Down),
                (Key::PageUp, Move::Top),
                (Key::PageDown, Move::Bottom),
            ] {
                // With Shift, the layer's chain moves along.
                if pressed(cmd_shift, key) {
                    self.move_selected_chain(step);
                }
                if pressed(Modifiers::COMMAND, key) {
                    self.move_selected(step);
                }
            }
        }
        if pressed(Modifiers::COMMAND, Key::S) {
            self.save();
        }
        if pressed(Modifiers::COMMAND, Key::O) {
            self.open_dialog();
        }
        // Before Ctrl+E, which would also match with Shift held.
        if pressed(cmd_shift, Key::E) && is_started(self.doc.project()) {
            self.export_frame_dialog();
        }
        if pressed(Modifiers::COMMAND, Key::E) && is_started(self.doc.project()) {
            self.open_export();
        }
    }

    fn layer_ids(&self) -> Vec<LayerId> {
        self.doc.project().layers.iter().map(|l| l.id).collect()
    }

    /// Undo or redo, then the selection follows the layers.
    fn history(&mut self, step: fn(&mut Document) -> bool) {
        let old = self.layer_ids();
        step(&mut self.doc);
        self.selected = selection_after(&old, &self.layer_ids(), self.selected);
    }

    /// Applies a layer command as one undo step; the selection follows.
    fn apply_layers(&mut self, cmd: Command) {
        let old = self.layer_ids();
        match self.doc.apply(cmd) {
            Ok(()) => self.selected = selection_after(&old, &self.layer_ids(), self.selected),
            Err(e) => self.messages = vec![format!("Layers not changed: {e}")],
        }
    }

    /// Adds `layer` above the selection, or on top, and selects it.
    fn add_layer(&mut self, layer: Layer) {
        let index = insert_index(self.doc.project(), self.selected);
        self.apply_layers(Command::AddLayer {
            index,
            layer: Box::new(layer),
        });
    }

    fn list_action(&mut self, action: ListAction) {
        let set = |layer: LayerId, path: &str, value: serde_json::Value| Command::SetParam {
            layer,
            path: path.into(),
            value,
        };
        match action {
            ListAction::AddImage => self.add_image_dialog(),
            ListAction::AddVideo => self.add_video_dialog(),
            ListAction::AddScript => self.add_script_dialog(),
            ListAction::AddFilterFile => self.add_shader_dialog(true),
            ListAction::AddShader => self.add_shader_dialog(false),
            ListAction::AddText => {
                let id = self.doc.alloc_layer_id();
                self.inspector.focus_text();
                self.add_layer(Layer::new(
                    id,
                    "Text",
                    1,
                    Content::Text(TextContent::default()),
                ));
            }
            ListAction::AddFilter(filter) => {
                let Some(def) = mvs_render::filter::find(&filter) else {
                    return;
                };
                let scope = self.new_filter_scope();
                let id = self.doc.alloc_layer_id();
                self.add_layer(Layer::new(
                    id,
                    &def.name,
                    1,
                    Content::Filter(FilterContent {
                        filter,
                        scope,
                        ..FilterContent::default()
                    }),
                ));
            }
            ListAction::Select(id) => self.selected = Some(id),
            ListAction::SelectProject => self.selected = None,
            ListAction::SetEnabled(id, on) => self.apply_layers(set(id, "enabled", on.into())),
            ListAction::Rename(id, name) => {
                if self.doc.project().layer(id).is_some_and(|l| l.name != name) {
                    self.apply_layers(set(id, "name", name.into()));
                }
            }
            ListAction::Remove(id) => self.apply_layers(Command::RemoveLayer { id }),
            ListAction::Duplicate(id) => {
                let project = self.doc.project();
                let (Some(index), Some(original)) = (project.layer_index(id), project.layer(id))
                else {
                    return;
                };
                let names = project.layers.iter().map(|l| l.name.as_str());
                let name = duplicate_name(names, &original.name);
                let mut copy = original.clone();
                copy.name = name;
                copy.id = self.doc.alloc_layer_id();
                self.apply_layers(Command::AddLayer {
                    index: index + 1,
                    layer: Box::new(copy),
                });
            }
            ListAction::MoveTo(id, to_index) => {
                self.selected = Some(id);
                self.apply_layers(Command::MoveLayer { id, to_index });
            }
            ListAction::MoveChain(id, to) => {
                self.selected = Some(id);
                self.move_chain(id, |_, _| Some(to));
            }
        }
    }

    /// Moves layer `id` with its chain ([`chain_at`]) to the start index
    /// `target` gives for the layer count and the chain, as one undo step.
    fn move_chain(
        &mut self,
        id: LayerId,
        target: impl FnOnce(usize, &std::ops::RangeInclusive<usize>) -> Option<usize>,
    ) {
        let project = self.doc.project();
        let Some(from) = project.layer_index(id) else {
            return;
        };
        let chain = chain_at(&project.layers, from);
        let Some(to) = target(project.layers.len(), &chain) else {
            return;
        };
        let moves = chain_moves(&self.layer_ids(), &chain, to)
            .into_iter()
            .map(|(id, to_index)| Command::MoveLayer { id, to_index })
            .collect();
        self.apply_layers(Command::Batch(moves));
    }

    /// Ctrl+Shift+↑/↓ and Ctrl+Shift+PgUp/PgDn: moves the selected layer
    /// with its chain.
    fn move_selected_chain(&mut self, step: Move) {
        if let Some(id) = self.selected {
            self.move_chain(id, |len, chain| chain_move_target(len, chain, step));
        }
    }

    /// S, or Split in the inspector: splits the selected video layer at the
    /// playhead (`features/video-layer.md` → Timeline). The copy, with the
    /// second half, goes directly above and becomes the selection. One undo
    /// step.
    fn split_selected(&mut self) {
        let Some(id) = self.selected else {
            return;
        };
        let t = frame_time(self.current_frame(), self.fps());
        let project = self.doc.project();
        let (Some(index), Some(layer)) = (project.layer_index(id), project.layer(id)) else {
            return;
        };
        let Content::Video(v) = &layer.content else {
            return;
        };
        let Some((first, second, source_in)) =
            mvs_core::video::split(&layer.timing, v.source_in, t, self.fps())
        else {
            return;
        };
        let names = project.layers.iter().map(|l| l.name.as_str());
        let mut copy = layer.clone();
        copy.name = duplicate_name(names, &layer.name);
        copy.timing = second;
        if let Content::Video(v) = &mut copy.content {
            v.source_in = source_in;
        }
        copy.id = self.doc.alloc_layer_id();
        self.apply_layers(Command::Batch(vec![
            Command::SetTiming { id, timing: first },
            Command::AddLayer {
                index: index + 1,
                layer: Box::new(copy),
            },
        ]));
    }

    /// Ctrl+↑/↓ and Ctrl+PgUp/PgDn: moves the selected layer.
    fn move_selected(&mut self, step: Move) {
        let Some(id) = self.selected else {
            return;
        };
        let project = self.doc.project();
        let Some(from) = project.layer_index(id) else {
            return;
        };
        if let Some(to_index) = move_target(project.layers.len(), from, step) {
            self.apply_layers(Command::MoveLayer { id, to_index });
        }
    }

    /// A file dialog starting in the project's folder.
    fn dialog(&self, title: &str) -> rfd::AsyncFileDialog {
        let dialog = rfd::AsyncFileDialog::new().set_title(title);
        if self.base_dir.is_dir() {
            dialog.set_directory(&self.base_dir)
        } else {
            dialog
        }
    }

    /// Acts on a path picked in a file dialog.
    fn picked(&mut self, pick: Pick, path: PathBuf) {
        match pick {
            Pick::Open => self.open(&path),
            Pick::AddImage => self.add_image(path),
            Pick::AddScript => self.add_script(path),
            Pick::AddFilterFile => self.add_shader(path, true),
            Pick::AddShader => self.add_shader(path, false),
            Pick::AddVideo => self.probe_video(path, None),
            Pick::Replace(layer)
                if self
                    .doc
                    .project()
                    .layer(layer)
                    .is_some_and(|l| matches!(l.content, Content::Video(_))) =>
            {
                self.probe_video(path, Some(layer));
            }
            Pick::Replace(layer) => {
                let value = self.stored_path(path).into();
                let Some(path) = self
                    .doc
                    .project()
                    .layer(layer)
                    .and_then(|l| l.content.file_param())
                else {
                    return;
                };
                let path = path.into();
                if let Err(e) = self.doc.apply(Command::SetParam { layer, path, value }) {
                    self.messages = vec![format!("Not changed: {e}")];
                }
            }
            Pick::ExportTo => self.export.set_output(&path),
            Pick::ExportFrame(frame) => {
                if self.is_playing() {
                    self.toggle_play();
                }
                self.export.export_frame(path, frame);
            }
            Pick::Ffmpeg => self.set_ffmpeg(Some(path)),
        }
    }

    /// A picked file as a stored media path, relative to the project's
    /// folder when inside it.
    fn stored_path(&self, path: PathBuf) -> String {
        let path = std::path::absolute(&path).unwrap_or(path);
        let base = self.base_dir.to_string_lossy();
        media_path::rebase(&path.to_string_lossy(), &base, &base)
    }

    /// Add image: picks a PNG or JPEG to add over the whole track.
    fn add_image_dialog(&mut self) {
        let dialog = self
            .dialog("Add an image layer")
            .add_filter("Image", &["png", "jpg", "jpeg"]);
        self.dialogs.request(Pick::AddImage, dialog, Mode::Open);
    }

    /// Adds the image at `path` over the whole track. The first image layer
    /// covers the canvas; later ones show at their own pixel size.
    fn add_image(&mut self, path: PathBuf) {
        let path = std::path::absolute(&path).unwrap_or(path);
        let base = self.base_dir.to_string_lossy();
        let stored = media_path::rebase(&path.to_string_lossy(), &base, &base);
        let project = self.doc.project();
        let first = !project
            .layers
            .iter()
            .any(|l| matches!(l.content, Content::Image(_)));
        let mut content = ImageContent {
            path: stored.clone(),
            ..ImageContent::default()
        };
        let mut scale = 1.0;
        if first {
            content.fit = Fit::Cover;
        } else {
            content.fit = Fit::Contain;
            let out = &project.output;
            match mvs_render::image::dimensions(&path) {
                Ok(size) => scale = native_scale(size, [out.width, out.height]),
                Err(e) => self
                    .messages
                    .push(format!("Couldn't read the size of {}: {e}", path.display())),
            }
        }
        let id = self.doc.alloc_layer_id();
        let mut layer = Layer::new(id, media_layer_name(&stored), 1, Content::Image(content));
        layer.compositing.transform.set_scale(scale);
        self.add_layer(layer);
    }

    /// Video…: picks one video file to add at the playhead.
    fn add_video_dialog(&mut self) {
        let dialog = self
            .dialog("Add a video layer")
            .add_filter("Video", &VIDEO_TYPES);
        self.dialogs.request(Pick::AddVideo, dialog, Mode::Open);
    }

    /// Probes a chosen video file; [`App::finish_pending_video`] adds the
    /// layer or replaces the file when that's done.
    fn probe_video(&mut self, path: PathBuf, replace: Option<LayerId>) {
        let stored = self.stored_path(path);
        let resolved = media_path::resolve(&self.base_dir.to_string_lossy(), &stored);
        if let Some(old) = self.pending_video.take() {
            self.videos.forget(&old.resolved);
        }
        self.videos.probe(&resolved);
        self.pending_video = Some(PendingVideo {
            resolved,
            stored,
            replace,
        });
    }

    /// Add script: picks a `.lua` file to add over the whole track.
    fn add_script_dialog(&mut self) {
        let dialog = self
            .dialog("Add a script layer")
            .add_filter("Lua script", &["lua"]);
        self.dialogs.request(Pick::AddScript, dialog, Mode::Open);
    }

    /// From file… and Shader…: picks a `.wgsl` file, used as a filter or as
    /// a shader layer.
    fn add_shader_dialog(&mut self, filter: bool) {
        let (title, pick) = if filter {
            ("Add a filter from a shader file", Pick::AddFilterFile)
        } else {
            ("Add a shader layer", Pick::AddShader)
        };
        let dialog = self.dialog(title).add_filter("WGSL shader", &["wgsl"]);
        self.dialogs.request(pick, dialog, Mode::Open);
    }

    /// Adds the shader file at `path` over the whole track: as a filter
    /// with the scope Add… → Filter gives a built-in, or as a shader layer.
    fn add_shader(&mut self, path: PathBuf, filter: bool) {
        let source = self.stored_path(path);
        let content = if filter {
            Content::Filter(FilterContent {
                source: source.clone(),
                scope: self.new_filter_scope(),
                ..FilterContent::default()
            })
        } else {
            Content::Shader(ShaderContent {
                source: source.clone(),
                ..ShaderContent::default()
            })
        };
        let id = self.doc.alloc_layer_id();
        let name = media_layer_name(&source);
        self.add_layer(Layer::new(id, name, new_seed(), content));
    }

    /// A new filter's scope: over the selected layer, or over everything
    /// when nothing is selected (`features/filter-layers.md` → UI).
    fn new_filter_scope(&self) -> FilterScope {
        if self.selected.is_some() {
            FilterScope::Layer
        } else {
            FilterScope::Below
        }
    }

    /// Adds the script at `path` over the whole track, with a fresh seed.
    // TODO(script): copy from the library into the project's scripts folder.
    fn add_script(&mut self, path: PathBuf) {
        let stored = self.stored_path(path);
        let content = ScriptContent {
            path: stored.clone(),
            ..ScriptContent::default()
        };
        let id = self.doc.alloc_layer_id();
        let name = media_layer_name(&stored);
        self.add_layer(Layer::new(id, name, new_seed(), Content::Script(content)));
    }

    /// The right-hand panel: the layer list above the inspector, with a
    /// draggable split. The inspector shows the selected layer, or the
    /// Project view.
    fn layer_panel(&mut self, ui: &mut egui::Ui) {
        let problems = self.script_problems();
        let shaders = self.shader_statuses();
        let label = self.display_name().unwrap_or_else(|| "Project".into());
        let show_list = |app: &mut Self, ui: &mut egui::Ui| {
            let media = MediaState {
                images: &app.images,
                videos: &app.videos,
                families: &app.families,
                scripts: &problems,
                shaders: &shaders,
            };
            let actions = app
                .layer_list
                .show(ui, app.doc.project(), app.selected, media, &label);
            for action in actions {
                app.list_action(action);
            }
        };
        let max = (ui.available_height() - 120.0).max(80.0);
        let list = egui::Panel::top("layer_list")
            .resizable(true)
            .default_size(self.settings.layer_list_height)
            .size_range(80.0..=max)
            .show(ui, |ui| {
                // Fills the panel, so a short list doesn't shrink the split.
                ui.set_min_height(ui.available_height());
                show_list(self, ui);
            });
        self.settings.layer_list_height = list.response.rect.height();
        let time = self.time_context();
        let readings = self.readings();
        egui::CentralPanel::default().show(ui, |ui| {
            let project = self.doc.project();
            let layer = self.selected.and_then(|id| project.layer(id));
            if layer.is_none() {
                // Ends a text field's gesture if its layer just went away.
                let edits = self.inspector.show(ui, None, &time, &self.families);
                self.inspector_edits(edits);
                let info = ProjectInfo {
                    project: self.doc.project(),
                    path: self.project_path.as_ref().map(|p| p.display().to_string()),
                    song: self.loaded.as_ref().map(|l| SongInfo {
                        len: l.audio.duration(),
                        sample_rate: l.audio.sample_rate,
                        channels: l.audio.source_channels,
                    }),
                    end: self.project_end(),
                    frames: frame_count(self.project_end(), self.fps()),
                };
                let edits = project_view::show(ui, &info);
                self.project_edits(edits);
                return;
            }
            let inspected = layer.map(|layer| Inspected {
                project,
                layer,
                media_error: layer_error(
                    layer,
                    MediaState {
                        images: &self.images,
                        videos: &self.videos,
                        families: &self.families,
                        scripts: &problems,
                        shaders: &shaders,
                    },
                ),
                readings: &readings,
                script: self
                    .preview
                    .as_ref()
                    .and_then(|p| p.pipeline.script_view(layer.id)),
                shader: layer.content.user_shader().and_then(|s| shaders.get(s)),
                declared: self
                    .preview
                    .as_ref()
                    .and_then(|p| p.pipeline.declarations(layer)),
            });
            let edits = self.inspector.show(ui, inspected, &time, &self.families);
            self.inspector_edits(edits);
        });
    }

    /// Turns the Project view's edits into commands
    /// (`features/project-settings.md`).
    fn project_edits(&mut self, edits: Vec<ProjectEdit>) {
        for edit in edits {
            // Whether the script layers restart now: after an edit of the
            // output size or fps, or after a gesture that made one.
            let mut restart = false;
            if !self.doc.in_gesture()
                && let Some(g) = self.project_gesture.take()
            {
                // Something else ended it (an undo mid-drag).
                restart = g.restart;
            }
            let cmd = match edit {
                ProjectEdit::Begin => {
                    self.doc.begin_gesture();
                    self.project_gesture = Some(ProjectGesture {
                        base: self.doc.project().clone(),
                        restart: false,
                    });
                    None
                }
                ProjectEdit::End => {
                    self.doc.end_gesture();
                    restart = self.project_gesture.take().is_some_and(|g| g.restart);
                    None
                }
                ProjectEdit::Set(path, value) => {
                    let output = RESTART_PATHS.contains(&path.as_str());
                    match &mut self.project_gesture {
                        Some(g) => g.restart |= output,
                        None => restart = output,
                    }
                    Some(Command::SetProjectSetting { path, value })
                }
                ProjectEdit::HeadPadding(head) => {
                    let base = self.project_gesture.as_ref().map(|g| &g.base);
                    Some(base.unwrap_or(self.doc.project()).head_padding_change(head))
                }
            };
            if let Some(cmd) = cmd
                && let Err(e) = self.doc.apply(cmd)
            {
                self.messages = vec![format!("Project not changed: {e}")];
            }
            if restart {
                self.restart_scripts();
            }
        }
    }

    /// Starts every script layer fresh at the playhead, as its Reset does.
    fn restart_scripts(&mut self) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        for layer in &self.doc.project().layers {
            if matches!(layer.content, Content::Script(_)) {
                preview.pipeline.restart_script(layer.id);
            }
        }
    }

    /// What the inspector's time fields count on.
    fn time_context(&self) -> TimeContext {
        TimeContext {
            grid: Grid::of(self.doc.project()),
            playhead: frame_time(self.current_frame(), self.fps()),
            frame: self.current_frame(),
            end: self.project_end(),
        }
    }

    /// Turns the inspector's edits into commands on the selected layer.
    fn inspector_edits(&mut self, edits: Vec<Edit>) {
        for edit in edits {
            let cmd = match edit {
                Edit::Begin => {
                    self.doc.begin_gesture();
                    continue;
                }
                Edit::End => {
                    self.doc.end_gesture();
                    continue;
                }
                Edit::Set(path, value) => (path, value),
                Edit::Modulate(path, modulator) => {
                    let Some(layer) = self.selected else {
                        continue;
                    };
                    let cmd = Command::SetModulation {
                        layer,
                        path,
                        modulator: modulator.map(|m| *m),
                    };
                    if let Err(e) = self.doc.apply(cmd) {
                        self.messages = vec![format!("Not changed: {e}")];
                    }
                    continue;
                }
                Edit::Timing(timing) => {
                    let Some(id) = self.selected else {
                        continue;
                    };
                    if let Err(e) = self.doc.apply(self.timing_command(id, timing)) {
                        self.messages = vec![format!("Not changed: {e}")];
                    }
                    continue;
                }
                Edit::Keys(path, keys) => {
                    let Some(layer) = self.selected else {
                        continue;
                    };
                    let cmd = Command::SetKeyframes { layer, path, keys };
                    if let Err(e) = self.doc.apply(cmd) {
                        self.messages = vec![format!("Not changed: {e}")];
                    }
                    continue;
                }
                Edit::Seek(n) => {
                    self.seek_frame(n);
                    continue;
                }
                Edit::RestartScript => {
                    if let (Some(id), Some(preview)) = (self.selected, &mut self.preview) {
                        preview.pipeline.restart_script(id);
                    }
                    continue;
                }
                Edit::Randomize => ("seed".into(), new_seed().into()),
                Edit::Replace => {
                    self.replace_dialog();
                    continue;
                }
                Edit::Split => {
                    self.split_selected();
                    continue;
                }
            };
            let Some(layer) = self.selected else {
                continue;
            };
            let (path, value) = cmd;
            if let Err(e) = self.doc.apply(Command::SetParam { layer, path, value }) {
                self.messages = vec![format!("Not changed: {e}")];
            }
        }
    }

    /// Replace…: picks a new file for the selected layer's image or script.
    fn replace_dialog(&mut self) {
        let Some(layer) = self.selected.and_then(|id| self.doc.project().layer(id)) else {
            return;
        };
        let dialog = match &layer.content {
            Content::Image(_) => self
                .dialog("Replace the image")
                .add_filter("Image", &["png", "jpg", "jpeg"]),
            Content::Script(_) => self
                .dialog("Replace the script")
                .add_filter("Lua script", &["lua"]),
            Content::Video(_) => self
                .dialog("Replace the video")
                .add_filter("Video", &VIDEO_TYPES),
            Content::Filter(f) if !f.is_user() => return,
            Content::Filter(_) | Content::Shader(_) => self
                .dialog("Replace the shader file")
                .add_filter("WGSL shader", &["wgsl"]),
            Content::Text(_) => return,
        };
        self.dialogs
            .request(Pick::Replace(layer.id), dialog, Mode::Open);
    }

    /// The project file's name, if it has one.
    fn project_name(&self) -> Option<String> {
        let path = self.project_path.as_ref()?;
        path.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    /// What the window title and the Project row call the project: its
    /// file name, or its song's before the first save.
    fn display_name(&self) -> Option<String> {
        match (self.project_name(), &self.doc.project().audio) {
            (Some(n), _) => Some(n),
            (None, Some(a)) => Some(format!("{} (unsaved)", a.path)),
            (None, None) => None,
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let name = self.display_name();
        let dirty = if self.doc.is_dirty() { "*" } else { "" };
        let title = match name {
            Some(n) => format!("{n}{dirty} — mvs"),
            None => "mvs".into(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Ctrl+O: picks a project or audio file with the OS file dialog,
    /// asking first about unsaved changes.
    fn open_dialog(&mut self) {
        if self.doc.is_dirty() {
            self.unsaved.ask(After::Open);
        } else {
            self.show_open_dialog();
        }
    }

    fn show_open_dialog(&mut self) {
        let dialog = self
            .dialog("Open a project or a song")
            .add_filter("Project or audio", &["json", "mp3", "flac"])
            .add_filter("mvs project", &["json"])
            .add_filter("Audio", &["mp3", "flac"]);
        self.dialogs.request(Pick::Open, dialog, Mode::Open);
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .button("Open…")
                .on_hover_text(
                    "Open a .mvs.json project, or an MP3/FLAC to start a new one (Ctrl+O)",
                )
                .clicked()
            {
                self.open_dialog();
            }
            if is_started(self.doc.project())
                && ui
                    .button("Export…")
                    .on_hover_text("Render the project to an MP4 with ffmpeg (Ctrl+E)")
                    .clicked()
            {
                self.open_export();
            }
            if is_started(self.doc.project())
                && ui
                    .button("Export frame…")
                    .on_hover_text("Save the frame at the playhead as a PNG (Ctrl+Shift+E)")
                    .clicked()
            {
                self.export_frame_dialog();
            }
            // Settings… and the preview's controls at the right end. The
            // project's path is in the Project view.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("Settings…")
                    .on_hover_text("App settings: where ffmpeg is, the video proxy cache")
                    .clicked()
                {
                    self.settings_window.open();
                }
                if is_started(self.doc.project()) {
                    ui.separator();
                    self.preview_controls(ui);
                }
            });
        });
        if let Some(job) = &self.decode {
            ui.add(egui::ProgressBar::new(job.progress()).text("Decoding…"));
        }
        for m in &self.messages {
            ui.label(m);
        }
    }

    /// The preview size, the preview scale and the stats readout, laid out
    /// right to left in the top bar.
    fn preview_controls(&mut self, ui: &mut egui::Ui) {
        {
            let size = &mut self.settings.preview_size;
            egui::ComboBox::from_id_salt("preview_size")
                .selected_text(size.label())
                .width(48.0)
                .show_ui(ui, |ui| {
                    for s in PreviewSize::ALL {
                        ui.selectable_value(size, s, s.label());
                    }
                })
                .response
                .on_hover_text(
                    "Preview size: fit to the space, or 1:1 or ½ of the output's pixels \
                         (scroll or drag to pan)",
                );
            ui.label("Preview size:");
        }
        ui.separator();
        for (scale, label) in [
            (PreviewScale::Quarter, "¼"),
            (PreviewScale::Half, "½"),
            (PreviewScale::Full, "1"),
        ] {
            ui.selectable_value(&mut self.scale, scale, label)
                .on_hover_text("Preview scale: the resolution the preview renders at");
        }
        ui.label("Preview scale:");
        ui.separator();
        let fps_now = self.stats.fps();
        let readout = egui::Label::new(
            egui::RichText::new(format!(
                "{fps_now} fps  {:.1} ms  skipped {} ({} drift)",
                self.stats.frame_ms(),
                self.stats.skipped,
                self.stats.drift_events,
            ))
            .monospace(),
        )
        .sense(egui::Sense::click());
        if ui
            .add(readout)
            .on_hover_text("Click for the profile: where each frame's time goes")
            .clicked()
        {
            self.show_profile = !self.show_profile;
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let fps = self.fps();
        let frame = self.current_frame();
        let t = frame_time(frame, fps);
        let project = self.doc.project();
        let position = bar_beat(project.beat_at(t), project.tempo.beats_per_bar);
        let playing = self.is_playing();
        let mut toggle = false;
        ui.horizontal(|ui| {
            let can_play = self.loaded.is_some() && self.output.is_some();
            toggle = ui
                .add_enabled(
                    can_play,
                    egui::Button::new(if playing { "Pause" } else { "Play" }),
                )
                .on_hover_text("Play/pause (Space)")
                .clicked();
            ui.separator();
            ui.heading(position);
            ui.monospace(format!("{}  frame {frame}", timecode(frame, fps),));
            ui.separator();
            ui.checkbox(&mut self.settings.loop_scrub, "Loop scrub").on_hover_text(
                "While the mouse button is held on the timeline, repeat the audio at the playhead",
            );
            if self.settings.loop_scrub {
                ui.add(
                    egui::DragValue::new(&mut self.settings.loop_frames)
                        .range(1..=30)
                        .suffix(" fr"),
                )
                .on_hover_text("Loop length in frames");
            }
            ui.separator();
            self.tempo_controls(ui, t);
            if let Some(job) = &self.analysis_job {
                ui.separator();
                ui.label(format!("Analyzing… {:.0}%", job.progress() * 100.0));
            }
        });
        if toggle {
            self.toggle_play();
        }
        self.strip(ui);
    }

    /// The BPM field and the "Beat 1 here" button. A drag on the BPM field
    /// is one undo step.
    fn tempo_controls(&mut self, ui: &mut egui::Ui, t: f64) {
        let project = self.doc.project();
        let old_bpm = project.tempo.bpm;
        let first_beat = project.audio_time(t);
        let mut bpm = old_bpm;
        let resp = ui
            .add(crate::form::bpm_drag(&mut bpm))
            .on_hover_text("Drag, or double-click to type");
        let downbeat = ui
            .button("Beat 1 here")
            .on_hover_text("Put a downbeat (the start of a bar) at the playhead")
            .clicked();
        let set = |path: &str, v: f64| Command::SetProjectSetting {
            path: path.into(),
            value: v.into(),
        };
        if resp.drag_started() {
            self.doc.begin_gesture();
        }
        let cmd = if resp.changed() && bpm != old_bpm {
            Some(set("tempo.bpm", bpm))
        } else if downbeat {
            Some(set("tempo.first_beat", first_beat))
        } else {
            None
        };
        if let Some(cmd) = cmd
            && let Err(e) = self.doc.apply(cmd)
        {
            self.messages = vec![format!("Tempo not changed: {e}")];
        }
        if resp.drag_stopped() {
            self.doc.end_gesture();
        }
    }

    /// The timeline strip under the transport, and what its input does.
    fn strip(&mut self, ui: &mut egui::Ui) {
        let pipeline = self.preview.as_ref().map(|p| &p.pipeline);
        let declared = |l: &Layer| Some(pipeline?.declarations(l)?.params);
        let cx = StripContext {
            project: self.doc.project(),
            end: self.project_end(),
            audio_len: self.audio_len(),
            peaks: self.loaded.as_ref().map(|l| &*l.peaks),
            playhead: frame_time(self.current_frame(), self.fps()),
            clock: self.clock(),
            playing: self.is_playing(),
            selected: self.selected,
            proxy_progress: self
                .doc
                .project()
                .layers
                .iter()
                .filter_map(|l| match &l.content {
                    Content::Video(v) => Some((l.id, self.videos.proxy_progress(&v.path)?)),
                    _ => None,
                })
                .collect(),
            declared: &declared,
        };
        let playhead = cx.playhead;
        let actions = self.strip.show(ui, &cx);
        self.strip_actions(actions, playhead);
    }

    /// Applies what the strip's input asked for. `playhead` is the time the
    /// strip showed it at.
    fn strip_actions(&mut self, actions: Vec<StripAction>, playhead: f64) {
        for action in actions {
            match action {
                StripAction::Playhead { t, first } => {
                    if self.settings.loop_scrub && !self.is_playing() && self.loop_at(t) {
                        continue;
                    }
                    // A Shift press starts at the playhead: nothing to seek.
                    if !(first && t == playhead) {
                        self.seek(t, !first);
                    }
                }
                StripAction::Released => {
                    if let Some(out) = &self.output {
                        out.stop_loop();
                    }
                }
                StripAction::Select(id) => self.selected = Some(id),
                StripAction::BeginGesture => self.doc.begin_gesture(),
                StripAction::EndGesture => self.doc.end_gesture(),
                StripAction::Keys { layer, path, keys } => {
                    let cmd = Command::SetKeyframes { layer, path, keys };
                    if let Err(e) = self.doc.apply(cmd) {
                        self.messages = vec![format!("Keys not changed: {e}")];
                    }
                }
                StripAction::Seek(n) => self.seek_frame(n),
                StripAction::Timing(id, timing) => {
                    if let Err(e) = self.doc.apply(self.timing_command(id, timing)) {
                        self.messages = vec![format!("Timing not changed: {e}")];
                    }
                }
                StripAction::Trim {
                    layer,
                    timing,
                    source_in,
                } => {
                    let cmd = self.clip_command(layer, timing, Some(source_in));
                    if let Err(e) = self.doc.apply(cmd) {
                        self.messages = vec![format!("Timing not changed: {e}")];
                    }
                }
            }
        }
    }

    /// Moves the playhead to `t` and repeats the audio there while the
    /// strip is held (the looping scrub snippet). `false` without audio.
    fn loop_at(&mut self, t: f64) -> bool {
        let (Some(out), Some(loaded)) = (&self.output, &self.loaded) else {
            return false;
        };
        let t = t.clamp(0.0, self.project_end());
        let len = f64::from(self.settings.loop_frames.max(1)) / f64::from(self.fps());
        let start = self.doc.project().audio_time(t);
        out.loop_snippet(
            t,
            LoopBuf::new(&loaded.audio, start, len, out.device_rate()),
        );
        self.seek_reset();
        true
    }

    /// One tick of the fixed-step simulation, then draws the frame if it
    /// changed.
    fn tick(&mut self, rs: Option<&RenderState>) {
        if self.pending_seek.is_some_and(|p| self.seek_arrived(p)) {
            self.pending_seek = None;
        }
        let target = self.current_frame();
        let last = self.preview.as_ref().and_then(|p| p.pipeline.simulated());
        let plan = plan_tick(last, target, CATCH_UP_CAP);
        self.stats.record_skip(plan.skipped);
        let playing = self.is_playing();

        let (Some(rs), Some(preview)) = (rs, self.preview.as_mut()) else {
            return;
        };
        let project = self.doc.project();
        let end = project.duration(self.loaded.as_ref().map_or(0.0, |l| l.audio.duration()));
        let media = Media {
            images: &self.images,
            fonts: &self.fonts,
            scripts: &self.scripts,
            videos: &self.videos,
        };
        let audio = AudioData {
            track: self.analysis.clone(),
            decoded: self.loaded.as_ref().map(|l| l.audio.clone()),
        };
        let scene = Scene {
            project,
            end,
            media: &media,
            audio: &audio,
        };
        preview.pipeline.set_playing(playing);
        if plan.reset {
            preview.pipeline.reset();
        }
        let watch = Stopwatch::start();
        for n in plan.steps {
            preview.pipeline.step(&scene, n);
        }
        self.profile.add("pipeline step", watch.ms());
        // Pending script work: a resimulation chunk, a Reset, a new load.
        preview.pipeline.settle(&scene);

        let media_version = (
            self.images.version(),
            self.fonts.version(),
            self.scripts.version(),
            self.videos.version(),
        );
        let scripts_version = preview.pipeline.scripts_version();
        // After a reset, warmed-up modulation may differ from before, even at
        // the same frame (a new analysis track resets too).
        let fresh = !plan.reset
            && self.shown.as_ref().is_some_and(|s| {
                s.frame == plan.draw
                    && s.scale == self.scale
                    && s.end == end
                    && s.media == media_version
                    && s.scripts == scripts_version
                    && s.project == *project
            });
        if fresh {
            return;
        }
        let timer = self.stats.start_frame();
        let watch = Stopwatch::start();
        let (texture, size) = preview.render(rs, &scene, plan.draw, self.scale);
        self.profile.add("preview render (CPU)", watch.ms());
        let done = self.gpu_done.clone();
        let sent = Stopwatch::start();
        rs.queue.on_submitted_work_done(move || {
            if let Ok(mut done) = done.lock() {
                done.push(sent.ms());
            }
        });
        self.stats.end_frame(timer);
        self.shown = Some(Shown {
            frame: plan.draw,
            scale: self.scale,
            project: project.clone(),
            end,
            media: media_version,
            scripts: preview.pipeline.scripts_version(),
            texture,
            size,
        });
    }

    /// The profile window: the last second's timings and video work, and
    /// each video layer's state, with Copy to paste them somewhere.
    fn settings_ui(&mut self, ctx: &egui::Context) {
        let detected = self.export.detected().cloned();
        let actions = self
            .settings_window
            .show(ctx, &self.settings, detected.as_ref());
        for action in actions {
            match action {
                SettingsAction::BrowseFfmpeg => {
                    let dialog = rfd::AsyncFileDialog::new().set_title("Where is ffmpeg?");
                    let dialog = if cfg!(windows) {
                        dialog.add_filter("ffmpeg", &["exe"])
                    } else {
                        dialog
                    };
                    self.dialogs.request(Pick::Ffmpeg, dialog, Mode::Open);
                }
                SettingsAction::SetFfmpeg(path) => self.set_ffmpeg(path),
                SettingsAction::SetProxyCap(gb) => {
                    self.settings.proxy_cap_gb = gb;
                    self.videos.set_proxy_cap(self.settings.proxy_cap_bytes());
                }
                SettingsAction::ClearProxies => self.videos.clear_cache(),
            }
        }
        if self.settings_window.wants_cache_size() {
            self.settings_window
                .set_cache_used(self.videos.cache_bytes());
        }
    }

    /// Uses `path` for ffmpeg from now on (`None`: the one on PATH), in
    /// export and video layers.
    fn set_ffmpeg(&mut self, path: Option<PathBuf>) {
        if path == self.settings.ffmpeg {
            return;
        }
        self.settings.ffmpeg = path;
        let ffmpeg = self.settings.ffmpeg_command();
        self.export.redetect(&ffmpeg);
        self.videos.set_ffmpeg(&ffmpeg);
    }

    /// Writes the settings if they changed since the last write. A failed
    /// write is reported once, until the next change.
    fn save_settings(&mut self) {
        if self.settings == self.settings_saved {
            return;
        }
        if let Some(path) = &self.settings_path
            && let Err(e) = settings::save(path, &self.settings)
        {
            self.messages.push(e);
        }
        self.settings_saved = self.settings.clone();
    }

    /// A close request with unsaved changes is held until the prompt is
    /// answered.
    fn hold_close(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && self.unsaved.stops_close(self.doc.is_dirty()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
    }

    fn unsaved_prompt(&mut self, ctx: &egui::Context) {
        let name = self.project_name();
        let Some((after, choice)) = self.unsaved.show(ctx, name.as_deref()) else {
            return;
        };
        // A failed save leaves the project dirty, and its message says why.
        let saved = choice == Choice::Save && {
            self.save();
            !self.doc.is_dirty()
        };
        let go = self.unsaved.proceeds(after, choice, saved);
        if go {
            match after {
                After::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                After::Open => self.show_open_dialog(),
            }
        }
    }

    fn profile_window(&mut self, ctx: &egui::Context) {
        if !self.show_profile {
            return;
        }
        let mut text = self.profile.report().to_owned();
        let videos = self.videos.describe();
        if !videos.is_empty() {
            text += "\n";
            text += &videos.join("\n");
        }
        text += &format!(
            "\nplaying: {}, preview scale: {:?}, output {}x{} @ {} fps",
            self.is_playing(),
            self.scale,
            self.doc.project().output.width,
            self.doc.project().output.height,
            self.fps(),
        );
        let mut open = true;
        egui::Window::new("Profile")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                if ui.button("Copy").clicked() {
                    ctx.copy_text(text.clone());
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(&text).monospace())
                        .wrap_mode(egui::TextWrapMode::Extend)
                        .selectable(true),
                );
            });
        self.show_profile = open;
    }

    /// The preview: fitted to the space, or at a fixed size in a scroll
    /// area that pans by its scrollbars or by dragging
    /// (`preview-playback.md` → Preview size).
    fn canvas(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let out = &self.doc.project().output;
        let (width, height) = (out.width, out.height);
        ui.painter()
            .rect_filled(avail, 0.0, egui::Color32::from_gray(16));
        let visible = match self.settings.preview_size.factor() {
            None => {
                let rect = letterbox(avail, width as f32 / height.max(1) as f32);
                self.paint_frame(ui, rect, rect, 0.0);
                ui.allocate_rect(avail, egui::Sense::hover());
                rect
            }
            Some(factor) => {
                let ppp = ui.ctx().pixels_per_point();
                let size = fixed_size(width, height, factor, ppp);
                let mut visible = avail;
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    // Smaller than the space: centered, like Fit.
                    let space = size.max(ui.available_size());
                    let (area, _) = ui.allocate_exact_size(space, egui::Sense::hover());
                    // On whole screen pixels, so 1:1 samples texel centers.
                    let min = (area.center() - size / 2.0).round_to_pixels(ppp);
                    let rect = egui::Rect::from_min_size(min, size);
                    visible = rect.intersect(ui.clip_rect());
                    // Clear of the floating scrollbars.
                    let s = ui.spacing().scroll;
                    let bar = s.bar_inner_margin + s.bar_width + s.bar_outer_margin;
                    self.paint_frame(ui, rect, visible, bar);
                });
                visible
            }
        };
        self.script_overlay(ui, visible);
    }

    /// The frame at `rect`, with its pixel size at the corner of the part
    /// in view, `inset` further in.
    fn paint_frame(&self, ui: &egui::Ui, rect: egui::Rect, visible: egui::Rect, inset: f32) {
        ui.painter().rect_filled(rect, 0.0, egui::Color32::BLACK);
        if let Some(shown) = &self.shown {
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter()
                .image(shown.texture, rect, uv, egui::Color32::WHITE);
            ui.painter().text(
                visible.right_bottom() - egui::Vec2::splat(4.0 + inset),
                egui::Align2::RIGHT_BOTTOM,
                format!("{}×{}", shown.size.width, shown.size.height),
                egui::FontId::monospace(10.0),
                egui::Color32::from_gray(96),
            );
        }
    }

    /// Over the preview: each visible script layer's error or hang, and the
    /// resimulation progress with Cancel (`features/script-runtime.md` →
    /// Errors, Seek modes).
    fn script_overlay(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let Some(preview) = &self.preview else {
            return;
        };
        let project = self.doc.project();
        let t = frame_time(self.current_frame(), self.fps());
        let end = self.project_end();
        let problems: Vec<String> = project
            .layers
            .iter()
            .filter(|l| l.enabled && l.timing.is_visible(t, end))
            .filter_map(|l| {
                let problem = preview.pipeline.script_view(l.id)?.problem()?;
                Some(format!("{}: {problem}", l.name))
            })
            .collect();
        let resim = preview.pipeline.resimulating();
        if problems.is_empty() && resim.is_none() {
            return;
        }
        let mut cancel = false;
        let area = egui::Area::new(egui::Id::unique("script_overlay"))
            .fixed_pos(rect.left_top() + egui::vec2(8.0, 8.0))
            .order(egui::Order::Foreground);
        area.show(ui.ctx(), |ui| {
            ui.set_max_width((rect.width() - 16.0).max(120.0));
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                for p in &problems {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(p)
                                .monospace()
                                .color(ui.visuals().error_fg_color),
                        )
                        .wrap(),
                    );
                }
                if let Some((done, total)) = resim {
                    ui.horizontal(|ui| {
                        ui.label("Resimulating");
                        let progress = done as f32 / total.max(1) as f32;
                        ui.add(egui::ProgressBar::new(progress).desired_width(160.0));
                        cancel = ui
                            .button("Cancel")
                            .on_hover_text("Start fresh at the playhead instead (reset)")
                            .clicked();
                    });
                }
            });
        });
        if cancel && let Some(preview) = &mut self.preview {
            preview.pipeline.cancel_resimulation();
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        self.save_settings();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let pass = Stopwatch::start();
        if let (Some(interval), Some(last)) = (self.profile.begin_pass(), self.last_pass_ms) {
            // egui's painting, the present and any wait on the GPU.
            self.profile
                .add("outside the UI pass", (interval - last).max(0.0));
        }
        self.videos.profile_into(&mut self.profile);
        let done = self.gpu_done.lock().map(|mut d| std::mem::take(&mut *d));
        for ms in done.unwrap_or_default() {
            // An upper bound: the callback runs when wgpu next polls.
            self.profile.add("preview GPU done after", ms);
        }
        self.hold_close(&ctx);
        self.poll_jobs();
        if let Some((pick, path)) = self.dialogs.poll() {
            self.picked(pick, path);
        }
        self.families.poll();
        self.recover_audio();
        self.sync_audio();
        self.sync_media(frame.wgpu_render_state(), ctx.input(|i| i.time));
        self.shortcuts(&ctx);
        self.update_title(&ctx);

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        let started = is_started(self.doc.project());
        if started {
            egui::Panel::bottom("transport").show(ui, |ui| self.transport(ui));
        }
        if started {
            let panel = egui::Panel::right("layers")
                .resizable(true)
                .default_size(self.settings.layer_panel_width)
                .size_range(200.0..=600.0)
                .show(ui, |ui| {
                    // egui keeps a panel's drawn size: contents that don't
                    // fill it would shrink it, and the saved width with it.
                    ui.set_min_width(ui.available_width());
                    self.layer_panel(ui);
                });
            self.settings.layer_panel_width = panel.response.rect.width();
        }
        // Transport input (seeks, scale) is in; render the frame it shows.
        // The preview pauses while an export renders.
        if !self.export.is_running() {
            self.tick(frame.wgpu_render_state());
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.canvas(ui));
        self.export_ui(&ctx, frame.wgpu_render_state());
        self.profile_window(&ctx);
        self.settings_ui(&ctx);
        self.unsaved_prompt(&ctx);
        // Outside the UI closures, with the window as the dialog's parent.
        self.dialogs.start(&ctx, frame);

        // Repaint continuously while playing; on input only while paused.
        let resimulating = self
            .preview
            .as_ref()
            .is_some_and(|p| p.pipeline.resimulating().is_some());
        let busy = self.decode.is_some()
            || self.analysis_job.is_some()
            || self.images.is_loading()
            || self.videos.is_loading()
            || self.pending_video.is_some()
            || resimulating;
        if self.is_playing() || self.strip.is_scrubbing() || busy {
            ctx.request_repaint();
        } else if self.videos.making_proxies() {
            // Proxy progress in the layer list.
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        } else if self.output.as_ref().is_some_and(AudioOutput::is_lost) {
            // Keep retrying the lost device.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        } else if self.output.is_some() {
            // Keep the audio watchdog running while idle.
            ctx.request_repaint_after(WATCHDOG_INTERVAL);
        }
        if self.show_profile {
            // Fresh numbers while it's open.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        // Not mid-drag: a panel resize would write every frame.
        if !ctx.input(|i| i.pointer.any_down()) {
            self.save_settings();
        }
        let ms = pass.ms();
        self.profile.add("UI pass", ms);
        self.last_pass_ms = Some(ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn started_with_a_song_or_layers() {
        let mut p = Project::default();
        assert!(!is_started(&p));
        p.layers.push(Layer::new(
            LayerId(1),
            "bg",
            1,
            Content::Image(ImageContent::default()),
        ));
        assert!(is_started(&p));
        let song = Project {
            audio: Some(AudioRef {
                path: "song.mp3".into(),
            }),
            ..Project::default()
        };
        assert!(is_started(&song));
    }
}
