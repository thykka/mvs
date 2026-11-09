//! Renders a contact sheet of the compositor for a visual check by eye:
//! `cargo run -p mvs-render --example contact_sheet -- [out.png]`. Without a
//! path, it writes `target/contact_sheet.png` in the workspace.
//!
//! Rows, top to bottom:
//! 1-5. Blend modes (normal, add, screen, multiply, difference). Left: linear
//!      blending on; right: off. The background has gray steps (top) and
//!      red, green, blue and white blocks (bottom); the layer on top holds
//!      three overlapping opaque squares and a half-transparent bar, rotated.
//! 6.   Transforms: clipping on, clipping off (both scaled to 50%, with a
//!      frame drawn just outside the canvas), opacity 0.5 × fade 0.5, and
//!      rotation around the top-left anchor plus a move.
//! 7.   Units: one layout at 16:9, at ½ preview scale (shown 2× enlarged),
//!      and at 9:16.

use std::path::{Path, PathBuf};

use mvs_core::project::{BlendMode, Compositing};
use mvs_render::content::{Fill, FillRect};
use mvs_render::gpu::Gpu;
use mvs_render::readback::{self, Frame};
use mvs_render::{Compositor, FrameSettings, LayerInput, PreviewScale, RenderSize};

const GAP: u32 = 10;

struct Layer {
    compositing: Compositing,
    fade: f64,
    fill: Fill,
}

fn layer(rects: Vec<FillRect>) -> Layer {
    Layer {
        compositing: Compositing::default(),
        fade: 1.0,
        fill: Fill { rects },
    }
}

fn r(x: f64, y: f64, w: f64, h: f64, color: [f32; 4]) -> FillRect {
    FillRect { x, y, w, h, color }
}

fn render(gpu: &Gpu, compositor: &mut Compositor, s: FrameSettings, layers: &mut [Layer]) -> Frame {
    let mut inputs: Vec<LayerInput> = layers
        .iter_mut()
        .map(|l| LayerInput {
            compositing: &l.compositing,
            fade: l.fade,
            content: &mut l.fill,
            effects: &mut [],
        })
        .collect();
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    compositor.render(&gpu.device, &gpu.queue, &mut encoder, &s, &mut inputs);
    gpu.queue.submit([encoder.finish()]);
    readback::read_texture(
        &gpu.device,
        &gpu.queue,
        compositor.output().expect("rendered"),
    )
    .expect("readback")
}

fn settings(w: u32, h: u32, scale: PreviewScale, linear: bool) -> FrameSettings {
    FrameSettings {
        size: RenderSize::scaled(w, h, scale),
        linear_blending: linear,
    }
}

/// The blend-mode scene, in units on a 1920×1080-unit canvas.
fn blend_scene(mode: BlendMode) -> Vec<Layer> {
    let mut bg = Vec::new();
    for i in 0..8 {
        let v = i as f32 / 7.0;
        bg.push(r(
            -960.0 + i as f64 * 240.0,
            -540.0,
            240.0,
            540.0,
            [v, v, v, 1.0],
        ));
    }
    let blocks = [
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [1.0; 4],
    ];
    for (i, c) in blocks.into_iter().enumerate() {
        bg.push(r(-960.0 + i as f64 * 480.0, 0.0, 480.0, 540.0, c));
    }
    let mut top = layer(vec![
        r(-500.0, -380.0, 420.0, 420.0, [0.9, 0.2, 0.2, 1.0]),
        r(-200.0, -200.0, 420.0, 420.0, [0.2, 0.8, 0.3, 1.0]),
        r(100.0, -380.0, 420.0, 420.0, [0.2, 0.4, 0.9, 1.0]),
        r(-800.0, 250.0, 1600.0, 140.0, [1.0, 0.8, 0.2, 0.5]),
    ]);
    top.compositing.blend = mode;
    top.compositing.transform.rotation = 12.0;
    vec![layer(bg), top]
}

/// A frame just outside the canvas, a cross through the center and a dark
/// backdrop, so clipping shows at 50% scale.
fn clip_scene(clip: bool) -> Vec<Layer> {
    let c = [1.0, 0.85, 0.2, 1.0];
    let mut l = layer(vec![
        r(-960.0, -540.0, 1920.0, 1080.0, [0.15, 0.2, 0.35, 1.0]),
        r(-1060.0, -640.0, 2120.0, 60.0, c),
        r(-1060.0, 580.0, 2120.0, 60.0, c),
        r(-1060.0, -640.0, 60.0, 1280.0, c),
        r(1000.0, -640.0, 60.0, 1280.0, c),
        r(-20.0, -540.0, 40.0, 1080.0, [1.0; 4]),
        r(-960.0, -20.0, 1920.0, 40.0, [1.0; 4]),
    ]);
    l.compositing.clip = clip;
    l.compositing.transform.scale = 0.5;
    vec![l]
}

