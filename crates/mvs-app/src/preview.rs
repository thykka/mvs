//! The preview canvas: renders a frame with the compositor on eframe's wgpu
//! device and hands the output to egui as a texture
//! (`features/preview-playback.md` → Window layout, Scheduling).

use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mvs_core::project::{Content, Layer, Project};
use mvs_render::content::LayerContent;
use mvs_render::frame::frame_layers;
use mvs_render::image_layer::Image;
use mvs_render::{Compositor, FrameSettings, LayerInput, PreviewScale, RenderSize};

use crate::images::ImageCache;

pub struct Preview {
    compositor: Compositor,
    /// The egui texture showing the compositor's output.
    texture: Option<egui::TextureId>,
    /// The output size `texture` was registered at. The compositor recreates
    /// its output texture when the size changes, so egui must be pointed at
    /// the new one.
    registered: Option<RenderSize>,
}

/// Where a layer's drawing comes from. `None` for content types that don't
/// draw yet, and for images that haven't loaded; they are left out of the
/// frame.
fn content_for(layer: &Layer, images: &ImageCache) -> Option<Box<dyn LayerContent>> {
    match &layer.content {
        Content::Image(img) => Some(Box::new(Image {
            texture: images.get(&img.path)?,
            fit: img.fit,
            blur: img.blur,
            dim: img.dim,
        })),
        // TODO(script): script layers draw through the script runtime.
        Content::Script(_) => None,
    }
}

impl Preview {
    pub fn new(rs: &RenderState) -> Self {
        Self {
            compositor: Compositor::new(&rs.device),
            texture: None,
            registered: None,
        }
    }

    /// Renders the frame at project time `t` and returns the texture to show
    /// with its pixel size.
    pub fn render(
        &mut self,
        rs: &RenderState,
        project: &Project,
        t: f64,
        project_end: f64,
        scale: PreviewScale,
        images: &ImageCache,
    ) -> (egui::TextureId, RenderSize) {
        let out = &project.output;
        let settings = FrameSettings {
            size: RenderSize::scaled(out.width, out.height, scale),
            linear_blending: out.linear_blending,
        };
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

        let mut encoder = rs
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("preview frame"),
            });
        self.compositor
            .render(&rs.device, &rs.queue, &mut encoder, &settings, &mut layers);
        rs.queue.submit([encoder.finish()]);

        let view = self
            .compositor
            .output()
            .expect("the compositor has an output after rendering")
            .create_view(&Default::default());
        let filter = wgpu::FilterMode::Linear;
        let mut renderer = rs.renderer.write();
        let id = match self.texture {
            Some(id) if self.registered == Some(settings.size) => id,
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(&rs.device, &view, filter, id);
                id
            }
            None => renderer.register_native_texture(&rs.device, &view, filter),
        };
        self.texture = Some(id);
        self.registered = Some(settings.size);
        (id, settings.size)
    }
}

/// The largest rectangle with `aspect` (width / height) centered in `avail`.
pub fn letterbox(avail: egui::Rect, aspect: f32) -> egui::Rect {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    };
    let size = if avail.width() / avail.height().max(f32::MIN_POSITIVE) > aspect {
        egui::vec2(avail.height() * aspect, avail.height())
    } else {
        egui::vec2(avail.width(), avail.width() / aspect)
    };
    egui::Rect::from_center_size(avail.center(), size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(w, h))
    }

    #[test]
    fn wide_space_gets_pillarboxed() {
        let r = letterbox(rect(1000.0, 360.0), 16.0 / 9.0);
        assert_eq!(r.size(), egui::vec2(640.0, 360.0));
        assert_eq!(r.center(), rect(1000.0, 360.0).center());
    }

    #[test]
    fn tall_space_gets_letterboxed() {
        let r = letterbox(rect(640.0, 1000.0), 16.0 / 9.0);
        assert_eq!(r.size(), egui::vec2(640.0, 360.0));
    }

    #[test]
    fn bad_aspect_falls_back_to_square() {
        let r = letterbox(rect(100.0, 50.0), 0.0);
        assert_eq!(r.size(), egui::vec2(50.0, 50.0));
    }
}
