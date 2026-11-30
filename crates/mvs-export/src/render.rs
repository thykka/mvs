//! The export render loop (`features/export.md` → Render): a fresh
//! [`FramePipeline`] steps and draws every frame from the first to the last,
//! at full resolution with no skipping, read back double-buffered into a
//! [`FrameSink`].

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use mvs_core::media_path;
use mvs_core::project::{Content, FontRef, LayerId, Project, TextContent};
use mvs_core::video::frame_index;
use mvs_render::filter::user;
use mvs_render::image::{self, ImageData};
use mvs_render::image_layer::ImageTexture;
use mvs_render::readback::{Frame, Readback};
use mvs_render::text::load_font_file;
use mvs_render::{FramePipeline, MediaSource, PreviewScale, Scene};
use mvs_script::Options;
use mvs_script::worker::EXPORT_WATCHDOG;
use mvs_video::decoder::Original;
use mvs_video::process::ffprobe_for;
use mvs_video::{VideoInfo, VideoSource, probe};

/// Where rendered frames go: ffmpeg, or a test's hash list.
pub trait FrameSink {
    fn write(&mut self, frame: &Frame) -> Result<(), String>;
}

/// The project's images and font files, loaded up front, by stored path.
#[derive(Default)]
pub struct LoadedMedia {
    images: BTreeMap<String, Arc<ImageTexture>>,
    fonts: BTreeMap<String, Arc<Vec<u8>>>,
    scripts: BTreeMap<String, Arc<str>>,
    /// User shader files' text, each checked to compile.
    shaders: BTreeMap<String, Arc<str>>,
    /// Each script's folder: its workers load its assets from there
    /// themselves, as it runs.
    script_dirs: BTreeMap<String, PathBuf>,
    videos: Option<Videos>,
}

/// Export's video layers: an original decoder per layer, decoding each
/// frame as the loop asks for it (`features/video-layer.md` → Decoding).
/// Export never uses proxies.
struct Videos {
    device: wgpu::Device,
    queue: wgpu::Queue,
    clips: Mutex<BTreeMap<LayerId, Clip>>,
    /// The first frame that couldn't be decoded.
    error: Mutex<Option<String>>,
}

struct Clip {
    stored_path: String,
    info: Arc<VideoInfo>,
    decoder: Original,
    /// The frame uploaded last, by index: a frame shown again isn't decoded
    /// or uploaded again.
    last: Option<(usize, Arc<ImageTexture>)>,
}

impl Clip {
    fn texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source_time: f64,
    ) -> Result<Arc<ImageTexture>, String> {
        let index = frame_index(&self.info.pts, source_time).ok_or("the video has no frames")?;
        if let Some((i, tex)) = &self.last
            && *i == index
        {
            return Ok(tex.clone());
        }
        let frame = self.decoder.frame(index)?;
        let tex = ImageTexture::from_rgba(device, queue, frame.size, &frame.pixels)
            .ok_or("the video frame is too big for the GPU")?;
        let tex = Arc::new(tex);
        self.last = Some((index, tex.clone()));
        Ok(tex)
    }
}

impl Videos {
    /// Probes each video file once and gives each video layer a decoder.
    fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        project: &Project,
        base: &str,
        ffmpeg: &Path,
    ) -> Result<Option<Self>, String> {
        let ffprobe = ffprobe_for(ffmpeg);
        let mut infos: BTreeMap<String, Arc<VideoInfo>> = BTreeMap::new();
        let mut clips = BTreeMap::new();
        for layer in &project.layers {
            let Content::Video(v) = &layer.content else {
                continue;
            };
            let file = media_path::resolve(base, &v.path);
            let info = match infos.get(&file) {
                Some(info) => info.clone(),
                None => {
                    let info = probe::probe(&ffprobe, Path::new(&file))
                        .map_err(|e| format!("couldn't load the video {file}: {e}"))?;
                    let info = Arc::new(info);
                    infos.insert(file.clone(), info.clone());
                    info
                }
            };
            let decoder = Original::new(ffmpeg, Path::new(&file), info.clone());
            clips.insert(
                layer.id,
                Clip {
                    stored_path: v.path.clone(),
                    info,
                    decoder,
                    last: None,
                },
            );
        }
        Ok((!clips.is_empty()).then(|| Self {
            device: device.clone(),
            queue: queue.clone(),
            clips: Mutex::new(clips),
            error: Mutex::new(None),
        }))
    }

    fn frame(&self, layer: LayerId, stored_path: &str, t: f64) -> Option<Arc<ImageTexture>> {
        let mut clips = self.clips.lock().unwrap_or_else(PoisonError::into_inner);
        let clip = clips.get_mut(&layer)?;
        if clip.stored_path != stored_path {
            return None;
        }
        match clip.texture(&self.device, &self.queue, t) {
            Ok(tex) => Some(tex),
            Err(e) => {
                let mut error = self.error.lock().unwrap_or_else(PoisonError::into_inner);
                error.get_or_insert(format!("video {stored_path}: {e}"));
                None
            }
        }
    }
}

