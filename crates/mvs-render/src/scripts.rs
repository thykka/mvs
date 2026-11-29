//! Script layers in the frame pipeline (`features/script-runtime.md`):
//! one [`Worker`] per script layer, hot reload when the file's text
//! changes, the seek modes, the watchdog, and each layer's status for the
//! UI.
//!
//! Each step fans out to every visible script layer's worker, then collects
//! the results in layer order, so the workers run in parallel and the order
//! can't affect the output.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mvs_audio::data::AudioData;
use mvs_core::modulation::eval::{apply, keyed};
use mvs_core::modulation::keyframes::{self, KeyValue};
use mvs_core::modulation::params::Param;
use mvs_core::modulation::{AudioFeatures, ModulationState, Reading};
use mvs_core::project::{Content, Layer, LayerId, Project, SeekChoice};
use mvs_core::time::{frame_count, frame_time};
use mvs_script::Options;
use mvs_script::decl::{Info, OnChange, ParamDecl, ParamKind, ParamValue, SeekMode, resolve};
use mvs_script::draw::DrawList;
use mvs_script::script::{FrameInputs, ScriptError, TempoInputs};
use mvs_script::worker::{Job, Outcome, PREVIEW_WATCHDOG, Reply, Worker};

use crate::pipeline::Scene;
use crate::vector::DrawId;

/// Resimulation steps at most this many frames per [`ScriptLayers::step`],
/// so the preview stays responsive and can show progress.
pub const RESIM_CHUNK: u64 = 240;

/// The most log lines kept per layer.
pub const LOG_LINES: usize = 200;

/// A script layer's state, as the UI shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptView {
    /// What the running version declares; `None` until a version loads.
    pub info: Option<Info>,
    /// The file couldn't be read (the app reports why).
    pub missing: bool,
    /// The latest version didn't load. The last good one keeps running.
    pub load_error: Option<ScriptError>,
    /// `update` or `draw` failed: the layer is frozen until the next
    /// successful reload.
    pub error: Option<ScriptError>,
    /// A call didn't return within the watchdog time. Saving the script
    /// starts a fresh worker.
    pub hung: bool,
    /// Resimulation after a seek: frames done and total.
    pub resimulating: Option<(u64, u64)>,
    /// The latest `print` lines, oldest first.
    pub log: VecDeque<String>,
}

impl ScriptView {
    /// The problem to show over the preview, if any.
    pub fn problem(&self) -> Option<String> {
        if self.hung {
            return Some("hung, fix the script and save".into());
        }
        let e = self.error.as_ref().or(self.load_error.as_ref())?;
        Some(if e.traceback.is_empty() {
            e.message.clone()
        } else {
            format!("{}\n{}", e.message, e.traceback)
        })
    }
}

/// An unfinished resimulation.
struct Resim {
    /// The next frame to update.
    next: u64,
    /// The layer's first frame.
    first: u64,
    /// The frame to reach.
    target: u64,
    /// Modulation for the frames simulated, stepped along with them.
    modulation: ModulationState,
}

/// A layer's latest good draw.
#[derive(Clone, Debug)]
pub struct Drawn {
    pub list: Arc<DrawList>,
    /// Its frame, and which fresh start of the script it belongs to.
    pub id: DrawId,
}

struct ScriptLayer {
    worker: Option<Worker>,
    seed: u64,
    path: String,
    /// The version last sent to the worker, and the folder it was sent
    /// with.
    sent: Option<(Arc<str>, Option<PathBuf>)>,
    /// The asset files the script loads, as the worker last reported.
    assets: BTreeSet<PathBuf>,
    view: ScriptView,
    /// The last frame updated; `None` when the next visible frame starts
    /// fresh, per the seek mode.
    last: Option<u64>,
    /// The seek mode for the next fresh start, instead of the layer's.
    start_as: Option<SeekMode>,
    resim: Option<Resim>,
    /// The last good draw, with its frame. Kept when the layer freezes, so
    /// its last good frame stays on screen.
    drawn: Option<Drawn>,
    /// Changes on every fresh start (see [`DrawId::epoch`]).
    epoch: u64,
    /// The inputs `drawn` was drawn with: a draw at the same frame with
    /// other inputs is a redraw (`features/script-runtime.md` → Live edits
    /// while paused).
    drawn_with: Option<FrameInputs>,
    /// The stored values of the `on_change = "restart"` params, as last
    /// seen: an edit of one starts the layer over.
    restart_values: Option<BTreeMap<String, ParamValue>>,
    /// State changed since `drawn`.
    dirty: bool,
}

