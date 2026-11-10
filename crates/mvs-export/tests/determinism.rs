//! Guardrail #5 at the export level (`features/export.md` → Guardrails): the
//! export render loop, with a hashing sink instead of ffmpeg, gives identical
//! frames on two runs, and a frame rendered from a fresh start matches the
//! same frame of a full run. Needs a GPU adapter (lavapipe in CI).

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use mvs_core::determinism::hash_bytes;
use mvs_core::project::{BlendMode, Content, Fit, ImageContent, Layer, LayerId, Project};
use mvs_core::time::Timing;
use mvs_export::render::{ExportScene, FrameSink, LoadedImages, render_frames};
use mvs_render::gpu::Gpu;
use mvs_render::image::ImageData;
use mvs_render::readback::Frame;

const FRAMES: u64 = 30;

/// One device per test process, behind a lock: tests run on parallel
/// threads, and software drivers don't survive concurrent device setup
/// (`docs/dev/LESSONS.md`).
fn gpu() -> MutexGuard<'static, Gpu> {
    static GPU: OnceLock<Mutex<Gpu>> = OnceLock::new();
    GPU.get_or_init(|| {
        Mutex::new(
            Gpu::headless()
                .expect("the GPU tests need an adapter (install mesa-vulkan-drivers on Linux)"),
        )
    })
    .lock()
    .unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Hashes(Vec<(u64, u64)>);

impl FrameSink for Hashes {
    fn write(&mut self, frame: &Frame) -> Result<(), String> {
        assert_eq!((frame.width, frame.height), (160, 90));
        self.0.push((frame.tag, hash_bytes(&frame.pixels)));
        Ok(())
    }
}

fn gradient(w: u32, h: u32, tint: [u8; 3]) -> ImageData {
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            px.extend([
                (x * 255 / w) as u8 ^ tint[0],
                (y * 255 / h) as u8 ^ tint[1],
                tint[2],
                255,
            ]);
        }
    }
    ImageData::new([w, h], px).unwrap()
}

/// Two image layers: a blur-extended background, and a screen-blended layer
/// that fades in over the 30 frames and moves.
fn project() -> Project {
    let mut p = Project::default();
    p.output.width = 160;
    p.output.height = 90;
    p.output.fps = 30;
    p.padding.head = 0.0;
    p.padding.tail = 2.0;
    let image = |path: &str, fit| {
        Content::Image(ImageContent {
            path: path.into(),
            fit,
            ..ImageContent::default()
        })
    };
    p.layers.push(Layer::new(
        LayerId(1),
        "bg",
        1,
        image("bg.png", Fit::BlurExtend),
    ));
    let mut top = Layer::new(LayerId(2), "top", 2, image("top.png", Fit::Contain));
    top.timing = Timing {
        fade_in: 1.0,
        ..Timing::default()
    };
    top.compositing.blend = BlendMode::Screen;
    top.compositing.transform.scale = 0.6;
    top.compositing.transform.rotation = 15.0;
    p.layers.push(top);
    p
}

fn run(gpu: &Gpu, images: &LoadedImages, frames: std::ops::Range<u64>) -> Vec<(u64, u64)> {
    let project = project();
    let scene = ExportScene {
        project: &project,
        end: project.duration(0.0),
        images,
    };
    let mut sink = Hashes::default();
    let finished = render_frames(
        &gpu.device,
        &gpu.queue,
        &scene,
        frames,
        &mut sink,
        &mut |_| true,
    )
    .expect("render");
    assert!(finished);
    sink.0
}

#[test]
fn export_frames_are_deterministic() {
    let gpu = gpu();
    let data = BTreeMap::from([
        ("bg.png".to_string(), gradient(40, 30, [0, 0, 120])),
        ("top.png".to_string(), gradient(16, 16, [200, 40, 0])),
    ]);
    let images = LoadedImages::from_data(&gpu.device, &gpu.queue, data);

    let a = run(&gpu, &images, 0..FRAMES);
    let b = run(&gpu, &images, 0..FRAMES);
    assert_eq!(a, b);
    let tags: Vec<u64> = a.iter().map(|(t, _)| *t).collect();
    assert_eq!(
        tags,
        (0..FRAMES).collect::<Vec<_>>(),
        "every frame, in order"
    );
    // The fade animates, so frames differ.
    assert_ne!(a[0].1, a[15].1);

    // Frame N from a fresh start matches frame N of the full run.
    let n = 17;
    assert_eq!(run(&gpu, &images, n..n + 1), vec![a[n as usize]]);
}

#[test]
fn cancel_stops_the_loop() {
    let gpu = gpu();
    let project = project();
    let images = LoadedImages::default();
    let scene = ExportScene {
        project: &project,
        end: project.duration(0.0),
        images: &images,
    };
    let mut sink = Hashes::default();
    let finished = render_frames(
        &gpu.device,
        &gpu.queue,
        &scene,
        0..FRAMES,
        &mut sink,
        &mut |written| written < 5,
    )
    .expect("render");
    assert!(!finished);
    assert!(sink.0.len() <= 6, "{}", sink.0.len());
}
