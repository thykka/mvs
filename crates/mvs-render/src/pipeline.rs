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

use std::sync::Arc;

use mvs_core::modulation::{AudioFeatures, ModulationState};
use mvs_core::project::{Content, Layer, Project};
use mvs_core::time::frame_time;

use crate::compositor::{Compositor, FrameSettings, LayerInput};
use crate::content::LayerContent;
use crate::frame::frame_layers;
use crate::image_layer::{Image, ImageTexture};
use crate::text_layer::{Text, TextRenderer};
use crate::units::PreviewScale;

/// Loaded media files, by the path a layer stores. `None` while a file isn't
/// loaded (or couldn't be); the layer is left out of the frame.
pub trait MediaSource {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>>;
    /// A font file's decoded bytes (see [`crate::text::decode_font`]).
    fn font(&self, stored_path: &str) -> Option<Arc<Vec<u8>>>;
}

/// What a frame is rendered from.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub project: &'a Project,
    /// The project end in seconds (padding plus the audio's length).
    pub end: f64,
    pub media: &'a dyn MediaSource,
    /// The analysis track that audio modulators read
    /// ([`mvs_core::modulation::NoAudio`] until there is one).
    pub audio: &'a dyn AudioFeatures,
}

/// Renders a project's frames. One per preview, and a fresh one per export.
pub struct FramePipeline {
    device: wgpu::Device,
    queue: wgpu::Queue,
    compositor: Compositor,
    text: TextRenderer,
    /// The last frame stepped; `None` after a reset.
    simulated: Option<u64>,
    // TODO(script): script runtimes, by layer.
    /// Slew and average state, by layer and parameter.
    modulation: ModulationState,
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
        }
    }

    /// Starts state fresh. Stateful layers then follow their seek mode.
    pub fn reset(&mut self) {
        // TODO(script): reset script runtimes per their seek mode.
        self.modulation.reset();
        self.simulated = None;
    }

    /// Advances stateful content to `frame` without drawing. After a reset,
    /// the first step may be any frame; then frames go forward, one step per
    /// frame except where the preview skips to catch up.
    pub fn step(&mut self, scene: &Scene, frame: u64) {
        // TODO(script): run `update` for `frame`, with modulated params.
        self.modulation.step(scene.project, scene.audio, frame);
        self.simulated = Some(frame);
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
        let effective = self.modulation.effective(scene.project, scene.audio, frame);
        let project: &Project = &effective;
        let settings = FrameSettings::for_project(project, scale);
        let t = frame_time(frame, project.output.fps.max(1));
        let shown = frame_layers(project, t, scene.end);
        let unit = settings.size.unit();
        self.text.begin_frame();
        let mut contents: Vec<_> = shown
            .iter()
            .map(|f| self.content_for(&project.layers[f.index], unit, scene.media))
            .collect();
        self.text.end_frame(project);
        let mut layers: Vec<LayerInput> = shown
            .iter()
            .zip(contents.iter_mut())
            .filter_map(|(f, content)| {
                Some(LayerInput {
                    compositing: &f.compositing,
                    fade: f.fade,
                    content: content.as_deref_mut()?,
                    effects: &mut [],
                })
            })
            .collect();
        self.compositor
            .render(&self.device, &self.queue, encoder, &settings, &mut layers);
        self.compositor
            .output()
            .expect("the compositor has an output after rendering")
    }

    /// Where a layer's drawing comes from. `None` for content types that
    /// don't draw yet, for media that isn't loaded, and for blank text.
    fn content_for(
        &mut self,
        layer: &Layer,
        unit: f64,
        media: &dyn MediaSource,
    ) -> Option<Box<dyn LayerContent>> {
        match &layer.content {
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
            // TODO(script): script layers draw through the script runtime.
            Content::Script(_) => None,
        }
    }
}