impl ScriptLayer {
    fn new(layer: &Layer, path: &str) -> Self {
        Self {
            worker: None,
            seed: layer.seed,
            path: path.to_string(),
            sent: None,
            assets: BTreeSet::new(),
            view: ScriptView::default(),
            last: None,
            start_as: None,
            resim: None,
            drawn: None,
            epoch: 0,
            drawn_with: None,
            restart_values: None,
            dirty: true,
        }
    }

    /// Whether `update` and `draw` may run.
    fn runnable(&self) -> bool {
        self.worker.is_some()
            && self.view.info.is_some()
            && self.view.error.is_none()
            && !self.view.hung
    }

    fn push_log(&mut self, lines: Vec<String>) {
        self.view.log.extend(lines);
        while self.view.log.len() > LOG_LINES {
            self.view.log.pop_front();
        }
    }

    fn seek_mode(&self, layer: &Layer) -> SeekMode {
        match &layer.content {
            Content::Script(s) => match s.seek {
                SeekChoice::Reset => SeekMode::Reset,
                SeekChoice::Resimulate => SeekMode::Resimulate,
                SeekChoice::Script => self
                    .view
                    .info
                    .as_ref()
                    .map(|i| i.meta.seek)
                    .unwrap_or_default(),
            },
            _ => SeekMode::Reset,
        }
    }
}

/// Every script layer's runtime, by layer.
pub struct ScriptLayers {
    layers: BTreeMap<LayerId, ScriptLayer>,
    watchdog: Duration,
    options: Options,
    /// Bumped whenever anything a frame shows of a script may have changed.
    version: u64,
    /// The source of epochs and draw serials.
    serial: u64,
    /// The preview is playing: a restart param's edit is then always a
    /// reset, so playback never waits for a resimulation.
    playing: bool,
}

impl Default for ScriptLayers {
    fn default() -> Self {
        Self::new(PREVIEW_WATCHDOG, Options::default())
    }
}

/// The first frame at or after `t`.
fn first_frame(t: f64, fps: u32) -> u64 {
    frame_count(t, fps)
}

impl ScriptLayers {
    pub fn new(watchdog: Duration, options: Options) -> Self {
        Self {
            layers: BTreeMap::new(),
            watchdog,
            options,
            version: 0,
            serial: 0,
            playing: false,
        }
    }

