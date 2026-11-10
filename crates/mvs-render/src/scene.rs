//! A project frame: which layers draw at a time and with what content. The
//! preview and export both render through [`render_project`], so they draw
//! the same frame for the same time (`features/preview-playback.md` →
//! Equivalence).

use std::sync::Arc;

use mvs_core::project::{Content, Layer, Project};

use crate::compositor::{Compositor, FrameSettings, LayerInput};
use crate::content::LayerContent;
use crate::frame::frame_layers;
use crate::image_layer::{Image, ImageTexture};
use crate::text_layer::{Text, TextRenderer};

/// Loaded media files, by the path a layer stores. `None` while a file isn't
/// loaded (or couldn't be); the layer is left out of the frame.
pub trait MediaSource {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>>;
    /// A font file's decoded bytes (see [`crate::text::decode_font`]).
    fn font(&self, stored_path: &str) -> Option<Arc<Vec<u8>>>;
}

/// What a frame draws with besides the project: loaded media and the text
/// rasterizer.
pub struct Resources<'a> {
    pub media: &'a dyn MediaSource,
    pub text: &'a mut TextRenderer,
}

/// Where a layer's drawing comes from. `None` for content types that don't
/// draw yet, for media that isn't loaded, and for blank text.
fn content_for(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layer: &Layer,
    unit: f64,
    res: &mut Resources,
) -> Option<Box<dyn LayerContent>> {
    match &layer.content {
        Content::Image(img) => Some(Box::new(Image {
            texture: res.media.image(&img.path)?,
            fit: img.fit,
            blur: img.blur,
            dim: img.dim,
        })),
        Content::Text(text) => {
            let media = res.media;
            let texture = res
                .text
                .texture(device, queue, text, unit, &|path| media.font(path))?;
            Some(Box::new(Text::new(texture, text)))
        }
        // TODO(script): script layers draw through the script runtime.
        Content::Script(_) => None,
    }
}

/// Records the frame at project time `t` into `encoder`. The caller submits
/// it, then reads [`Compositor::output`].
#[allow(clippy::too_many_arguments)]
pub fn render_project(
    compositor: &mut Compositor,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    settings: &FrameSettings,
    project: &Project,
    t: f64,
    project_end: f64,
    res: &mut Resources,
) {
    let shown = frame_layers(project, t, project_end);
    let unit = settings.size.unit();
    res.text.begin_frame();
    let mut contents: Vec<_> = shown
        .iter()
        .map(|f| content_for(device, queue, &project.layers[f.index], unit, res))
        .collect();
    res.text.end_frame(project);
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
    compositor.render(device, queue, encoder, settings, &mut layers);
}