/// Content placed in units: a centered 600-unit square with a 100-unit
/// square on each side, 500 units from the center.
fn units_scene() -> Vec<Layer> {
    let mut rects = vec![r(-300.0, -300.0, 600.0, 600.0, [0.9, 0.5, 0.2, 1.0])];
    for (x, y) in [(-500.0, 0.0), (500.0, 0.0), (0.0, -500.0), (0.0, 500.0)] {
        rects.push(r(x - 50.0, y - 50.0, 100.0, 100.0, [1.0; 4]));
    }
    vec![
        layer(vec![r(
            -2000.0,
            -2000.0,
            4000.0,
            4000.0,
            [0.15, 0.2, 0.35, 1.0],
        )]),
        layer(rects),
    ]
}

/// Nearest-neighbor enlargement.
fn enlarge(f: &Frame, k: u32) -> Frame {
    let (w, h) = (f.width * k, f.height * k);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let i = (((y / k) * f.width + x / k) * 4) as usize;
            pixels.extend_from_slice(&f.pixels[i..i + 4]);
        }
    }
    Frame {
        tag: f.tag,
        width: w,
        height: h,
        pixels,
    }
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/contact_sheet.png")
        });
    let gpu = Gpu::headless().expect("GPU adapter");
    eprintln!(
        "adapter: {} ({:?})",
        gpu.adapter_info.name, gpu.adapter_info.backend
    );
    let mut c = Compositor::new(&gpu.device);
    let (w, h) = (480, 270);
    let full = PreviewScale::Full;

    let mut rows: Vec<Vec<Frame>> = Vec::new();
    for mode in [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Screen,
        BlendMode::Multiply,
        BlendMode::Difference,
    ] {
        rows.push(
            [true, false]
                .map(|linear| {
                    render(
                        &gpu,
                        &mut c,
                        settings(w, h, full, linear),
                        &mut blend_scene(mode),
                    )
                })
                .into(),
        );
    }

    let mut transforms = Vec::new();
    for clip in [true, false] {
        transforms.push(render(
            &gpu,
            &mut c,
            settings(w, h, full, true),
            &mut clip_scene(clip),
        ));
    }
    let mut faded = vec![layer(vec![r(-600.0, -300.0, 1200.0, 600.0, [1.0; 4])])];
    faded[0].compositing.opacity = 0.5;
    faded[0].fade = 0.5;
    transforms.push(render(
        &gpu,
        &mut c,
        settings(w, h, full, false),
        &mut faded,
    ));
    let mut rotated = vec![layer(vec![
        r(-960.0, -540.0, 600.0, 300.0, [0.9, 0.3, 0.6, 1.0]),
        r(-960.0, -540.0, 100.0, 100.0, [1.0; 4]),
    ])];
    let t = &mut rotated[0].compositing.transform;
    (t.anchor_x, t.anchor_y, t.rotation, t.x, t.y) = (0.0, 0.0, 30.0, 300.0, 150.0);
    transforms.push(render(
        &gpu,
        &mut c,
        settings(w, h, full, true),
        &mut rotated,
    ));
    rows.push(transforms);

    let half = render(
        &gpu,
        &mut c,
        settings(w, h, PreviewScale::Half, true),
        &mut units_scene(),
    );
    rows.push(vec![
        render(&gpu, &mut c, settings(w, h, full, true), &mut units_scene()),
        enlarge(&half, 2),
        render(&gpu, &mut c, settings(h, w, full, true), &mut units_scene()),
    ]);

    let sheet_w = rows
        .iter()
        .map(|row| row.iter().map(|f| f.width + GAP).sum::<u32>() + GAP)
        .max()
        .unwrap_or(0);
    let sheet_h = rows
        .iter()
        .map(|row| row.iter().map(|f| f.height).max().unwrap_or(0) + GAP)
        .sum::<u32>()
        + GAP;
    let mut sheet = image::RgbaImage::from_pixel(sheet_w, sheet_h, image::Rgba([40, 40, 40, 255]));
    let mut y = GAP;
    for row in &rows {
        let mut x = GAP;
        for f in row {
            for (i, px) in f.pixels.chunks(4).enumerate() {
                let (fx, fy) = (i as u32 % f.width, i as u32 / f.width);
                sheet.put_pixel(x + fx, y + fy, image::Rgba([px[0], px[1], px[2], px[3]]));
            }
            x += f.width + GAP;
        }
        y += row.iter().map(|f| f.height).max().unwrap_or(0) + GAP;
    }
    sheet.save(&out).expect("write the contact sheet");
    let shown = std::fs::canonicalize(&out).unwrap_or(out);
    eprintln!("wrote {}", shown.display());
}