    /// Whether the preview is playing (see [`ScriptLayers::playing`]).
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    /// Changes whenever a frame's script content may have.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn view(&self, id: LayerId) -> Option<&ScriptView> {
        self.layers.get(&id).map(|l| &l.view)
    }

    /// The draw list a layer shows, for tests and the vector renderer.
    pub fn drawn(&self, id: LayerId) -> Option<&Drawn> {
        self.layers.get(&id)?.drawn.as_ref()
    }

    /// Every layer's problem, as `layer name: problem`, in layer order.
    pub fn problems(&self, project: &Project) -> Vec<String> {
        project
            .layers
            .iter()
            .filter_map(|l| {
                let s = self.layers.get(&l.id)?;
                let problem = if s.view.missing {
                    Some("the script file couldn't be read".to_string())
                } else {
                    s.view.problem()
                }?;
                Some(format!("layer \"{}\": {problem}", l.name))
            })
            .collect()
    }

    /// Resimulation progress over every layer: frames done and total.
    pub fn resimulating(&self) -> Option<(u64, u64)> {
        let mut any = None;
        for l in self.layers.values() {
            if let Some((done, total)) = l.view.resimulating {
                let (d, t) = any.unwrap_or((0, 0));
                any = Some((d + done, t + total));
            }
        }
        any
    }

    /// Every asset file any layer's script loads.
    pub fn assets(&self) -> BTreeSet<PathBuf> {
        self.layers
            .values()
            .flat_map(|l| l.assets.iter().cloned())
            .collect()
    }

    /// Asset files changed on disk: drops them from the cache, and every
    /// layer that loads one reloads its script in place on the next sync,
    /// so its top-level loads read the new files
    /// (`features/script-drawing.md` → Text and images).
    pub fn assets_changed(&mut self, changed: &[PathBuf]) {
        if changed.is_empty() {
            return;
        }
        self.options.assets.forget(changed);
        for l in self.layers.values_mut() {
            if changed.iter().any(|p| l.assets.contains(p)) {
                l.sent = None;
            }
        }
    }

    /// Starts every layer fresh at its next visible frame, per its seek mode.
    pub fn reset(&mut self) {
        for l in self.layers.values_mut() {
            l.last = None;
            l.resim = None;
            l.start_as = None;
            l.view.resimulating = None;
            l.dirty = true;
        }
        self.version += 1;
    }

    /// Reset: starts a layer fresh at the current frame on the next step,
    /// whatever its seek mode.
    pub fn restart(&mut self, id: LayerId) {
        if let Some(l) = self.layers.get_mut(&id) {
            l.last = None;
            l.resim = None;
            l.view.resimulating = None;
            l.start_as = Some(SeekMode::Reset);
            l.dirty = true;
            self.version += 1;
        }
    }

    /// Cancels resimulation: those layers start fresh at the frame they
    /// were heading for, as in reset mode.
    pub fn cancel_resimulation(&mut self) {
        for l in self.layers.values_mut() {
            if l.resim.take().is_some() {
                l.last = None;
                l.start_as = Some(SeekMode::Reset);
                l.view.resimulating = None;
                l.dirty = true;
            }
        }
        self.version += 1;
    }

    /// Follows the project: starts and drops workers, and (re)loads every
    /// script whose text changed.
    fn sync(&mut self, scene: &Scene) {
        let project = scene.project;
        let before = self.layers.len();
        self.layers.retain(|id, _| {
            project
                .layer(*id)
                .is_some_and(|l| matches!(l.content, Content::Script(_)))
        });
        if self.layers.len() != before {
            self.version += 1;
        }
        let mut loading = Vec::new();
        for layer in &project.layers {
            let Content::Script(content) = &layer.content else {
                continue;
            };
            let s = self
                .layers
                .entry(layer.id)
                .or_insert_with(|| ScriptLayer::new(layer, &content.path));
            if s.seed != layer.seed || s.path != content.path {
                *s = ScriptLayer::new(layer, &content.path);
                self.version += 1;
            }
            let source = scene.media.script(&content.path);
            let missing = source.is_none();
            if s.view.missing != missing {
                s.view.missing = missing;
                self.version += 1;
            }
            let Some(source) = source else {
                continue;
            };
            let dir = scene.media.script_dir(&content.path);
            let changed = s.sent.as_ref().is_none_or(|(sent, sent_dir)| {
                (!Arc::ptr_eq(sent, &source) && **sent != *source) || *sent_dir != dir
            });
            if !changed {
                // Includes a hung layer: it waits for a new version.
                continue;
            }
            if s.worker.is_none() {
                // A first load, or a new version after a hang: a new thread.
                let label = layer.name.as_str();
                s.worker = Some(Worker::spawn(label, layer.seed, self.options.clone()));
                s.view = ScriptView {
                    log: std::mem::take(&mut s.view.log),
                    missing: false,
                    ..ScriptView::default()
                };
                s.last = None;
                s.resim = None;
                s.drawn = None;
                self.serial += 1;
                s.epoch = self.serial;
            }
            s.sent = Some((source.clone(), dir.clone()));
            let job = Job::Load {
                name: content.path.clone(),
                source: source.to_string(),
                dir,
            };
            if let Some(w) = &mut s.worker {
                w.submit(job);
                loading.push(layer.id);
            }
        }
        for id in loading {
            let s = self.layers.get_mut(&id).expect("just synced");
            let reply = s.worker.as_mut().map(|w| w.wait(self.watchdog));
            match reply {
                Some(Ok(Reply {
                    result,
                    log,
                    assets,
                })) => {
                    s.push_log(log);
                    if let Some(assets) = assets {
                        s.assets = assets;
                    }
                    match result {
                        Ok(Outcome::Loaded(info)) => {
                            s.view.info = Some(info);
                            s.view.load_error = None;
                            s.view.error = None;
                        }
                        Ok(_) => {}
                        Err(e) => s.view.load_error = Some(e),
                    }
                }
                Some(Err(_)) => hang(s),
                None => {}
            }
            s.dirty = true;
            self.version += 1;
        }
        self.restart_on_edits(project);
    }

    /// Starts a layer over when the stored value of one of its
    /// `on_change = "restart"` params changed: following its seek mode
    /// while paused, and as a reset while playing. Keyframes and modulation
    /// don't count, and neither does a param a new version just declared.
    fn restart_on_edits(&mut self, project: &Project) {
        for layer in &project.layers {
            let Content::Script(content) = &layer.content else {
                continue;
            };
            let Some(s) = self.layers.get_mut(&layer.id) else {
                continue;
            };
            let Some(info) = &s.view.info else {
                continue;
            };
            let values: BTreeMap<String, ParamValue> = info
                .params
                .iter()
                .filter(|d| d.on_change == OnChange::Restart)
                .map(|d| (d.name.clone(), d.value_for(content.params.get(&d.name))))
                .collect();
            let edited = s.restart_values.as_ref().is_some_and(|before| {
                values
                    .iter()
                    .any(|(name, v)| before.get(name).is_some_and(|b| b != v))
            });
            s.restart_values = Some(values);
            if edited {
                s.last = None;
                s.resim = None;
                s.view.resimulating = None;
                s.start_as = self.playing.then_some(SeekMode::Reset);
                s.dirty = true;
                self.version += 1;
            }
        }
    }

    /// Advances every visible script layer to frame `n`, following the seek
    /// modes after a reset. Frames already reached do nothing, so calling
    /// it again continues a resimulation or a Reset.
    pub fn step(&mut self, scene: &Scene, n: u64, modulation: &ModulationState) {
        self.sync(scene);
        let project = scene.project;
        let fps = project.output.fps.max(1);
        let t = frame_time(n, fps);
        let mut running = Vec::new();
        for layer in &project.layers {
            let Some(s) = self.layers.get_mut(&layer.id) else {
                continue;
            };
            // A keyed `enabled` only hides the layer: `update` keeps running.
            if !s.runnable() || !keyframes::runs(layer) || !layer.timing.is_visible(t, scene.end) {
                continue;
            }
            let first = first_frame(layer.timing.in_, fps).min(n);
            let job = match (&mut s.resim, s.last) {
                (Some(r), _) => {
                    r.target = r.target.max(n);
                    Some(resim_chunk(scene, layer, s.view.info.as_ref(), r, false))
                }
                (None, Some(last)) if last == n => None,
                (None, Some(last)) if last < n => Some(Job::Run {
                    restart: false,
                    init: None,
                    updates: vec![inputs(scene, layer, s.view.info.as_ref(), modulation, n)],
                }),
                _ => match s.start_as.take().unwrap_or_else(|| s.seek_mode(layer)) {
                    SeekMode::Reset => {
                        let i = inputs(scene, layer, s.view.info.as_ref(), modulation, n);
                        Some(Job::Run {
                            restart: true,
                            init: Some(Box::new(i.clone())),
                            updates: vec![i],
                        })
                    }
                    SeekMode::Resimulate => {
                        let mut r = Resim {
                            next: first,
                            first,
                            target: n,
                            modulation: ModulationState::default(),
                        };
                        let job = resim_chunk(scene, layer, s.view.info.as_ref(), &mut r, true);
                        s.resim = Some(r);
                        Some(job)
                    }
                },
            };
            if let Some(Job::Run { restart: true, .. }) = &job {
                self.serial += 1;
                s.epoch = self.serial;
            }
            if let (Some(job), Some(w)) = (job, &mut s.worker) {
                w.submit(job);
                running.push(layer.id);
            }
        }
        for id in running {
            let s = self.layers.get_mut(&id).expect("just stepped");
            let reply = s.worker.as_mut().map(|w| w.wait(self.watchdog));
            match reply {
                Some(Ok(Reply { result, log, .. })) => {
                    s.push_log(log);
                    match result {
                        Ok(_) => match &mut s.resim {
                            Some(r) if r.next <= r.target => {
                                s.view.resimulating =
                                    Some((r.next - r.first, r.target + 1 - r.first));
                            }
                            Some(r) => {
                                s.last = Some(r.target);
                                s.resim = None;
                                s.view.resimulating = None;
                            }
                            None => s.last = Some(n),
                        },
                        Err(e) => {
                            s.view.error = Some(e);
                            s.resim = None;
                            s.view.resimulating = None;
                        }
                    }
                }
                Some(Err(_)) => hang(s),
                None => {}
            }
            s.dirty = true;
            self.version += 1;
        }
    }

    /// Calls `draw()` on every visible script layer that reached frame `n`
    /// and changed since its last draw. Frozen layers keep their last good
    /// draw.
    pub fn draw(&mut self, scene: &Scene, n: u64, modulation: &ModulationState) {
        self.sync(scene);
        let project = scene.project;
        let t = frame_time(n, project.output.fps.max(1));
        let mut drawing = Vec::new();
        for layer in &project.layers {
            let Some(s) = self.layers.get_mut(&layer.id) else {
                continue;
            };
            let visible =
                keyframes::enabled_at(layer, project, n) && layer.timing.is_visible(t, scene.end);
            let current = s.last == Some(n) && s.resim.is_none();
            if !(s.runnable() && visible && current) {
                continue;
            }
            let i = inputs(scene, layer, s.view.info.as_ref(), modulation, n);
            let stale = s.dirty
                || s.drawn.as_ref().is_none_or(|d| d.id.frame != n)
                || s.drawn_with
                    .as_ref()
                    .is_none_or(|w| !same_draw_inputs(w, &i));
            if !stale {
                continue;
            }
            if let Some(w) = &mut s.worker {
                w.submit(Job::Draw(Box::new(i.clone())));
                drawing.push((layer.id, i));
            }
        }
        for (id, i) in drawing {
            let s = self.layers.get_mut(&id).expect("just drawn");
            let reply = s.worker.as_mut().map(|w| w.wait(self.watchdog));
            match reply {
                Some(Ok(Reply { result, log, .. })) => {
                    s.push_log(log);
                    match result {
                        Ok(Outcome::Drew(list)) => {
                            self.serial += 1;
                            let id = DrawId {
                                epoch: s.epoch,
                                frame: n,
                                serial: self.serial,
                            };
                            s.drawn = Some(Drawn {
                                list: Arc::new(list),
                                id,
                            });
                            s.drawn_with = Some(i);
                        }
                        Ok(_) => {}
                        Err(e) => s.view.error = Some(e),
                    }
                }
                Some(Err(_)) => hang(s),
                None => {}
            }
            // Not a version change: this draw is what the frame shows.
            s.dirty = false;
        }
    }
}

