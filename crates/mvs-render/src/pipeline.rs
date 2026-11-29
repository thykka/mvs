//! The frame pipeline: everything a render keeps from frame to frame, behind
//! reset, step and draw. The preview and export both render through a
//! [`FramePipeline`], so they draw the same frame for the same project and
//! frame number (`features/preview-playback.md` → Equivalence).
//!
//! The protocol: [`FramePipeline::reset`] starts state fresh (a seek, or a new
//! export), [`FramePipeline::step`] advances stateful content by one frame
//! without drawing, and [`FramePipeline::draw`] draws a frame. Export steps
//! and draws every frame in order; the preview steps the frames its tick
//! plan asks for and draws the last.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mvs_audio::data::AudioData;
use mvs_core::modulation::ModulationState;
use mvs_core::project::{BlendMode, Content, Fit, Layer, LayerId, Project};
use mvs_core::time::{frame_count, frame_time};
use mvs_core::video::source_time;
use mvs_script::Options;
use mvs_script::decl::{Filter, Fit as ScriptFit, Mode};
use mvs_script::draw::DrawList;

use crate::compositor::{Compositor, FrameItem, FrameSettings, LayerInput};
use crate::content::{Effect, LayerContent};
use crate::declarations::{self, Declarations};
use crate::filter;
use crate::filter::FilterDef;
use crate::filter::gpu::{FilterAudio, FilterClock, FilterEffect, ShaderLayer};
use crate::filter::user::{ShaderStatus, UserShaders};
use crate::frame::{FrameLayer, Step, frame_layers, steps};
use crate::image_layer::{Image, ImageTexture};
use crate::scripts::{ScriptLayers, ScriptView};
use crate::scripts::{buffer_size, declared_values};
use crate::text_layer::{Text, TextRenderer};
use crate::units::PreviewScale;
use crate::vector::{Vector, VectorCanvas};

/// Loaded media files, by the path a layer stores. `None` while a file isn't
/// loaded (or couldn't be); the layer is left out of the frame.
pub trait MediaSource {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>>;
    /// A font file's decoded bytes (see [`crate::text::decode_font`]).
    fn font(&self, stored_path: &str) -> Option<Arc<Vec<u8>>>;
    /// A script file's text. A new `Arc` with different text is a new
    /// version: the layer hot-reloads it.
    fn script(&self, stored_path: &str) -> Option<Arc<str>> {
        let _ = stored_path;
        None
    }
    /// A user shader file's text (`features/filter-layers.md` → User
    /// shaders). A new `Arc` with different text is a new version: it's
    /// checked again, and runs if it compiles.
    fn shader(&self, stored_path: &str) -> Option<Arc<str>> {
        let _ = stored_path;
        None
    }
    /// The folder of a script file, which its `load_image` paths are
    /// relative to. `None`: the script can't load files.
    fn script_dir(&self, stored_path: &str) -> Option<PathBuf> {
        let _ = stored_path;
        None
    }
    /// A video layer's frame at `source_time` (seconds from the source's
    /// first frame): the latest frame at or before it
    /// (`features/video-layer.md` → Frames). Each layer has its own
    /// decoder, so two clips of one file don't make each other seek.
    /// `None` until a first frame is decoded; while a seek is pending, a
    /// source can hand back the last frame it decoded.
    fn video(
        &self,
        layer: LayerId,
        stored_path: &str,
        source_time: f64,
    ) -> Option<Arc<ImageTexture>> {
        let _ = (layer, stored_path, source_time);
        None
    }
    /// The first video frame that couldn't be decoded, for export to stop
    /// on.
    fn video_error(&self) -> Option<String> {
        None
    }
}

/// What a frame is rendered from.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub project: &'a Project,
    /// The project end in seconds (padding plus the audio's length).
    pub end: f64,
    pub media: &'a dyn MediaSource,
    /// The analysis track and samples that audio modulators and scripts
    /// read ([`AudioData::silent`] until there are any).
    pub audio: &'a AudioData,
}

