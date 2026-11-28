//! Video layer media for the preview (`features/video-layer.md` → Decoding,
//! Proxies): probes each source in the background, makes its proxy, and
//! hands the renderer each clip's frame.
//!
//! Which decoder a frame comes from:
//! - the proxy, once it's ready, decoded on the UI thread (a half-size
//!   JPEG decodes in a few milliseconds), while scrubbing and playing;
//! - the original, on the clip's own decoder thread, when the frame has
//!   stayed the same for [`SETTLE`] seconds (paused): the exact full-size
//!   frame then replaces the proxy frame;
//! - the original for every frame before the proxy is ready, holding the
//!   last decoded frame while a seek is pending.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use eframe::egui;

use mvs_core::media_path;
use mvs_core::project::{Content, LayerId, Project};
use mvs_core::video::frame_index;
use mvs_render::image_layer::ImageTexture;
use mvs_video::decoder::Original;
use mvs_video::probe::{ProbeError, probe};
use mvs_video::process::ffprobe_for;
use mvs_video::proxy::{ProxyReader, make_proxy};
use mvs_video::{VideoFrame, VideoInfo, VideoSource, cache};

use crate::stats::{Profile, Stopwatch};

/// How long a paused frame waits before the original decoder replaces the
/// proxy frame, in seconds.
pub const SETTLE: f64 = 0.25;

enum Probe {
    Running(Receiver<Result<VideoInfo, ProbeError>>),
    Ready(Arc<VideoInfo>),
    Failed(ProbeError),
}

/// A proxy being made; dropping it cancels it.
struct ProxyJob {
    progress: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<bool, String>>,
}

impl Drop for ProxyJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

enum Proxy {
    /// Not looked for yet, or there's no proxy folder.
    None,
    Making(ProxyJob),
    Ready(PathBuf),
    /// Failed or cancelled: the preview keeps using the original decoder.
    Failed,
}

/// A source file, by resolved path.
struct Source {
    probe: Probe,
    proxy: Proxy,
}

/// A clip's original decoder, on its own thread. It decodes the latest
/// index asked for and skips older requests.
struct Worker {
    tx: Sender<usize>,
    rx: Receiver<Result<VideoFrame, String>>,
}

impl Worker {
    fn spawn(
        ffmpeg: PathBuf,
        file: PathBuf,
        info: Arc<VideoInfo>,
        ctx: Option<egui::Context>,
    ) -> Self {
        let (tx, requests) = channel::<usize>();
        let (results, rx) = channel();
        std::thread::spawn(move || {
            let mut decoder = Original::new(&ffmpeg, &file, info);
            while let Ok(mut index) = requests.recv() {
                while let Ok(newer) = requests.try_recv() {
                    index = newer;
                }
                if results.send(decoder.frame(index)).is_err() {
                    break;
                }
                if let Some(ctx) = &ctx {
                    ctx.request_repaint();
                }
            }
        });
        Self { tx, rx }
    }
}

/// What a clip shows and has asked for.
#[derive(Default)]
struct ClipState {
    /// The frame the preview last asked for.
    wanted: Option<usize>,
    /// When `wanted` was first seen by [`VideoFiles::poll`] (egui time).
    wanted_since: Option<f64>,
    /// The last index sent to the original decoder.
    requested: Option<usize>,
    /// The last frame from the original decoder.
    original: Option<(usize, Arc<ImageTexture>)>,
    /// The last frame from the proxy.
    proxied: Option<(usize, Arc<ImageTexture>)>,
    /// The proxy is open; `None` until it's ready.
    proxy: Option<ProxyReader>,
}

/// A video layer's decoders.
struct Clip {
    resolved: String,
    worker: Option<Worker>,
    state: RefCell<ClipState>,
    /// A frame couldn't be decoded.
    error: Option<String>,
}