/// Whether a draw with `b` would see what the draw with `a` saw: the same
/// frame, params, tempo and audio.
fn same_draw_inputs(a: &FrameInputs, b: &FrameInputs) -> bool {
    fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
    a.n == b.n
        && a.frame == b.frame
        && a.t == b.t
        && a.fps == b.fps
        && a.size == b.size
        && a.params == b.params
        && a.tempo == b.tempo
        && same(&a.audio.track, &b.audio.track)
        && same(&a.audio.decoded, &b.audio.decoded)
}

/// Marks a layer hung and abandons its worker.
fn hang(s: &mut ScriptLayer) {
    s.view.hung = true;
    s.view.resimulating = None;
    s.resim = None;
    // Abandoned; a new version gets a fresh worker.
    s.worker = None;
}

/// The next resimulation chunk: from `r.next`, at most [`RESIM_CHUNK`]
/// frames up to `r.target`. The first chunk starts fresh with `init()` at
/// the layer's first frame.
fn resim_chunk(
    scene: &Scene,
    layer: &Layer,
    info: Option<&Info>,
    r: &mut Resim,
    start: bool,
) -> Job {
    let end = r.target.min(r.next + RESIM_CHUNK - 1);
    let mut updates = Vec::new();
    let mut init = None;
    for f in r.next..=end {
        r.modulation.step(scene.project, scene.audio, f);
        let i = inputs(scene, layer, info, &r.modulation, f);
        if start && f == r.first {
            init = Some(Box::new(i.clone()));
        }
        updates.push(i);
    }
    r.next = end + 1;
    Job::Run {
        restart: start,
        init,
        updates,
    }
}