/// Renders a project's frames. One per preview, and a fresh one per export.
pub struct FramePipeline {
    device: wgpu::Device,
    queue: wgpu::Queue,
    compositor: Compositor,
    text: TextRenderer,
    /// The last frame stepped; `None` after a reset.
    simulated: Option<u64>,
    /// Slew and average state, by layer and parameter.
    modulation: ModulationState,
    scripts: ScriptLayers,
    /// User shader files, with their last good versions.
    shaders: UserShaders,
    /// Vector-mode script layers' buffers, kept between renders.
    persisted: BTreeMap<LayerId, Arc<Mutex<VectorCanvas>>>,
}

impl FramePipeline {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let compositor = Compositor::new(&device);
        Self {
            device,
            queue,
            compositor,
            text: TextRenderer::default(),
            simulated: None,
            modulation: ModulationState::default(),
            scripts: ScriptLayers::default(),
            shaders: UserShaders::default(),
            persisted: BTreeMap::new(),
        }
    }

    /// Sets the script watchdog time and how script states are built
    /// (export uses a longer watchdog; tests turn the JIT off).
    pub fn with_scripts(mut self, watchdog: Duration, options: Options) -> Self {
        self.scripts = ScriptLayers::new(watchdog, options);
        self
    }

    /// Starts state fresh. Stateful layers then follow their seek mode.
    pub fn reset(&mut self) {
        self.modulation.reset();
        self.scripts.reset();
        self.simulated = None;
    }

    /// Advances stateful content to `frame` without drawing. After a reset,
    /// the first step may be any frame; then frames go forward, one step per
    /// frame except where the preview skips to catch up.
    pub fn step(&mut self, scene: &Scene, frame: u64) {
        self.modulation.step(scene.project, scene.audio, frame);
        self.scripts.step(scene, frame, &self.modulation);
        self.simulated = Some(frame);
    }

    /// Finishes script work still pending at the frame last stepped: the
    /// next chunk of a resimulation, a Reset, or a layer that just loaded.
    /// Does nothing when there's none, so the preview calls it every tick.
    pub fn settle(&mut self, scene: &Scene) {
        if let Some(frame) = self.simulated {
            self.scripts.step(scene, frame, &self.modulation);
        }
    }

    /// A script layer's status, for the inspector and the preview overlay.
    pub fn script_view(&self, id: LayerId) -> Option<&ScriptView> {
        self.scripts.view(id)
    }

    /// The draw list a script layer shows.
    pub fn script_draw_list(&self, id: LayerId) -> Option<&DrawList> {
        self.scripts.drawn(id).map(|d| d.list.as_ref())
    }

    /// Reset: starts a script layer fresh at the current frame (on the next
    /// [`FramePipeline::settle`] or step).
    pub fn restart_script(&mut self, id: LayerId) {
        self.scripts.restart(id);
    }

    /// Whether the preview is playing: an edit of an `on_change =
    /// "restart"` script param is then always a reset, even in resimulate
    /// mode (`features/script-runtime.md` → Live edits while paused).
    pub fn set_playing(&mut self, playing: bool) {
        self.scripts.set_playing(playing);
    }

    /// Resimulation progress over all script layers: frames done and total.
    pub fn resimulating(&self) -> Option<(u64, u64)> {
        self.scripts.resimulating()
    }

    /// Cancels resimulation; those layers start fresh at the seek time.
    pub fn cancel_resimulation(&mut self) {
        self.scripts.cancel_resimulation();
    }

    /// Changes whenever something a frame shows of a script may have, such
    /// as a hot reload: the preview draws again.
    pub fn scripts_version(&self) -> u64 {
        self.scripts.version()
    }

    /// Every asset file a script layer loads, for the app to watch.
    pub fn script_assets(&self) -> BTreeSet<PathBuf> {
        self.scripts.assets()
    }

    /// Asset files changed on disk: the scripts that load them reload in
    /// place, as when their own file is saved.
    pub fn script_assets_changed(&mut self, changed: &[PathBuf]) {
        self.scripts.assets_changed(changed);
    }

    /// Every script layer's error, hang or unreadable file, as
    /// `layer "name": problem`. Export stops on any.
    pub fn script_problems(&self, project: &Project) -> Vec<String> {
        self.scripts.problems(project)
    }

    /// A user shader file's status, as of the last draw.
    pub fn shader_status(&self, stored_path: &str) -> Option<&ShaderStatus> {
        self.shaders.status(stored_path)
    }

    /// The version of a user shader file that runs, as of the last draw.
    pub fn shader_def(&self, stored_path: &str) -> Option<&Arc<FilterDef>> {
        self.shaders.def(stored_path)
    }

    /// The params a layer declares (`declarations::of`): a script's from
    /// its running version, a built-in filter's, or the running version of
    /// a user filter's or shader layer's file, as of the last draw. `None`
    /// while not loaded, or for content without params.
    pub fn declarations(&self, layer: &Layer) -> Option<Declarations<'_>> {
        let script = self.scripts.view(layer.id).and_then(|v| v.info.as_ref());
        declarations::of(&layer.content, script, |path| self.shaders.def(path))
    }

    /// Changes whenever a user shader file's status does: the preview
    /// draws again.
    pub fn shaders_version(&self) -> u64 {
        self.shaders.version()
    }

    /// The last frame stepped; `None` after a reset or before the first step.
    pub fn simulated(&self) -> Option<u64> {
        self.simulated
    }

    /// The modulation state, for reading modulated values (the inspector's
    /// meters).
    pub fn modulation(&self) -> &ModulationState {
        &self.modulation
    }

    /// Records `frame` at `scale` into `encoder` and returns the output
    /// texture ([`crate::compositor::OUTPUT_FORMAT`]), which holds the frame
    /// once the caller submits `encoder`.
    pub fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        frame: u64,
        scale: PreviewScale,
    ) -> &wgpu::Texture {
        // Every modulated parameter at its effective value for this frame.
        self.scripts.draw(scene, frame, &self.modulation);
        self.shaders.sync(scene.project, scene.media);
        let effective = self.modulation.effective(scene.project, scene.audio, frame);
        let project: &Project = &effective;
        let settings = FrameSettings::for_project(project, scale);
        let t = frame_time(frame, project.output.fps.max(1));
        let shown = frame_layers(project, t, scene.end);
        let steps = steps(project, &shown);
        let by_index: BTreeMap<usize, &FrameLayer> = shown.iter().map(|f| (f.index, f)).collect();
        let unit = settings.size.unit();
        self.text.begin_frame();
        // Per step: its filters, and its layer's content (`None` for a
        // `"below"` filter, or content that doesn't draw). An unknown filter
        // passes its input through, so it has no effect.
        let modulation = &self.modulation;
        let shaders = &self.shaders;
        let filter = |i: usize| {
            filter_effect(project, scene, modulation, shaders, by_index[&i], frame, t)
                .map(|e| Box::new(e) as Box<dyn Effect>)
        };
        let mut effects: Vec<Vec<Box<dyn Effect>>> = steps
            .iter()
            .map(|step| match step {
                Step::Layer { chain, .. } => chain.iter().filter_map(|&i| filter(i)).collect(),
                Step::Below { index } => filter(*index).into_iter().collect(),
            })
            .collect();
        // Shader layers draw through their effect.
        let mut shader_layers: BTreeMap<usize, Option<FilterEffect>> = steps
            .iter()
            .filter_map(|step| match step {
                Step::Layer { index, .. }
                    if matches!(project.layers[*index].content, Content::Shader(_)) =>
                {
                    let shown = by_index[index];
                    let effect =
                        shader_effect(project, scene, modulation, shaders, shown, frame, t);
                    Some((*index, effect))
                }
                _ => None,
            })
            .collect();
        let mut contents: Vec<Option<Box<dyn LayerContent>>> = steps
            .iter()
            .map(|step| match step {
                Step::Layer { index, .. } => match shader_layers.remove(index) {
                    Some(effect) => {
                        effect.map(|e| Box::new(ShaderLayer(e)) as Box<dyn LayerContent>)
                    }
                    None => {
                        self.content_for(project, &project.layers[*index], t, unit, scene.media)
                    }
                },
                Step::Below { .. } => None,
            })
            .collect();
        self.text.end_frame(project);
        self.persisted.retain(|id, _| {
            project
                .layer(*id)
                .is_some_and(|l| matches!(l.content, Content::Script(_)))
        });
        let mut items: Vec<FrameItem> = steps
            .iter()
            .zip(contents.iter_mut().zip(effects.iter_mut()))
            .filter_map(|(step, (content, effects))| match step {
                Step::Layer { index, .. } => Some(FrameItem::Layer(LayerInput {
                    compositing: &by_index[index].compositing,
                    fade: by_index[index].fade,
                    content: content.as_deref_mut()?,
                    effects,
                })),
                Step::Below { .. } => Some(FrameItem::Filter(effects.first_mut()?.as_mut())),
            })
            .collect();
        self.compositor
            .render(&self.device, &self.queue, encoder, &settings, &mut items);
        self.compositor
            .output()
            .expect("the compositor has an output after rendering")
    }

    /// Where a layer's drawing comes from. `None` for content types that
    /// don't draw yet, for media that isn't loaded, and for blank text.
    fn content_for(
        &mut self,
        project: &Project,
        layer: &Layer,
        t: f64,
        unit: f64,
        media: &dyn MediaSource,
    ) -> Option<Box<dyn LayerContent>> {
        match &layer.content {
            Content::Video(v) => Some(Box::new(Image {
                texture: media.video(layer.id, &v.path, source_time(v, &layer.timing, t))?,
                fit: v.fit,
                blur: v.blur,
                dim: v.dim,
            })),
            Content::Image(img) => Some(Box::new(Image {
                texture: media.image(&img.path)?,
                fit: img.fit,
                blur: img.blur,
                dim: img.dim,
            })),
            Content::Text(text) => {
                let texture =
                    self.text
                        .texture(&self.device, &self.queue, text, unit, &|path| {
                            media.font(path)
                        })?;
                Some(Box::new(Text::new(texture, text)))
            }
            // Both modes draw through the vector buffer: pixel mode's draw
            // list carries its whole buffer (`Vector` uploads it).
            // A filter draws nothing itself: it's an effect (`draw`). A
            // shader layer is drawn by `draw`, which has its effect.
            Content::Filter(_) | Content::Shader(_) => None,
            Content::Script(_) => {
                let drawn = self.scripts.drawn(layer.id)?;
                let info = self.scripts.view(layer.id).and_then(|v| v.info.as_ref());
                let meta = info.map(|i| i.meta.clone()).unwrap_or_default();
                let pixel = meta.mode == Mode::Pixel;
                let fit = match meta.fit {
                    ScriptFit::Stretch => Fit::Stretch,
                    ScriptFit::Contain => Fit::Contain,
                    ScriptFit::Cover => Fit::Cover,
                };
                Some(Box::new(Vector {
                    list: drawn.list.clone(),
                    id: drawn.id,
                    canvas: self.persisted.entry(layer.id).or_default().clone(),
                    // A pixel buffer persists in the script; each draw
                    // replaces the whole canvas.
                    persist: meta.persist && !pixel,
                    buffer: buffer_size(project, info),
                    // Pixel mode keeps its size: its contents are script
                    // state.
                    follow_preview: meta.resolution.is_none() && !pixel,
                    fit,
                    smooth: meta.filter() == Filter::Smooth,
                }))
            }
        }
    }
}

