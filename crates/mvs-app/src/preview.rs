//! The preview canvas: renders a frame with the compositor on eframe's wgpu
//! device and hands the output to egui as a texture
//! (`features/preview-playback.md` → Window layout, Scheduling).

use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mvs_render::{FramePipeline, PreviewScale, RenderSize, Scene};

pub struct Preview {
    /// Steps and draws frames; `App::tick` drives it with a tick plan.
    pub pipeline: FramePipeline,
    /// The egui texture showing the pipeline's output.
    texture: Option<egui::TextureId>,
    /// The output size `texture` was registered at. The compositor recreates
    /// its output texture when the size changes, so egui must be pointed at
    /// the new one.
    registered: Option<RenderSize>,
}

impl Preview {
    pub fn new(rs: &RenderState) -> Self {
        Self {
            pipeline: FramePipeline::new(rs.device.clone(), rs.queue.clone()),
            texture: None,
            registered: None,
        }
    }

    /// Draws `frame` and returns the texture to show with its pixel size.
    pub fn render(
        &mut self,
        rs: &RenderState,
        scene: &Scene,
        frame: u64,
        scale: PreviewScale,
    ) -> (egui::TextureId, RenderSize) {
        let mut encoder = rs
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("preview frame"),
            });
        let output = self.pipeline.draw(&mut encoder, scene, frame, scale);
        let size = RenderSize {
            width: output.width(),
            height: output.height(),
        };
        let view = output.create_view(&Default::default());
        rs.queue.submit([encoder.finish()]);

        let filter = wgpu::FilterMode::Linear;
        let mut renderer = rs.renderer.write();
        let id = match self.texture {
            Some(id) if self.registered == Some(size) => id,
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(&rs.device, &view, filter, id);
                id
            }
            None => renderer.register_native_texture(&rs.device, &view, filter),
        };
        self.texture = Some(id);
        self.registered = Some(size);
        (id, size)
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
