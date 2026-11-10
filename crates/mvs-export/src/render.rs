//! The export render loop (`features/export.md` → Render): a fresh
//! [`FramePipeline`] steps and draws every frame from the first to the last,
//! at full resolution with no skipping, read back double-buffered into a
//! [`FrameSink`].

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use mvs_core::media_path;
use mvs_core::project::{Content, FontRef, Project, TextContent};
use mvs_render::image::{self, ImageData};
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback::{Frame, Readback};
use mvs_render::text::load_font_file;
use mvs_render::{FramePipeline, MediaSource, PreviewScale, Scene};

/// Where rendered frames go: ffmpeg, or a test's hash list.
pub trait FrameSink {
    fn write(&mut self, frame: &Frame) -> Result<(), String>;
}

/// The project's images and font files, loaded up front, by stored path.
#[derive(Default)]
pub struct LoadedMedia {
    images: BTreeMap<String, Arc<ImageTexture>>,
    fonts: BTreeMap<String, Arc<Vec<u8>>>,
}

impl LoadedMedia {
    /// Decodes and uploads every image an image layer uses, and reads every
    /// font file a text layer uses. Relative paths resolve against
    /// `base_dir`. A missing or broken file fails the export, unlike the
    /// preview, which just leaves the layer out.
    pub fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        project: &Project,
        base_dir: &Path,
    ) -> Result<Self, String> {
        let base = base_dir.to_string_lossy();
        let mut images = BTreeMap::new();
        let mut fonts = BTreeMap::new();
        for layer in &project.layers {
            match &layer.content {
                Content::Image(img) if !img.path.is_empty() && !images.contains_key(&img.path) => {
                    let file = media_path::resolve(&base, &img.path);
                    let decoded = image::decode(Path::new(&file))
                        .map_err(|e| format!("couldn't load the image {file}: {e}"))?;
                    images.insert(img.path.clone(), decoded);
                }
                Content::Text(TextContent {
                    font: FontRef::File(path),
                    ..
                }) if !fonts.contains_key(path) => {
                    let file = media_path::resolve(&base, path);
                    let data = load_font_file(Path::new(&file))
                        .map_err(|e| format!("couldn't load the font {file}: {e}"))?;
                    fonts.insert(path.clone(), Arc::new(data));
                }
                _ => {}
            }
        }
        let mut media = Self::from_data(device, queue, images);
        media.fonts = fonts;
        Ok(media)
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
        Self {
            images,
            fonts: BTreeMap::new(),
        }
    }
}

impl MediaSource for LoadedMedia {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>> {
        self.images.get(stored_path).cloned()
    }

    fn font(&self, stored_path: &str) -> Option<Arc<Vec<u8>>> {
        self.fonts.get(stored_path).cloned()
    }
}

/// Renders `frames` in order into `sink`, from a fresh pipeline. `keep_going`
/// is asked before each frame with the number of frames written so far;
/// `false` stops the loop (cancel) and returns `Ok(false)`.
pub fn render_frames(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    frames: Range<u64>,
    sink: &mut dyn FrameSink,
    keep_going: &mut dyn FnMut(u64) -> bool,
) -> Result<bool, String> {
    let mut pipeline = FramePipeline::new(device.clone(), queue.clone());
    let mut readback = Readback::new();
    let mut written = 0;
    for n in frames {
        if !keep_going(written) {
            readback.finish(device)?;
            return Ok(false);
        }
        pipeline.step(scene, n);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("export frame"),
        });
        let output = pipeline.draw(&mut encoder, scene, n, PreviewScale::Full);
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
