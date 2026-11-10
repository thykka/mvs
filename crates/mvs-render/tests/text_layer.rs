//! The text layer on the GPU, through `render_project`: anchoring, colors,
//! outline and shadow land where they should, at both linear blending
//! settings, and the same project renders the same frame twice.

mod common;

use std::sync::Arc;

use common::{gpu, pixel};
use mvs_core::determinism::hash_bytes;
use mvs_core::project::{
    Content, Layer, LayerId, Outline, Project, Shadow, TextAnchor, TextContent,
};
use mvs_render::Compositor;
use mvs_render::gpu::Gpu;
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback::{self, Frame};
use mvs_render::scene::{MediaSource, Resources, render_project};
use mvs_render::text_layer::TextRenderer;

/// 320×180: one unit is 1/6 pixel.
const SIZE: [u32; 2] = [320, 180];
const UNIT: f64 = 180.0 / 1080.0;

struct NoMedia;

impl MediaSource for NoMedia {
    fn image(&self, _: &str) -> Option<Arc<ImageTexture>> {
        None
    }
    fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
}

fn project(text: TextContent, linear: bool) -> Project {
    let mut p = Project::default();
    p.output.width = SIZE[0];
    p.output.height = SIZE[1];
    p.output.linear_blending = linear;
    p.layers
        .push(Layer::new(LayerId(1), "text", 1, Content::Text(text)));
    p.next_layer_id = 2;
    p
}

/// A tall "I": a 60-pixel font, so the stem is several pixels wide.
fn stem() -> TextContent {
    TextContent {
        text: "I".into(),
        size: 60.0 / UNIT,
        ..TextContent::default()
    }
}

fn render(gpu: &Gpu, text: &mut TextRenderer, p: &Project) -> Frame {
    let mut compositor = Compositor::new(&gpu.device);
    let settings = mvs_render::FrameSettings {
        size: mvs_render::RenderSize::scaled(SIZE[0], SIZE[1], mvs_render::PreviewScale::Full),
        linear_blending: p.output.linear_blending,
    };
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    render_project(
        &mut compositor,
        &gpu.device,
        &gpu.queue,
        &mut encoder,
        &settings,
        p,
        0.0,
        10.0,
        &mut Resources {
            media: &NoMedia,
            text,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    let output = compositor.output().expect("rendered");
    readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
}

/// The bounding box `[x0, y0, x1, y1)` of pixels where `keep` holds.
fn bounds(f: &Frame, keep: impl Fn([u8; 4]) -> bool) -> Option<[u32; 4]> {
    let mut b: Option<[u32; 4]> = None;
    for y in 0..f.height {
        for x in 0..f.width {
            if keep(pixel(f, x, y)) {
                let [x0, y0, x1, y1] = b.unwrap_or([x, y, x + 1, y + 1]);
                b = Some([x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)]);
            }
        }
    }
    b
}

fn white(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] > 200 && p[2] > 200
}

#[test]
fn centered_white_text_is_white_in_the_middle() {
    let gpu = gpu();
    for linear in [true, false] {
        let f = render(&gpu, &mut TextRenderer::default(), &project(stem(), linear));
        let [x0, y0, x1, y1] = bounds(&f, white).expect("ink");
        // Centered on the canvas, within a pixel or two.
        let (cx, cy) = (f64::from(x0 + x1) / 2.0, f64::from(y0 + y1) / 2.0);
        assert!((cx - 160.0).abs() <= 2.0, "{linear}: x {cx}");
        // The line box is centered, and the cap sits above its middle.
        assert!((cy - 90.0).abs() <= 8.0, "{linear}: y {cy}");
        assert_eq!(
            pixel(&f, (x0 + x1) / 2, (y0 + y1) / 2),
            [255, 255, 255, 255]
        );
        assert_eq!(pixel(&f, 5, 5), [0, 0, 0, 255]);
    }
}

#[test]
fn anchors_and_offsets_move_the_block() {
    let gpu = gpu();
    let mut text = TextRenderer::default();
    let at = |anchor, offset: [f64; 2], text: &mut TextRenderer| {
        let c = TextContent {
            anchor,
            offset_x: offset[0] / UNIT,
            offset_y: offset[1] / UNIT,
            ..stem()
        };
        bounds(&render(&gpu, text, &project(c, true)), white).expect("ink")
    };
    let tl = at(TextAnchor::TopLeft, [0.0, 0.0], &mut text);
    assert!(tl[0] < 20 && tl[1] < 20, "{tl:?}");
    let br = at(TextAnchor::BottomRight, [0.0, 0.0], &mut text);
    assert!(br[2] > 300 && br[3] > 160, "{br:?}");
    let moved = at(TextAnchor::TopLeft, [30.0, 20.0], &mut text);
    assert_eq!(
        [moved[0] - tl[0], moved[1] - tl[1]],
        [30, 20],
        "whole-pixel offsets move the ink exactly"
    );
}

#[test]
fn outline_and_shadow_colors() {
    let gpu = gpu();
    let c = TextContent {
        color: "#ffffff".into(),
        outline: Outline {
            enabled: true,
            width: 3.0 / UNIT,
            color: "#ff0000".into(),
        },
        shadow: Shadow {
            enabled: true,
            x: 40.0 / UNIT,
            y: 0.0,
            blur: 0.0,
            color: "#0000ff".into(),
        },
        ..stem()
    };
    let f = render(&gpu, &mut TextRenderer::default(), &project(c, true));
    let red = |p: [u8; 4]| p[0] > 200 && p[1] < 60 && p[2] < 60;
    let blue = |p: [u8; 4]| p[2] > 200 && p[0] < 60 && p[1] < 60;
    let [wx0, _, wx1, _] = bounds(&f, white).expect("fill");
    let [rx0, _, rx1, _] = bounds(&f, red).expect("outline");
    let [bx0, _, bx1, _] = bounds(&f, blue).expect("shadow");
    assert!((wx0 - rx0).abs_diff(3) <= 1, "outline left {rx0} vs {wx0}");
    assert!((rx1 - wx1).abs_diff(3) <= 1, "outline right {rx1} vs {wx1}");
    // The shadow is the outlined silhouette moved 40 px right, under it.
    assert!(bx1.abs_diff(rx1 + 40) <= 1, "shadow right {bx1} vs {rx1}");
    assert!(
        bx0 >= rx1,
        "the shadow doesn't overlap here: {bx0} vs {rx1}"
    );
}

#[test]
fn same_project_same_frame() {
    let gpu = gpu();
    let c = TextContent {
        text: "Same\nframe".into(),
        outline: Outline {
            enabled: true,
            ..Outline::default()
        },
        shadow: Shadow {
            enabled: true,
            ..Shadow::default()
        },
        ..TextContent::default()
    };
    let p = project(c, true);
    let a = render(&gpu, &mut TextRenderer::default(), &p);
    let mut reused = TextRenderer::default();
    render(&gpu, &mut reused, &p);
    let b = render(&gpu, &mut reused, &p);
    assert_eq!(hash_bytes(&a.pixels), hash_bytes(&b.pixels));
}
