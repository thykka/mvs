//! The frame pipeline's protocol: reset, step and draw. Preview and export
//! both drive it, so these tests pin what both rely on
//! (`features/preview-playback.md` → Equivalence).

mod common;

use std::sync::Arc;

use common::gpu;
use mvs_core::determinism::hash_bytes;
use mvs_core::project::{Content, Layer, LayerId, Project, TextContent};
use mvs_core::time::Timing;
use mvs_render::gpu::Gpu;
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback;
use mvs_render::{FramePipeline, MediaSource, PreviewScale, Scene};

struct NoMedia;

impl MediaSource for NoMedia {
    fn image(&self, _: &str) -> Option<Arc<ImageTexture>> {
        None
    }
    fn font(&self, _: &str) -> Option<Arc<Vec<u8>>> {
        None
    }
}

/// A tiny project whose text fades in over its first second, so frames
/// differ.
fn project() -> Project {
    let mut p = Project::default();
    p.output.width = 64;
    p.output.height = 36;
    p.output.fps = 30;
    let mut layer = Layer::new(
        LayerId(1),
        "text",
        1,
        Content::Text(TextContent {
            text: "Hi".into(),
            ..TextContent::default()
        }),
    );
    layer.timing = Timing {
        fade_in: 1.0,
        ..Timing::default()
    };
    p.layers.push(layer);
    p.next_layer_id = 2;
    p
}

fn scene(p: &Project) -> Scene<'_> {
    Scene {
        project: p,
        end: 2.0,
        media: &NoMedia,
    }
}

fn draw_hash(gpu: &Gpu, pipeline: &mut FramePipeline, scene: &Scene, frame: u64) -> u64 {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let output = pipeline.draw(&mut encoder, scene, frame, PreviewScale::Full);
    gpu.queue.submit([encoder.finish()]);
    let f = readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback");
    hash_bytes(&f.pixels)
}

#[test]
fn steps_and_resets_track_the_simulated_frame() {
    let gpu = gpu();
    let p = project();
    let scene = scene(&p);
    let mut pipeline = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    assert_eq!(pipeline.simulated(), None);
    pipeline.step(&scene, 4);
    pipeline.step(&scene, 5);
    assert_eq!(pipeline.simulated(), Some(5));
    draw_hash(&gpu, &mut pipeline, &scene, 5);
    assert_eq!(pipeline.simulated(), Some(5), "drawing doesn't step");
    pipeline.reset();
    assert_eq!(pipeline.simulated(), None);
}

#[test]
fn drawing_only_some_frames_matches_drawing_every_frame() {
    // Export draws every frame; the preview steps every frame but draws only
    // some. Drawing must not change what later frames look like.
    let gpu = gpu();
    let p = project();
    let scene = scene(&p);
    let mut export = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    let mut every = Vec::new();
    for n in 0..20 {
        export.step(&scene, n);
        every.push(draw_hash(&gpu, &mut export, &scene, n));
    }
    assert_ne!(every[0], every[19], "the fade animates");

    let mut preview = FramePipeline::new(gpu.device.clone(), gpu.queue.clone());
    for n in 0..20 {
        preview.step(&scene, n);
        if n % 7 == 6 {
            assert_eq!(draw_hash(&gpu, &mut preview, &scene, n), every[n as usize]);
        }
    }
}