/// The parameters a script sees at frame `n`: stored values or the
/// declared defaults, or keyed values, plus modulation within the declared
/// range.
pub fn param_values(
    project: &Project,
    audio: &AudioData,
    layer: &Layer,
    info: &Info,
    modulation: &ModulationState,
    n: u64,
) -> BTreeMap<String, ParamValue> {
    let Content::Script(content) = &layer.content else {
        return BTreeMap::new();
    };
    declared_values(
        project,
        audio,
        layer,
        &info.params,
        &content.params,
        modulation,
        n,
    )
}

/// Declared params' values at frame `n`, for a script or a filter layer:
/// the stored values or the defaults, or keyed values, plus modulation
/// within the declared range.
pub fn declared_values(
    project: &Project,
    audio: &AudioData,
    layer: &Layer,
    decls: &[ParamDecl],
    stored: &BTreeMap<String, serde_json::Value>,
    modulation: &ModulationState,
    n: u64,
) -> BTreeMap<String, ParamValue> {
    let mut values = resolve(decls, stored);
    for decl in decls {
        let path = format!("content.params.{}", decl.name);
        if let Some(v) = keyed_param(project, layer, decl, &path, n) {
            values.insert(decl.name.clone(), v);
        }
        let ParamKind::Number {
            min, max, integer, ..
        } = decl.kind
        else {
            continue;
        };
        let (Some(m), Some(ParamValue::Number(base))) =
            (layer.modulation.get(&path), values.get(&decl.name))
        else {
            continue;
        };
        let shaped = modulation.shaped(layer, &path, m, project, audio, n);
        let m = keyed(layer, &path, m, project, n);
        let v = apply(&m, &Param::script(min, max, integer), *base, shaped);
        values.insert(decl.name.clone(), ParamValue::Number(v));
    }
    values
}

