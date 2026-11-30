//! The preview canvas: renders a frame with the compositor on eframe's wgpu
//! device and hands the output to egui as a texture
//! (`features/preview-playback.md` → Window layout, Scheduling).

use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mvs_render::{FramePipeline, PreviewScale, RenderSize, Scene};
use serde::{Deserialize, Serialize};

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

/// How big the preview is shown: fitted to the space, or at a fixed size
/// against the output's pixels (`preview-playback.md` → Preview size).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewSize {
    #[default]
    Fit,
    /// One output pixel per screen pixel.
    Actual,
    /// One output pixel per half a screen pixel.
    Half,
}

impl PreviewSize {
    pub const ALL: [PreviewSize; 3] = [PreviewSize::Fit, PreviewSize::Actual, PreviewSize::Half];

    pub fn label(self) -> &'static str {
        match self {
            PreviewSize::Fit => "Fit",
            PreviewSize::Actual => "1:1",
            PreviewSize::Half => "½",
        }
    }

    /// Screen pixels per output pixel, `None` when fitted.
    pub fn factor(self) -> Option<f32> {
        match self {
            PreviewSize::Fit => None,
            PreviewSize::Actual => Some(1.0),
            PreviewSize::Half => Some(0.5),
        }
    }
}

/// The size in points of an output of `width × height` pixels shown at
/// `factor` screen pixels per output pixel.
pub fn fixed_size(width: u32, height: u32, factor: f32, pixels_per_point: f32) -> egui::Vec2 {
    let s = factor / pixels_per_point.max(f32::MIN_POSITIVE);
    egui::vec2(width as f32 * s, height as f32 * s)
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
    fn fixed_size_counts_screen_pixels_not_points() {
        // At 150 % display scaling, 1:1 of 1920 px is 1280 points.
        assert_eq!(fixed_size(1920, 1080, 1.0, 1.5), egui::vec2(1280.0, 720.0));
        assert_eq!(fixed_size(1920, 1080, 0.5, 1.0), egui::vec2(960.0, 540.0));
    }

    #[test]
    fn bad_aspect_falls_back_to_square() {
        let r = letterbox(rect(100.0, 50.0), 0.0);
        assert_eq!(r.size(), egui::vec2(50.0, 50.0));
    }
}