pub struct VideoFiles {
    ctx: Option<egui::Context>,
    /// The ffmpeg to run (from the app settings); ffprobe is next to it.
    ffmpeg: PathBuf,
    /// Where proxies go; `None` turns them off (tests, or no cache folder).
    proxy_dir: Option<PathBuf>,
    base_dir: String,
    sources: BTreeMap<String, Source>,
    /// Paths probed for an Add or Replace before a layer uses them.
    extra: BTreeSet<String>,
    clips: BTreeMap<LayerId, Clip>,
    gpu: Option<(wgpu::Device, wgpu::Queue)>,
    /// Bumped whenever something a frame shows may have changed: a probe,
    /// a proxy or an original frame arriving.
    version: u64,
    /// The proxy cache's soft cap, in bytes.
    proxy_cap: u64,
    /// The over-the-cap notice is shown once.
    over_cap_noticed: bool,
    /// Work done since the last [`VideoFiles::profile_into`].
    work: RefCell<Work>,
}

/// What the video layers cost, for the profile window.
#[derive(Default)]
struct Work {
    /// Proxy frames decoded and their ms (read and JPEG decode).
    proxy: Vec<f64>,
    /// Frame uploads and their ms.
    uploads: Vec<f64>,
    /// Original frames that arrived from the decoder threads.
    originals: u64,
    /// Requests sent to the decoder threads.
    requests: u64,
    /// Frames drawn with an older frame while the wanted one was pending.
    held: u64,
}

impl VideoFiles {
    /// Repaints `ctx` when a decoder delivers a frame. Without a context
    /// (tests), there are no proxies either.
    pub fn new(ctx: Option<egui::Context>) -> Self {
        Self {
            proxy_dir: ctx.as_ref().and_then(|_| cache::proxy_dir()),
            ctx,
            ffmpeg: PathBuf::from("ffmpeg"),
            base_dir: String::new(),
            sources: BTreeMap::new(),
            extra: BTreeSet::new(),
            clips: BTreeMap::new(),
            gpu: None,
            version: 0,
            proxy_cap: 20_000_000_000,
            over_cap_noticed: false,
            work: RefCell::default(),
        }
    }

    /// The proxy cache's cap from now on. A lower one applies the next time
    /// a proxy is made.
    pub fn set_proxy_cap(&mut self, bytes: u64) {
        self.proxy_cap = bytes;
    }

    /// What the proxy cache uses on disk, if there's a cache folder.
    pub fn cache_bytes(&self) -> Option<u64> {
        let dir = self.proxy_dir.as_ref()?;
        Some(cache::list(dir).iter().map(|e| e.bytes).sum())
    }

    /// Removes every proxy the open project doesn't use.
    pub fn clear_cache(&mut self) {
        if let Some(dir) = &self.proxy_dir {
            cache::enforce(dir, &self.proxies_in_use(), 0);
        }
    }

    fn proxies_in_use(&self) -> BTreeSet<String> {
        self.sources
            .keys()
            .filter_map(|p| cache::proxy_name_for(Path::new(p)).ok())
            .collect()
    }

    /// Uses `ffmpeg` from now on. A change starts every file over, so
    /// files that failed for want of ffmpeg are tried again.
    pub fn set_ffmpeg(&mut self, ffmpeg: &Path) {
        if self.ffmpeg != ffmpeg {
            self.ffmpeg = ffmpeg.to_path_buf();
            self.sources.clear();
            self.clips.clear();
            self.version += 1;
        }
    }