impl LoadedMedia {
    /// Decodes and uploads every image an image layer uses, reads every
    /// font file a text layer uses, and probes every video a video layer
    /// uses (decoded through `ffmpeg` as the frames are drawn). Relative
    /// paths resolve against `base_dir`. A missing or broken file fails the
    /// export, unlike the preview, which just leaves the layer out.
    pub fn load(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        project: &Project,
        base_dir: &Path,
        ffmpeg: &Path,
    ) -> Result<Self, String> {
        let base = base_dir.to_string_lossy();
        let mut images = BTreeMap::new();
        let mut fonts = BTreeMap::new();
        let mut scripts = BTreeMap::new();
        let mut script_dirs = BTreeMap::new();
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
                Content::Script(s) if !scripts.contains_key(&s.path) => {
                    let file = media_path::resolve(&base, &s.path);
                    let text = std::fs::read_to_string(&file)
                        .map_err(|e| format!("couldn't read the script {file}: {e}"))?;
                    scripts.insert(s.path.clone(), Arc::from(text));
                    if let Some(dir) = Path::new(&file).parent() {
                        script_dirs.insert(s.path.clone(), dir.to_path_buf());
                    }
                }
                _ => {}
            }
        }
        let shaders = load_shaders(project, &base)?;
        let mut media = Self::from_data(device, queue, images);
        media.videos = Videos::load(device, queue, project, &base, ffmpeg)?;
        media.shaders = shaders;
        media.fonts = fonts;
        media.scripts = scripts;
        media.script_dirs = script_dirs;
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
            scripts: BTreeMap::new(),
            shaders: BTreeMap::new(),
            script_dirs: BTreeMap::new(),
            videos: None,
        }
    }

    /// Adds a script's text under its stored path.
    pub fn insert_script(&mut self, stored_path: &str, source: &str) {
        self.scripts.insert(stored_path.into(), source.into());
    }
}

impl MediaSource for LoadedMedia {
    fn image(&self, stored_path: &str) -> Option<Arc<ImageTexture>> {
        self.images.get(stored_path).cloned()
    }

    fn font(&self, stored_path: &str) -> Option<Arc<Vec<u8>>> {
        self.fonts.get(stored_path).cloned()
    }

    fn script(&self, stored_path: &str) -> Option<Arc<str>> {
        self.scripts.get(stored_path).cloned()
    }

    fn script_dir(&self, stored_path: &str) -> Option<PathBuf> {
        self.script_dirs.get(stored_path).cloned()
    }

    fn shader(&self, stored_path: &str) -> Option<Arc<str>> {
        self.shaders.get(stored_path).cloned()
    }

    fn video(&self, layer: LayerId, stored_path: &str, t: f64) -> Option<Arc<ImageTexture>> {
        self.videos.as_ref()?.frame(layer, stored_path, t)
    }

    fn video_error(&self) -> Option<String> {
        let videos = self.videos.as_ref()?;
        let error = videos.error.lock().unwrap_or_else(PoisonError::into_inner);
        error.clone()
    }
}