/// The time and tempo a filter layer sees at frame `n` (project time `t`),
/// as a script would: `t` and `frame` count from the layer's in point.
fn filter_clock(project: &Project, layer: &Layer, n: u64, t: f64) -> FilterClock {
    let fps = project.output.fps.max(1);
    let audio_t = project.audio_time(t);
    FilterClock {
        t: t - layer.timing.in_,
        frame: n.saturating_sub(frame_count(layer.timing.in_, fps)),
        fps,
        bpm: project.tempo.bpm,
        beat: project.beat_at(t),
        bar: project.bar_at(t),
        beat_phase: project.tempo.beat_phase(audio_t),
        bar_phase: project.tempo.bar_phase(audio_t),
        seed: layer.seed,
    }
}

/// A shown filter layer's effect at frame `n`: its params resolved (keys,
/// modulation) and packed, and its mix. `None` for a filter this build
/// doesn't know, and a user file that's missing or has never compiled.
fn filter_effect(
    project: &Project,
    scene: &Scene,
    modulation: &ModulationState,
    shaders: &UserShaders,
    shown: &FrameLayer,
    n: u64,
    t: f64,
) -> Option<FilterEffect> {
    let layer = &project.layers[shown.index];
    let Content::Filter(content) = &layer.content else {
        return None;
    };
    let def = declarations::running_def(&layer.content, |path| shaders.def(path))?;
    let effect = effect(
        project,
        scene,
        modulation,
        def,
        layer,
        &content.params,
        n,
        t,
    );
    Some(FilterEffect {
        mix: shown.alpha(),
        blend: shown.compositing.blend,
        ..effect
    })
}