    /// Starts on the video files `project` uses and drops the ones it no
    /// longer does. Relative paths resolve against `base_dir`.
    pub fn sync(&mut self, project: &Project, base_dir: &Path) {
        self.base_dir = base_dir.to_string_lossy().into_owned();
        let layers: BTreeMap<LayerId, String> = project
            .layers
            .iter()
            .filter_map(|l| match &l.content {
                Content::Video(v) if !v.path.is_empty() => {
                    Some((l.id, media_path::resolve(&self.base_dir, &v.path)))
                }
                _ => None,
            })
            .collect();
        let before = (self.clips.len(), self.sources.len());
        self.clips
            .retain(|id, c| layers.get(id).is_some_and(|p| *p == c.resolved));
        let wanted: BTreeSet<String> = layers.values().chain(&self.extra).cloned().collect();
        self.sources.retain(|path, _| wanted.contains(path));
        if (self.clips.len(), self.sources.len()) != before {
            self.version += 1;
        }
        for path in wanted {
            if !self.sources.contains_key(&path) {
                self.start_probe(path);
            }
        }
        for (id, resolved) in layers {
            self.clips.entry(id).or_insert_with(|| Clip {
                resolved,
                worker: None,
                state: RefCell::default(),
                error: None,
            });
        }
    }

    fn start_probe(&mut self, path: String) {
        let (tx, rx) = channel();
        let file = PathBuf::from(&path);
        let ffprobe = ffprobe_for(&self.ffmpeg);
        std::thread::spawn(move || {
            let _ = tx.send(probe(&ffprobe, &file));
        });
        let source = Source {
            probe: Probe::Running(rx),
            proxy: Proxy::None,
        };
        self.sources.insert(path, source);
    }

    /// Probes a file that no layer uses yet (Video… and Replace…): `None`
    /// while it runs. Call [`VideoFiles::forget`] once it's handled.
    pub fn probe(&mut self, resolved: &str) -> Option<Result<Arc<VideoInfo>, ProbeError>> {
        if self.extra.insert(resolved.into()) && !self.sources.contains_key(resolved) {
            self.start_probe(resolved.into());
        }
        match &self.sources.get(resolved)?.probe {
            Probe::Running(_) => None,
            Probe::Ready(info) => Some(Ok(info.clone())),
            Probe::Failed(e) => Some(Err(e.clone())),
        }
    }

    /// Stops keeping a file probed with [`VideoFiles::probe`].
    pub fn forget(&mut self, resolved: &str) {
        self.extra.remove(resolved);
    }