/// A script parameter's keyed value at frame `n`, within its declared
/// range. `None` when it isn't keyed, or its keys don't match the type the
/// script declares: they're kept and come back with the param.
pub fn keyed_param(
    project: &Project,
    layer: &Layer,
    decl: &ParamDecl,
    path: &str,
    n: u64,
) -> Option<ParamValue> {
    if layer.keyframes.is_empty() {
        return None;
    }
    let value = keyframes::value_at(layer.keyframes.get(path)?, project, n)?;
    match (&decl.kind, value) {
        (
            &ParamKind::Number {
                min, max, integer, ..
            },
            KeyValue::Number(v),
        ) => Some(ParamValue::Number(
            Param::script(min, max, integer).clamp(v),
        )),
        (ParamKind::Color { .. }, KeyValue::Color(c)) => Some(ParamValue::Text(c)),
        (ParamKind::Bool { .. }, KeyValue::Bool(b)) => Some(ParamValue::Bool(b)),
        _ => None,
    }
}

/// A layer's declared params (a script's, a filter's or a shader's) and the
/// values stored for them.
#[derive(Clone, Copy)]
pub struct Declared<'a> {
    pub params: &'a [ParamDecl],
    pub stored: &'a BTreeMap<String, serde_json::Value>,
}

/// A modulated declared parameter's reading at frame `n`, for the
/// inspector's meter, for any layer that declares params; `None` unless
/// `path` is a declared number param with a modulator.
pub fn declared_reading(
    project: &Project,
    audio: &dyn AudioFeatures,
    layer: &Layer,
    declared: Declared,
    modulation: &ModulationState,
    path: &str,
    n: u64,
) -> Option<Reading> {
    let m = layer.modulation.get(path)?;
    let name = path.strip_prefix("content.params.")?;
    let decl = declared.params.iter().find(|d| d.name == name)?;
    let ParamKind::Number {
        min, max, integer, ..
    } = decl.kind
    else {
        return None;
    };
    let keyed_base = keyed_param(project, layer, decl, path, n);
    let ParamValue::Number(base) =
        keyed_base.unwrap_or_else(|| decl.value_for(declared.stored.get(name)))
    else {
        return None;
    };
    let shaped = modulation.shaped(layer, path, m, project, audio, n);
    let m = keyed(layer, path, m, project, n);
    Some(Reading {
        shaped,
        value: apply(&m, &Param::script(min, max, integer), base, shaped),
    })
}

