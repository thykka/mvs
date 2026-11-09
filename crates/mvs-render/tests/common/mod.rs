//! Shared helpers for the GPU tests. They need a GPU adapter; CI uses
//! lavapipe (Mesa's software Vulkan driver).

#![allow(dead_code)]

use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use mvs_core::project::Compositing;
use mvs_render::content::{Fill, FillRect};
use mvs_render::gpu::Gpu;
use mvs_render::readback::{self, Frame};
use mvs_render::{Compositor, FrameSettings, LayerInput, PreviewScale, RenderSize};

/// The test process's one device. Tests run on parallel threads; sharing a
/// device behind a lock means no two threads create, use or destroy devices
/// at once, which software drivers don't always survive (`LESSONS.md`).
pub fn gpu() -> MutexGuard<'static, Gpu> {
    static GPU: OnceLock<Mutex<Gpu>> = OnceLock::new();
    GPU.get_or_init(|| {
        Mutex::new(
            Gpu::headless()
                .expect("the GPU tests need an adapter (install mesa-vulkan-drivers on Linux)"),
        )
    })
    .lock()
    // A failed test panics while holding the lock; the device is still fine.
    .unwrap_or_else(PoisonError::into_inner)
}

pub fn settings(width: u32, height: u32, linear_blending: bool) -> FrameSettings {
    FrameSettings {
        size: RenderSize::scaled(width, height, PreviewScale::Full),
        linear_blending,
    }
}

/// A rectangle given in render pixels (top-left origin), converted to units.
pub fn px_rect(s: &FrameSettings, x0: f64, y0: f64, x1: f64, y1: f64, color: [f32; 4]) -> FillRect {
    let u = s.size.unit();
    let (cx, cy) = (
        f64::from(s.size.width) / 2.0,
        f64::from(s.size.height) / 2.0,
    );
    FillRect {
        x: (x0 - cx) / u,
        y: (y0 - cy) / u,
        w: (x1 - x0) / u,
        h: (y1 - y0) / u,
        color,
    }
}

/// A test layer: solid rectangles with compositing parameters.
pub struct TestLayer {
    pub compositing: Compositing,
    pub fade: f64,
    pub fill: Fill,
}

impl TestLayer {
    pub fn new(rects: Vec<FillRect>) -> Self {
        Self {
            compositing: Compositing::default(),
            fade: 1.0,
            fill: Fill { rects },
        }
    }
}

/// Records one frame of `layers` into `encoder`.
pub fn record(
    gpu: &Gpu,
    compositor: &mut Compositor,
    encoder: &mut wgpu::CommandEncoder,
    s: &FrameSettings,
    layers: &mut [TestLayer],
) {
    let mut inputs: Vec<LayerInput> = layers
        .iter_mut()
        .map(|l| LayerInput {
            compositing: &l.compositing,
            fade: l.fade,
            content: &mut l.fill,
            effects: &mut [],
        })
        .collect();
    compositor.render(&gpu.device, &gpu.queue, encoder, s, &mut inputs);
}

/// Renders one frame and reads it back.
pub fn render(
    gpu: &Gpu,
    compositor: &mut Compositor,
    s: &FrameSettings,
    layers: &mut [TestLayer],
) -> Frame {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    record(gpu, compositor, &mut encoder, s, layers);
    gpu.queue.submit([encoder.finish()]);
    let output = compositor.output().expect("a frame was rendered");
    readback::read_texture(&gpu.device, &gpu.queue, output).expect("readback")
}

pub fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * f.width + x) * 4) as usize;
    [
        f.pixels[i],
        f.pixels[i + 1],
        f.pixels[i + 2],
        f.pixels[i + 3],
    ]
}