/// A shown shader layer's effect at frame `n`, drawing the whole layer from
/// a transparent input: the layer's own opacity and blend apply when it's
/// composited. `None` for a file that's missing or has never compiled.
fn shader_effect(
    project: &Project,
    scene: &Scene,
    modulation: &ModulationState,
    shaders: &UserShaders,
    shown: &FrameLayer,
    n: u64,
    t: f64,
) -> Option<FilterEffect> {
    let layer = &project.layers[shown.index];
    let Content::Shader(content) = &layer.content else {
        return None;
    };
    let def = declarations::running_def(&layer.content, |path| shaders.def(path))?;
    Some(effect(
        project,
        scene,
        modulation,
        def,
        layer,
        &content.params,
        n,
        t,
    ))
}

/// A definition's effect on a layer at frame `n`, fully mixed in with
/// normal blend.
#[allow(clippy::too_many_arguments)]
fn effect(
    project: &Project,
    scene: &Scene,
    modulation: &ModulationState,
    def: &Arc<FilterDef>,
    layer: &Layer,
    stored: &BTreeMap<String, serde_json::Value>,
    n: u64,
    t: f64,
) -> FilterEffect {
    let values = declared_values(
        project,
        scene.audio,
        layer,
        &def.params,
        stored,
        modulation,
        n,
    );
    FilterEffect {
        def: def.clone(),
        params: filter::pack(&def.params, &values, project.output.linear_blending),
        clock: filter_clock(project, layer, n, t),
        audio: FilterAudio::at(scene.audio, n, def.audio),
        mix: 1.0,
        blend: BlendMode::Normal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{FilterContent, FilterScope};

    /// A filter's `t` and `frame` count from its in point, as a script's do.
    #[test]
    fn filter_time_counts_from_the_in_point() {
        let mut project = Project::default();
        project.output.fps = 30;
        project.tempo.bpm = 120.0;
        let content = Content::Filter(FilterContent {
            filter: "color_adjust".into(),
            scope: FilterScope::Below,
            ..FilterContent::default()
        });
        let mut layer = Layer::new(project.alloc_layer_id(), "f", 9, content);
        layer.timing.in_ = 1.0;
        let t = frame_time(45, 30);
        let clock = filter_clock(&project, &layer, 45, t);
        assert!((clock.t - 0.5).abs() < 1e-9, "{}", clock.t);
        assert_eq!((clock.frame, clock.fps, clock.seed), (15, 30, 9));
        assert_eq!(clock.bpm, 120.0);
        assert_eq!(clock.beat, project.beat_at(t));
    }
}
