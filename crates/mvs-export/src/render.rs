//! The export render loop (`features/export.md` → Render): fresh state, every
//! frame from the first to the last at its exact time, full resolution, no
//! skipping, read back double-buffered into a [`FrameSink`].

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use mvs_core::media_path;
use mvs_core::project::{Content, Project};
use mvs_core::time::frame_time;
use mvs_render::image::{self, ImageData};
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback::{Frame, Readback};
use mvs_render::scene::{ImageSource, render_project};
use mvs_render::{Compositor, FrameSettings, PreviewScale, RenderSize};

/// Where rendered frames go: ffmpeg, or a test's hash list.
pub trait FrameSink {
    fn write(&mut self, frame: &Frame) -> Result<(), String>;
}

/// The project's images, loaded up front, by stored path.
#[derive(Default)]
pub struct LoadedImages {
    images: BTreeMap<String, Arc<ImageTexture>>,
}

impl LoadedImages {
    /// Decodes and uploads every image an image layer uses. Relative paths
    /// resolve against `base_dir`. A missing or broken image fails the
    /// export, unlike the preview, which just leaves the layer out.
    pub fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        project: &Project,
        base_dir: &Path,
    ) -> Result<Self, String> {
        let base = base_dir.to_string_lossy();
        let mut data = BTreeMap::new();
        for layer in &project.layers {
            if let Content::Image(img) = &layer.content
                && !img.path.is_empty()
                && !data.contains_key(&img.path)
            {
                let file = media_path::resolve(&base, &img.path);
                let decoded = image::decode(Path::new(&file))
                    .map_err(|e| format!("couldn't load the image {file}: {e}"))?;
                data.insert(img.path.clone(), decoded);
            }
        }
        Ok(Self::from_data(device, queue, data))
    }

    /// Uploads already decoded images, keyed by stored path.
    pub fn from_data(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: BTreeMap<String, ImageData>,
    ) -> Self {
        let images = data
            .into_iter()
            .map(|(path, d)| (path, Arc::new(ImageTexture::new(device, queue, &d))))
            .collect();
        Self { images }
    }
}

impl ImageSource for LoadedImages {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>> {
        self.images.get(stored_path).cloned()
    }
}

/// What to render.
pub struct ExportScene<'a> {
    pub project: &'a Project,
    /// The project end in seconds (padding plus the audio's length).
    pub end: f64,
    pub images: &'a dyn ImageSource,
}

/// The frame size of an export: the project's output size at full scale.
pub fn export_settings(project: &Project) -> FrameSettings {
    let out = &project.output;
    FrameSettings {
        size: RenderSize::scaled(out.width, out.height, PreviewScale::Full),
        linear_blending: out.linear_blending,
    }
}

/// Renders `frames` in order into `sink`, from a fresh compositor. `keep_going`
/// is asked before each frame with the number of frames written so far;
/// `false` stops the loop (cancel) and returns `Ok(false)`.
pub fn render_frames(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &ExportScene,
    frames: Range<u64>,
    sink: &mut dyn FrameSink,
    keep_going: &mut dyn FnMut(u64) -> bool,
) -> Result<bool, String> {
    let settings = export_settings(scene.project);
    let fps = scene.project.output.fps.max(1);
    let mut compositor = Compositor::new(device);
    let mut readback = Readback::new();
    let mut written = 0;
    // TODO(script): fresh script runtimes; step `update` once per frame.
    // TODO(modulation): fresh modulation filters, stepped once per frame.
    for n in frames {
        if !keep_going(written) {
            readback.finish(device)?;
            return Ok(false);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("export frame"),
        });
        render_project(
            &mut compositor,
            device,
            queue,
            &mut encoder,
            &settings,
            scene.project,
            frame_time(n, fps),
            scene.end,
            scene.images,
        );
        let output = compositor.output().ok_or("no frame was rendered")?;
        let done = readback.copy(device, &mut encoder, output, n)?;
        readback.submitted(queue.submit([encoder.finish()]));
        if let Some(frame) = done {
            sink.write(&frame)?;
            written += 1;
        }
    }
    for frame in readback.finish(device)? {
        sink.write(&frame)?;
    }
    Ok(true)
}