/// Reads every user shader file `project` uses and checks that it compiles
/// (`features/filter-layers.md` → Loading, errors and hot reload). Export
/// fails up front on any that's missing or doesn't, listing them all.
pub fn load_shaders(
    project: &Project,
    base_dir: &str,
) -> Result<BTreeMap<String, Arc<str>>, String> {
    let mut shaders = BTreeMap::new();
    let mut problems = Vec::new();
    for stored in user::sources(project) {
        let file = media_path::resolve(base_dir, stored);
        let checked = std::fs::read_to_string(&file)
            .map_err(|e| format!("couldn't read it: {e}"))
            .and_then(|text| {
                user::load(&text, &user::stem(stored))?;
                Ok(text)
            });
        match checked {
            Ok(text) => {
                shaders.insert(stored.to_owned(), Arc::from(text));
            }
            Err(e) => problems.push(format!("{file}: {e}")),
        }
    }
    if problems.is_empty() {
        Ok(shaders)
    } else {
        Err(format!(
            "shader files that can't be used:\n{}",
            problems.join("\n")
        ))
    }
}

/// Renders `frames` in order into `sink`, from a fresh pipeline. A range that
/// starts after frame 0 is first simulated from frame 0 without drawing, so
/// stateful content (scripts, modulation filters) is where the full export
/// has it. `keep_going` is asked before each frame, drawn or not, with the
/// number of frames stepped so far; `false` stops the loop (cancel) and
/// returns `Ok(false)`. A script error,
/// hang or unreadable script stops the export with an error naming the
/// layer, file and line.
pub fn render_frames(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    frames: Range<u64>,
    sink: &mut dyn FrameSink,
    keep_going: &mut dyn FnMut(u64) -> bool,
) -> Result<bool, String> {
    let mut pipeline = FramePipeline::new(device.clone(), queue.clone())
        .with_scripts(EXPORT_WATCHDOG, Options::default());
    let script_problem = |pipeline: &FramePipeline| -> Result<(), String> {
        match pipeline.script_problems(scene.project).first() {
            Some(p) => Err(format!("script error in {p}")),
            None => Ok(()),
        }
    };
    let mut readback = Readback::new();
    for n in 0..frames.end {
        if !keep_going(n) {
            readback.finish(device)?;
            return Ok(false);
        }
        pipeline.step(scene, n);
        script_problem(&pipeline)?;
        if n < frames.start {
            continue;
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("export frame"),
        });
        let output = pipeline.draw(&mut encoder, scene, n, PreviewScale::Full);
        let done = readback.copy(device, &mut encoder, output, n)?;
        // A draw error: its frame isn't written.
        script_problem(&pipeline)?;
        if let Some(e) = scene.media.video_error() {
            return Err(format!("couldn't decode a frame of {e}"));
        }
        readback.submitted(queue.submit([encoder.finish()]));
        if let Some(frame) = done {
            sink.write(&frame)?;
        }
    }
    for frame in readback.finish(device)? {
        sink.write(&frame)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{FilterContent, Layer, ShaderContent};

    /// Every missing or broken shader is listed, with its error.
    #[test]
    fn shaders_that_cant_be_used_are_all_listed() {
        let dir = std::env::temp_dir().join(format!("mvs-export-shaders-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good =
            "/* mvs-filter */\nfn pixel(uv: vec2f) -> vec4f {\n    return sample_input(uv);\n}\n";
        std::fs::write(dir.join("good.wgsl"), good).unwrap();
        std::fs::write(dir.join("bad.wgsl"), good.replace("(uv);", "(uv)")).unwrap();
        let mut p = Project::default();
        let sources = [
            Content::Filter(FilterContent {
                source: "good.wgsl".into(),
                ..FilterContent::default()
            }),
            Content::Filter(FilterContent {
                source: "bad.wgsl".into(),
                ..FilterContent::default()
            }),
            Content::Shader(ShaderContent {
                source: "gone.wgsl".into(),
                ..ShaderContent::default()
            }),
        ];
        for content in sources {
            let id = p.alloc_layer_id();
            p.layers.push(Layer::new(id, "l", 1, content));
        }
        let base = dir.to_string_lossy();
        let err = load_shaders(&p, &base).unwrap_err();
        assert!(err.contains("bad.wgsl: line 4: expected `;`"), "{err}");
        assert!(err.contains("gone.wgsl: couldn't read it"), "{err}");
        assert!(!err.contains("good.wgsl"), "{err}");
        p.layers.truncate(1);
        let loaded = load_shaders(&p, &base).unwrap();
        assert_eq!(loaded.keys().collect::<Vec<_>>(), ["good.wgsl"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