/// `W` and `H`: the script's buffer in pixels, in both modes:
/// `meta.resolution`, or the project's output size
/// (`features/script-drawing.md` → The buffer).
pub fn canvas_size(project: &Project, info: Option<&Info>) -> [f64; 2] {
    let [w, h] = buffer_size(project, info);
    [f64::from(w), f64::from(h)]
}

/// The buffer size in pixels: `meta.resolution`, or the output size.
pub fn buffer_size(project: &Project, info: Option<&Info>) -> [u32; 2] {
    info.and_then(|i| i.meta.resolution)
        .unwrap_or([project.output.width.max(1), project.output.height.max(1)])
}

/// Everything a lifecycle call sees at frame `n`.
fn inputs(
    scene: &Scene,
    layer: &Layer,
    info: Option<&Info>,
    modulation: &ModulationState,
    n: u64,
) -> FrameInputs {
    let project = scene.project;
    let fps = project.output.fps.max(1);
    let t = frame_time(n, fps);
    let audio_t = project.audio_time(t);
    let tempo = &project.tempo;
    FrameInputs {
        n,
        frame: n.saturating_sub(first_frame(layer.timing.in_, fps)),
        t: t - layer.timing.in_,
        fps,
        size: canvas_size(project, info),
        params: info
            .map(|i| param_values(project, scene.audio, layer, i, modulation, n))
            .unwrap_or_default(),
        tempo: TempoInputs {
            bpm: tempo.bpm,
            beat: tempo.beat_at(audio_t),
            bar: tempo.bar_at(audio_t),
            beat_phase: tempo.beat_phase(audio_t),
            bar_phase: tempo.bar_phase(audio_t),
        },
        audio: scene.audio.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::modulation::{Lfo, Modulator, Source};
    use mvs_core::project::{FilterContent, ShaderContent};
    use serde_json::json;

    /// Filters and shader layers get the inspector's reading of a
    /// modulated param, as scripts do: from their own declarations.
    #[test]
    fn declared_params_of_any_layer_have_readings() {
        let def = crate::filter::user::load(
            "/* mvs-filter\n[[params]]\nname = \"gain\"\ntype = \"number\"\nmin = 0.0\nmax = 10.0\ndefault = 1.0\n*/\nfn pixel(uv: vec2f) -> vec4f { return vec4f(params.gain); }\n",
            "gain",
        )
        .unwrap();
        let stored = BTreeMap::from([("gain".to_string(), json!(2.0))]);
        let contents = [
            Content::Shader(ShaderContent {
                source: "gain.wgsl".into(),
                params: stored.clone(),
            }),
            Content::Filter(FilterContent {
                source: "gain.wgsl".into(),
                params: stored.clone(),
                ..FilterContent::default()
            }),
        ];
        let project = Project::default();
        let audio = AudioData::silent();
        let path = "content.params.gain";
        for content in contents {
            let mut layer = Layer::new(LayerId(1), "l", 1, content);
            let lfo = Source::Lfo(Lfo::default());
            layer
                .modulation
                .insert(path.into(), Modulator::new(lfo, 3.0));
            let declared = Declared {
                params: &def.params,
                stored: &stored,
            };
            let state = ModulationState::default();
            let r = declared_reading(&project, &audio, &layer, declared, &state, path, 7)
                .expect("a reading");
            let m = &layer.modulation[path];
            let want = apply(m, &Param::script(0.0, 10.0, false), 2.0, r.shaped);
            assert_eq!(r.value, want, "from the stored 2.0, not the default");
            let other = "content.params.nope";
            assert!(
                declared_reading(&project, &audio, &layer, declared, &state, other, 7).is_none()
            );
        }
    }
}