    /// Collects finished probes, proxies and decoded frames, and asks for
    /// the exact frame of clips paused for [`SETTLE`] seconds. `now` is the
    /// egui time. Returns messages for the user.
    pub fn poll(&mut self, now: f64, rs: Option<(&wgpu::Device, &wgpu::Queue)>) -> Vec<String> {
        if let Some((device, queue)) = rs {
            self.gpu = Some((device.clone(), queue.clone()));
        }
        let mut messages = Vec::new();
        let mut finished_proxy = false;
        for (path, source) in &mut self.sources {
            if let Probe::Running(rx) = &source.probe {
                source.probe = match rx.try_recv() {
                    Ok(Ok(info)) => Probe::Ready(Arc::new(info)),
                    Ok(Err(e)) => Probe::Failed(e),
                    Err(TryRecvError::Empty) => continue,
                    Err(TryRecvError::Disconnected) => {
                        Probe::Failed(ProbeError::Failed("ffprobe stopped".into()))
                    }
                };
                self.version += 1;
            }
            let Probe::Ready(info) = &source.probe else {
                continue;
            };
            match &source.proxy {
                Proxy::None => {
                    if let Some(dir) = &self.proxy_dir {
                        source.proxy = start_proxy(&self.ffmpeg, dir, path, info, self.ctx.clone());
                    }
                }
                Proxy::Making(job) => {
                    source.proxy = match job.rx.try_recv() {
                        Ok(Ok(true)) => {
                            finished_proxy = true;
                            Proxy::Ready(proxy_path(self.proxy_dir.as_deref(), path))
                        }
                        Ok(Ok(false)) => Proxy::Failed,
                        Ok(Err(e)) => {
                            messages.push(format!("Couldn't make the proxy of {path}: {e}"));
                            Proxy::Failed
                        }
                        Err(TryRecvError::Empty) => continue,
                        Err(TryRecvError::Disconnected) => Proxy::Failed,
                    };
                    self.version += 1;
                }
                Proxy::Ready(_) | Proxy::Failed => {}
            }
        }
        if finished_proxy {
            messages.extend(self.enforce_cap());
        }
        for clip in self.clips.values_mut() {
            let Some(source) = self.sources.get(&clip.resolved) else {
                continue;
            };
            let Probe::Ready(info) = &source.probe else {
                continue;
            };
            let worker = clip.worker.get_or_insert_with(|| {
                Worker::spawn(
                    self.ffmpeg.clone(),
                    PathBuf::from(&clip.resolved),
                    info.clone(),
                    self.ctx.clone(),
                )
            });
            let state = clip.state.get_mut();
            if state.proxy.is_none()
                && let Proxy::Ready(path) = &source.proxy
            {
                match ProxyReader::open(path) {
                    Ok(reader) => {
                        cache::touch(path);
                        state.proxy = Some(reader);
                        self.version += 1;
                    }
                    Err(e) => clip.error = Some(e),
                }
            }
            while let Ok(result) = worker.rx.try_recv() {
                match result {
                    Ok(frame) => {
                        let watch = Stopwatch::start();
                        let tex = self.gpu.as_ref().and_then(|(d, q)| upload(d, q, &frame));
                        let work = self.work.get_mut();
                        work.uploads.push(watch.ms());
                        work.originals += 1;
                        if let Some(tex) = tex {
                            state.original = Some((frame.index, tex));
                            clip.error = None;
                            self.version += 1;
                        }
                    }
                    Err(e) => {
                        clip.error = Some(e);
                        // Asked again on the next change.
                        state.requested = None;
                        self.version += 1;
                    }
                }
            }
            // Paused on a proxy frame: after a moment, the exact one.
            let Some(wanted) = state.wanted else {
                continue;
            };
            let shown = state.original.as_ref().map(|(i, _)| *i);
            if state.proxy.is_none() || shown == Some(wanted) || state.requested == Some(wanted) {
                continue;
            }
            let since = *state.wanted_since.get_or_insert(now);
            if now - since >= SETTLE {
                state.requested = Some(wanted);
                self.work.get_mut().requests += 1;
                let _ = worker.tx.send(wanted);
            } else if let Some(ctx) = &self.ctx {
                let left = SETTLE - (now - since);
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
        }
        messages
    }

    /// Removes other projects' proxies past the cap; the notice when this
    /// project's alone exceed it.
    fn enforce_cap(&mut self) -> Option<String> {
        let dir = self.proxy_dir.as_ref()?;
        let over = cache::enforce(dir, &self.proxies_in_use(), self.proxy_cap)?;
        if std::mem::replace(&mut self.over_cap_noticed, true) {
            return None;
        }
        let gb = |b: u64| b as f64 / 1e9;
        Some(format!(
            "Proxies for this project use {:.0} GB, over the {:.0} GB cap",
            gb(over),
            gb(self.proxy_cap)
        ))
    }

    fn source(&self, stored: &str) -> Option<&Source> {
        if stored.is_empty() {
            return None;
        }
        self.sources
            .get(&media_path::resolve(&self.base_dir, stored))
    }

    /// A source's probed facts, once known.
    pub fn info(&self, stored: &str) -> Option<Arc<VideoInfo>> {
        match &self.source(stored)?.probe {
            Probe::Ready(info) => Some(info.clone()),
            _ => None,
        }
    }

    /// Why a video layer can't show: no file, a file that couldn't be
    /// probed, or a frame that couldn't be decoded.
    pub fn error(&self, layer: LayerId, stored: &str) -> Option<String> {
        if stored.is_empty() {
            return Some("no video file chosen".into());
        }
        if let Some(Probe::Failed(e)) = self.source(stored).map(|s| &s.probe) {
            return Some(format!("can't load {stored}: {e}"));
        }
        self.clips.get(&layer)?.error.clone()
    }

    /// How far the proxy of a source is, from 0 to 1, while it's being made.
    pub fn proxy_progress(&self, stored: &str) -> Option<f32> {
        let source = self.source(stored)?;
        let (Proxy::Making(job), Probe::Ready(info)) = (&source.proxy, &source.probe) else {
            return None;
        };
        let done = job.progress.load(Ordering::Relaxed) as f32;
        Some((done / info.pts.len().max(1) as f32).min(1.0))
    }

    /// Whether a proxy is being made.
    pub fn making_proxies(&self) -> bool {
        self.sources
            .values()
            .any(|s| matches!(s.proxy, Proxy::Making(_)))
    }

    pub fn is_loading(&self) -> bool {
        self.sources
            .values()
            .any(|s| matches!(s.probe, Probe::Running(_)))
    }

    /// Changes whenever a frame may show differently.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// A clip's texture at source time `t` (see the module docs).
    pub fn frame(&self, layer: LayerId, stored: &str, t: f64) -> Option<Arc<ImageTexture>> {
        let clip = self.clips.get(&layer)?;
        if clip.resolved != media_path::resolve(&self.base_dir, stored) {
            return None;
        }
        let info = self.info(stored)?;
        let index = frame_index(&info.pts, t)?;
        let mut state = clip.state.borrow_mut();
        if state.wanted != Some(index) {
            state.wanted = Some(index);
            state.wanted_since = None;
        }
        if let Some((i, tex)) = &state.original
            && *i == index
        {
            return Some(tex.clone());
        }
        if let Some(tex) = self.proxy_frame(&mut state, index) {
            return Some(tex);
        }
        // No proxy yet: the original decoder, holding the last frame.
        if state.proxy.is_none()
            && state.requested != Some(index)
            && let Some(worker) = &clip.worker
        {
            state.requested = Some(index);
            self.work.borrow_mut().requests += 1;
            let _ = worker.tx.send(index);
        }
        let held = state.original.as_ref().map(|(_, tex)| tex.clone());
        if held.is_some() {
            self.work.borrow_mut().held += 1;
        }
        held
    }

    /// Adds the work done since the last call to `profile`.
    pub fn profile_into(&self, profile: &mut Profile) {
        let work = self.work.take();
        for ms in work.proxy {
            profile.add("video: proxy decode", ms);
        }
        for ms in work.uploads {
            profile.add("video: upload", ms);
        }
        profile.count("video: original frames", work.originals);
        profile.count("video: decoder requests", work.requests);
        profile.count("video: held frames", work.held);
    }

    /// One line per video layer: its source, size and proxy state.
    pub fn describe(&self) -> Vec<String> {
        self.clips
            .iter()
            .map(|(id, clip)| {
                let source = self.sources.get(&clip.resolved);
                let size = match source.map(|s| &s.probe) {
                    Some(Probe::Ready(i)) => {
                        format!("{}x{}, {} frames", i.width, i.height, i.pts.len())
                    }
                    Some(Probe::Running(_)) => "probing".into(),
                    Some(Probe::Failed(e)) => format!("failed: {e}"),
                    None => "no source".into(),
                };
                let proxy = match source.map(|s| &s.proxy) {
                    Some(Proxy::Making(job)) => {
                        format!(
                            "proxy making ({} frames done)",
                            job.progress.load(Ordering::Relaxed)
                        )
                    }
                    Some(Proxy::Ready(_)) if clip.state.borrow().proxy.is_some() => {
                        "proxy in use".into()
                    }
                    Some(Proxy::Ready(_)) => "proxy ready, not open".into(),
                    Some(Proxy::Failed) => "proxy failed".into(),
                    Some(Proxy::None) | None => "no proxy".into(),
                };
                let file = Path::new(&clip.resolved)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                format!("layer {id}: {file}: {size}; {proxy}")
            })
            .collect()
    }

    fn proxy_frame(&self, state: &mut ClipState, index: usize) -> Option<Arc<ImageTexture>> {
        if let Some((i, tex)) = &state.proxied
            && *i == index
        {
            return Some(tex.clone());
        }
        let (device, queue) = self.gpu.as_ref()?;
        let watch = Stopwatch::start();
        let frame = state.proxy.as_mut()?.frame(index).ok()?;
        let decoded = watch.ms();
        let tex = upload(device, queue, &frame);
        let mut work = self.work.borrow_mut();
        work.proxy.push(decoded);
        work.uploads.push(watch.ms() - decoded);
        let tex = tex?;
        state.proxied = Some((index, tex.clone()));
        Some(tex)
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, f: &VideoFrame) -> Option<Arc<ImageTexture>> {
    ImageTexture::from_rgba(device, queue, f.size, &f.pixels).map(Arc::new)
}

fn proxy_path(dir: Option<&Path>, source: &str) -> PathBuf {
    let name = cache::proxy_name_for(Path::new(source)).unwrap_or_default();
    dir.unwrap_or(Path::new("")).join(name)
}

/// Uses the proxy in `dir` if it's there, else starts making it.
fn start_proxy(
    ffmpeg: &Path,
    dir: &Path,
    source: &str,
    info: &Arc<VideoInfo>,
    ctx: Option<egui::Context>,
) -> Proxy {
    let path = proxy_path(Some(dir), source);
    if path.is_file() {
        return Proxy::Ready(path);
    }
    let progress = Arc::new(AtomicU64::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    let (p, c, info) = (progress.clone(), cancel.clone(), info.clone());
    let file = PathBuf::from(source);
    let ffmpeg = ffmpeg.to_path_buf();
    std::thread::spawn(move || {
        let made = make_proxy(&ffmpeg, &file, &info, &path, &p, &c);
        let _ = tx.send(made);
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    });
    Proxy::Making(ProxyJob {
        progress,
        cancel,
        rx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::{Layer, VideoContent};

    fn project(paths: &[&str]) -> Project {
        let mut p = Project::default();
        for (i, path) in paths.iter().enumerate() {
            let v = VideoContent {
                path: path.to_string(),
                ..VideoContent::default()
            };
            let mut layer = Layer::new(LayerId(i as u64 + 1), "v", 0, Content::Video(v));
            layer.timing.out = Some(1.0);
            p.layers.push(layer);
        }
        p
    }

    #[test]
    fn keeps_a_clip_per_layer_and_a_source_per_file() {
        let mut v = VideoFiles::new(None);
        let dir = Path::new("/nonexistent-mvs-test");
        v.sync(&project(&["a.mp4", "a.mp4", "b.mp4"]), dir);
        assert_eq!(v.clips.len(), 3);
        assert_eq!(v.sources.len(), 2);
        assert!(
            v.is_loading()
                || v.sources
                    .values()
                    .all(|s| !matches!(s.probe, Probe::Ready(_)))
        );
        let ver = v.version();
        v.sync(&project(&["b.mp4"]), dir);
        assert_eq!(v.clips.len(), 1);
        assert_eq!(
            v.sources.keys().collect::<Vec<_>>(),
            ["/nonexistent-mvs-test/b.mp4"]
        );
        assert!(v.version() > ver);
        assert!(
            v.frame(LayerId(1), "b.mp4", 0.0).is_none(),
            "not probed yet"
        );
        assert_eq!(
            v.error(LayerId(1), "").as_deref(),
            Some("no video file chosen")
        );
    }

    #[test]
    fn probes_for_adding_are_kept_until_forgotten() {
        let mut v = VideoFiles::new(None);
        let dir = Path::new("/nonexistent-mvs-test");
        v.sync(&Project::default(), dir);
        let path = "/nonexistent-mvs-test/new.mp4";
        let mut result = v.probe(path);
        while result.is_none() {
            std::thread::yield_now();
            v.poll(0.0, None);
            result = v.probe(path);
        }
        assert!(matches!(result, Some(Err(_))), "the file doesn't exist");
        v.sync(&Project::default(), dir);
        assert!(v.sources.contains_key(path), "still wanted");
        v.forget(path);
        v.sync(&Project::default(), dir);
        assert!(v.sources.is_empty());
    }
}
