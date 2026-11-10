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

/// Looks up an image layer's texture by its stored path. `None` while it
/// isn't loaded (or couldn't be); the layer is left out of the frame.
pub trait ImageSource {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>>;
}

/// Where a layer's drawing comes from. `None` for content types that don't
/// draw yet, and for images that aren't loaded.
fn content_for(layer: &Layer, images: &dyn ImageSource) -> Option<Box<dyn LayerContent>> {
    match &layer.content {
        Content::Image(img) => Some(Box::new(Image {
            texture: images.image(&img.path)?,
            fit: img.fit,
            blur: img.blur,
            dim: img.dim,
        })),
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
    images: &dyn ImageSource,
) {
    let shown = frame_layers(project, t, project_end);
    let mut contents: Vec<_> = shown
        .iter()
        .map(|f| content_for(&project.layers[f.index], images))
        .collect();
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
