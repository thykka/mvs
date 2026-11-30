//! The project model (`features/project-model.md`): plain data that every
//! other feature reads, saved as `.mvs.json`.
//!
//! The project changes only through [`Project::apply`] (see [`command`]), and
//! the app holds it in a [`history::Document`] for undo and redo.

pub mod command;
pub mod file;
pub mod history;
mod text;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::modulation::{Key, Modulator};
use crate::tempo::Tempo;
use crate::time::Timing;

pub use command::{Command, CommandError};
pub use file::{LoadError, Loaded, Warning};
pub use history::Document;
pub use text::{
    DEFAULT_FAMILY, FontRef, MAX_EFFECT_SIZE, MAX_TEXT_SIZE, Outline, Shadow, TextAlign,
    TextAnchor, TextContent,
};

/// Per-project layer ID. Never reused: see [`Project::alloc_layer_id`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LayerId(pub u64);

impl std::fmt::Display for LayerId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub output: Output,
    /// `None` until an audio file is chosen.
    pub audio: Option<AudioRef>,
    pub padding: Padding,
    pub tempo: Tempo,
    pub analysis: Analysis,
    pub export: ExportSettings,
    /// The next ID [`Project::alloc_layer_id`] hands out. Saved, so IDs stay
    /// unique across save and load. Not changed by commands, so undo never
    /// hands an ID out twice.
    pub next_layer_id: u64,
    /// Bottom to top.
    pub layers: Vec<Layer>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            output: Output::default(),
            audio: None,
            padding: Padding::default(),
            tempo: Tempo::default(),
            analysis: Analysis::default(),
            export: ExportSettings::default(),
            next_layer_id: 1,
            layers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Output {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Composite in linear light (on) or classic sRGB blending (off).
    pub linear_blending: bool,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 30,
            linear_blending: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioRef {
    /// Media path: relative to the project folder, with `/` (see [`crate::media_path`]).
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Padding {
    pub head: f64,
    pub tail: f64,
}

/// Band split frequencies for the bass, mid and treble features (`audio.md`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Analysis {
    pub bass_mid_hz: f64,
    pub mid_treble_hz: f64,
}

impl Default for Analysis {
    fn default() -> Self {
        Self {
            bass_mid_hz: 250.0,
            mid_treble_hz: 4000.0,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    pub encoder: Encoder,
    pub quality: Quality,
}

/// Export quality: a constant-quality target, so simple content (a still
/// image) stays small and busy content gets the bits it needs, up to a cap
/// (`features/export.md`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    Standard,
    #[default]
    High,
    Maximum,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoder {
    /// H.264 on the GPU.
    #[default]
    Nvenc,
    /// H.264 on the CPU: slower, a little better at the same quality setting.
    X264,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    #[serde(default)]
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Chosen randomly when the layer is created, then stored. All of the
    /// layer's randomness derives from it.
    #[serde(default)]
    pub seed: u64,
    #[serde(default)]
    pub timing: Timing,
    #[serde(default)]
    pub compositing: Compositing,
    /// Parameter path (`compositing.opacity`, `content.params.count`) → modulator.
    #[serde(default)]
    pub modulation: BTreeMap<String, Modulator>,
    /// Parameter path → keys sorted by beat (`features/keyframes.md`).
    /// Modulator amounts use `modulation.<path>.amount`.
    #[serde(default)]
    pub keyframes: BTreeMap<String, Vec<Key>>,
    pub content: Content,
}

fn yes() -> bool {
    true
}

impl Layer {
    /// A new layer covering the whole track, with default compositing.
    pub fn new(id: LayerId, name: impl Into<String>, seed: u64, content: Content) -> Self {
        Self {
            id,
            name: name.into(),
            enabled: true,
            seed,
            timing: Timing::default(),
            compositing: Compositing::default(),
            modulation: BTreeMap::new(),
            keyframes: BTreeMap::new(),
            content,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let id = self.id;
        let t = &self.timing;
        let finite = [t.in_, t.fade_in, t.fade_out, t.out.unwrap_or(0.0)];
        if finite.iter().any(|v| !v.is_finite()) {
            return Err(format!("layer {id}: timing values must be finite numbers"));
        }
        if t.in_ < 0.0 || t.fade_in < 0.0 || t.fade_out < 0.0 {
            return Err(format!("layer {id}: timing values can't be negative"));
        }
        if t.out.is_some_and(|out| out < t.in_) {
            return Err(format!("layer {id}: timing.out is before timing.in"));
        }
        let c = &self.compositing;
        let tr = &c.transform;
        let values = [
            c.opacity,
            tr.x,
            tr.y,
            tr.scale_x,
            tr.scale_y,
            tr.rotation,
            tr.anchor_x,
            tr.anchor_y,
        ];
        if values.iter().any(|v| !v.is_finite()) {
            return Err(format!(
                "layer {id}: compositing values must be finite numbers"
            ));
        }
        match &self.content {
            Content::Image(img) if !(img.blur.is_finite() && img.dim.is_finite()) => {
                return Err(format!("layer {id}: content values must be finite numbers"));
            }
            Content::Video(v) => {
                if ![v.blur, v.dim, v.source_in].iter().all(|x| x.is_finite()) {
                    return Err(format!("layer {id}: content values must be finite numbers"));
                }
                if v.source_in < 0.0 {
                    return Err(format!("layer {id}: content.source_in can't be negative"));
                }
                if t.out.is_none() {
                    return Err(format!("layer {id}: a video layer needs a timing.out"));
                }
            }
            Content::Text(text) => text.validate().map_err(|e| format!("layer {id}: {e}"))?,
            Content::Filter(f) if !f.filter.is_empty() && f.is_user() => {
                return Err(format!(
                    "layer {id}: a filter has a built-in's id or a source file, not both"
                ));
            }
            Content::Filter(_) | Content::Shader(_) | Content::Script(_) | Content::Image(_) => {}
        }
        for (path, m) in &self.modulation {
            self.validate_modulator(path, m)?;
        }
        for (path, keys) in &self.keyframes {
            crate::modulation::keyframes::validate(self, path, keys)
                .map_err(|e| format!("layer {id}: keyframes: {e}"))?;
        }
        Ok(())
    }

    /// Checks that `path` is a modulatable parameter of this layer and that
    /// `m`'s values make sense.
    pub fn validate_modulator(&self, path: &str, m: &Modulator) -> Result<(), String> {
        let id = self.id;
        use crate::modulation::params;
        if params::find(&self.content, path).is_none()
            && params::script_param(&self.content, path).is_none()
        {
            return Err(format!("layer {id}: {path} can't be modulated"));
        }
        m.validate()
            .map_err(|e| format!("layer {id}: modulation of {path}: {e}"))
    }

    /// Media paths this layer references.
    pub fn media_paths(&self) -> Vec<&str> {
        match &self.content {
            Content::Image(img) => vec![img.path.as_str()],
            Content::Text(text) => match &text.font {
                FontRef::File(path) => vec![path.as_str()],
                FontRef::Family(_) => Vec::new(),
            },
            Content::Script(s) => vec![s.path.as_str()],
            Content::Video(v) => vec![v.path.as_str()],
            Content::Filter(_) | Content::Shader(_) => {
                self.content.user_shader().into_iter().collect()
            }
        }
    }

    fn media_paths_mut(&mut self) -> Vec<&mut String> {
        match &mut self.content {
            Content::Image(img) => vec![&mut img.path],
            Content::Text(text) => match &mut text.font {
                FontRef::File(path) => vec![path],
                FontRef::Family(_) => Vec::new(),
            },
            Content::Script(s) => vec![&mut s.path],
            Content::Video(v) => vec![&mut v.path],
            c @ (Content::Filter(_) | Content::Shader(_)) => {
                c.user_shader_mut().into_iter().collect()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Compositing {
    pub opacity: f64,
    pub blend: BlendMode,
    /// Cut off content transformed past the canvas edge (`compositor.md`).
    pub clip: bool,
    pub transform: Transform,
}

impl Default for Compositing {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            blend: BlendMode::Normal,
            clip: true,
            transform: Transform::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Add,
    Screen,
    Multiply,
    /// `|s − d|` where both are opaque; for edge and motion detection effects.
    Difference,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transform {
    pub x: f64,
    pub y: f64,
    pub scale_x: f64,
    /// Ignored while `scale_linked` is on: Y then follows X.
    pub scale_y: f64,
    /// Scale Y follows scale X, so the layer keeps its aspect ratio. Commands
    /// that change the link also set `scale_y` to `scale_x`, so turning it
    /// off doesn't make the layer jump.
    pub scale_linked: bool,
    /// Degrees.
    pub rotation: f64,
    pub anchor_x: f64,
    pub anchor_y: f64,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            scale_linked: true,
            rotation: 0.0,
            anchor_x: 0.5,
            anchor_y: 0.5,
        }
    }
}

impl Transform {
    /// The scale that applies on each axis: `[x, y]`.
    pub fn scale(&self) -> [f64; 2] {
        let y = if self.scale_linked {
            self.scale_x
        } else {
            self.scale_y
        };
        [self.scale_x, y]
    }

    /// Sets a uniform scale on both axes.
    pub fn set_scale(&mut self, scale: f64) {
        self.scale_x = scale;
        self.scale_y = scale;
    }
}

/// What a layer draws. More types are added as new variants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Content {
    Image(ImageContent),
    Text(TextContent),
    Script(ScriptContent),
    Video(VideoContent),
    /// A filter layer (`features/filter-layers.md`).
    Filter(FilterContent),
    /// A user shader drawing a layer of its own (`features/filter-layers.md`
    /// → User shaders).
    Shader(ShaderContent),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageContent {
    pub path: String,
    pub fit: Fit,
    /// Blur radius in units, for `blur_extend`.
    pub blur: f64,
    /// Darkening of the blurred copy, for `blur_extend`.
    pub dim: f64,
}

impl Default for ImageContent {
    fn default() -> Self {
        Self {
            path: String::new(),
            fit: Fit::Contain,
            blur: 40.0,
            dim: 0.6,
        }
    }
}

/// A video clip (`features/video-layer.md`). Its `timing.out` is never
/// `None`: see [`crate::video`] for the source time math and clamping.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoContent {
    pub path: String,
    /// The source time, in seconds from the first frame, shown at the
    /// layer's `timing.in`.
    pub source_in: f64,
    pub fit: Fit,
    /// As [`ImageContent::blur`].
    pub blur: f64,
    /// As [`ImageContent::dim`].
    pub dim: f64,
}

impl Default for VideoContent {
    fn default() -> Self {
        Self {
            path: String::new(),
            source_in: 0.0,
            fit: Fit::Cover,
            blur: 40.0,
            dim: 0.6,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Contain,
    Cover,
    Stretch,
    BlurExtend,
    MirrorExtend,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptContent {
    /// The project's own copy of the script.
    pub path: String,
    /// Values set for the script's declared `params`. A missing entry uses the
    /// script's default.
    pub params: BTreeMap<String, Value>,
    /// What a seek does to the script's state.
    pub seek: SeekChoice,
}

/// A script layer's seek mode (`features/script-runtime.md` → Seek modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeekChoice {
    /// Whatever the script declares in `meta.seek` (reset when it doesn't).
    #[default]
    Script,
    Reset,
    Resimulate,
}

/// A filter layer's content: which filter, what it takes as input, and the
/// values set for the filter's declared params (`features/filter-layers.md`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterContent {
    /// The filter definition's id, such as `color_adjust`. An id the build
    /// doesn't know passes its input through. Empty for a user shader.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub filter: String,
    /// A user shader file, project-relative like a script's path. Empty for
    /// a built-in. A filter has `filter` or `source`, never both.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub scope: FilterScope,
    /// As [`ScriptContent::params`]: a missing entry uses the filter's
    /// default.
    pub params: BTreeMap<String, Value>,
}

impl Content {
    /// The values stored for the params this content declares (a script's,
    /// a filter's or a shader's), by name; `None` for content without
    /// declared params. Code that treats declared params alike goes
    /// through this, so a new content type with params is handled
    /// everywhere at once.
    pub fn declared_params(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Content::Script(s) => Some(&s.params),
            Content::Filter(f) => Some(&f.params),
            Content::Shader(s) => Some(&s.params),
            Content::Image(_) | Content::Text(_) | Content::Video(_) => None,
        }
    }

    /// The user shader file a layer runs, by stored path: a user filter's
    /// or a shader layer's. `None` for a built-in filter, a shader layer
    /// with no file, and other content. The one answer to "is this a user
    /// shader?"; [`Content::user_shader_mut`] must agree with it.
    pub fn user_shader(&self) -> Option<&str> {
        match self {
            Content::Filter(f) if f.is_user() => Some(&f.source),
            Content::Shader(s) if !s.source.is_empty() => Some(&s.source),
            Content::Filter(_)
            | Content::Shader(_)
            | Content::Script(_)
            | Content::Image(_)
            | Content::Text(_)
            | Content::Video(_) => None,
        }
    }

    /// As [`Content::user_shader`], for rewriting the path.
    pub fn user_shader_mut(&mut self) -> Option<&mut String> {
        match self {
            Content::Filter(f) if f.is_user() => Some(&mut f.source),
            Content::Shader(s) if !s.source.is_empty() => Some(&mut s.source),
            Content::Filter(_)
            | Content::Shader(_)
            | Content::Script(_)
            | Content::Image(_)
            | Content::Text(_)
            | Content::Video(_) => None,
        }
    }

    /// The param path of the file Replace… changes: `content.path` for
    /// images, scripts and videos, `content.source` for filters and shader
    /// layers. `None` for text and built-in filters, which have no file.
    pub fn file_param(&self) -> Option<&'static str> {
        match self {
            Content::Image(_) | Content::Script(_) | Content::Video(_) => Some("content.path"),
            Content::Filter(f) if !f.is_user() => None,
            Content::Filter(_) | Content::Shader(_) => Some("content.source"),
            Content::Text(_) => None,
        }
    }
}

impl FilterContent {
    /// Whether this filter is a user shader file rather than a built-in.
    pub fn is_user(&self) -> bool {
        !self.source.is_empty()
    }
}

/// A shader layer's content: a user shader file that draws the layer, with
/// the values set for its declared params.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShaderContent {
    /// The shader file, project-relative like a script's path.
    pub source: String,
    /// As [`ScriptContent::params`].
    pub params: BTreeMap<String, Value>,
}

/// What a filter layer takes as its input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterScope {
    /// Everything composited below it so far. Its output replaces that.
    #[default]
    Below,
    /// The output of the layer directly below, which isn't composited on
    /// its own: the filter's output takes its place.
    Layer,
}

impl Project {
    /// Hands out a fresh layer ID. Not a command and not undoable, which is
    /// what keeps IDs from being reused.
    pub fn alloc_layer_id(&mut self) -> LayerId {
        let id = LayerId(self.next_layer_id);
        self.next_layer_id += 1;
        id
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_index(&self, id: LayerId) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    /// `padding.head + audio_len + padding.tail`. `audio_len` comes from the
    /// decoded audio; the project doesn't store it.
    pub fn duration(&self, audio_len: f64) -> f64 {
        self.padding.head + audio_len + self.padding.tail
    }

    /// Sets `padding.head` to `head` and keeps every layer on the song: one
    /// command that moves each layer's timing ([`Timing::follow_song`]) by
    /// the change, and a video's `source_in` by what that cut from its
    /// start. Built from the project before a drag, so a drag that passes 0
    /// and comes back doesn't lose what it cut.
    pub fn head_padding_change(&self, head: f64) -> Command {
        let delta = head - self.padding.head;
        let mut cmds = vec![Command::SetProjectSetting {
            path: "padding.head".into(),
            value: head.into(),
        }];
        for layer in &self.layers {
            let (timing, cut) = layer.timing.follow_song(delta);
            // Every layer, changed or not, so each step of a drag has the
            // same shape and the history coalesces them.
            if let Content::Video(v) = &layer.content {
                cmds.push(Command::SetParam {
                    layer: layer.id,
                    path: "content.source_in".into(),
                    value: (v.source_in + cut).into(),
                });
            }
            cmds.push(Command::SetTiming {
                id: layer.id,
                timing,
            });
        }
        Command::Batch(cmds)
    }

    /// Audio time at project time `t`.
    pub fn audio_time(&self, t: f64) -> f64 {
        t - self.padding.head
    }

    /// Fractional beat at project time `t`.
    pub fn beat_at(&self, t: f64) -> f64 {
        self.tempo.beat_at(self.audio_time(t))
    }

    /// Fractional bar at project time `t`.
    pub fn bar_at(&self, t: f64) -> f64 {
        self.tempo.bar_at(self.audio_time(t))
    }

    /// Project time of a beat.
    pub fn time_at_beat(&self, beat: f64) -> f64 {
        self.tempo.time_at_beat(beat) + self.padding.head
    }

    /// Every media path with the layer that uses it (`None` for the audio).
    pub fn media_paths(&self) -> Vec<(Option<LayerId>, &str)> {
        let audio = self.audio.iter().map(|a| (None, a.path.as_str()));
        let layers = self
            .layers
            .iter()
            .flat_map(|l| l.media_paths().into_iter().map(|p| (Some(l.id), p)));
        audio.chain(layers).collect()
    }

    /// A copy with every media path moved from one project folder to another
    /// (see [`crate::media_path::rebase`]). Saving uses it with
    /// `from_dir == to_dir` to make absolute paths relative.
    pub fn with_media_rebased(&self, from_dir: &str, to_dir: &str) -> Project {
        let mut p = self.clone();
        let rebase = |path: &mut String| {
            if !path.is_empty() {
                *path = crate::media_path::rebase(path, from_dir, to_dir);
            }
        };
        if let Some(a) = &mut p.audio {
            rebase(&mut a.path);
        }
        for layer in &mut p.layers {
            for path in layer.media_paths_mut() {
                rebase(path);
            }
        }
        p
    }

    /// Checks the invariants that loading and commands rely on.
    pub fn validate(&self) -> Result<(), String> {
        let o = &self.output;
        if !(1..=16384).contains(&o.width) || !(1..=16384).contains(&o.height) {
            return Err(format!(
                "output size {}×{} is out of range",
                o.width, o.height
            ));
        }
        if !(1..=240).contains(&o.fps) {
            return Err(format!("output.fps {} is out of range", o.fps));
        }
        let p = &self.padding;
        if !(p.head.is_finite() && p.tail.is_finite() && p.head >= 0.0 && p.tail >= 0.0) {
            return Err("padding must be zero or more seconds".into());
        }
        self.tempo.validate()?;
        let a = &self.analysis;
        // They may cross: the user decides (`features/project-settings.md`).
        let hz = |v: f64| v > 0.0 && v.is_finite();
        if !(hz(a.bass_mid_hz) && hz(a.mid_treble_hz)) {
            return Err("analysis: the crossovers must be positive frequencies".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        for layer in &self.layers {
            if !ids.insert(layer.id) {
                return Err(format!("layer ID {} is used twice", layer.id));
            }
            if layer.id.0 >= self.next_layer_id {
                return Err(format!(
                    "layer ID {} isn't below next_layer_id {}",
                    layer.id, self.next_layer_id
                ));
            }
            layer.validate()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A user filter and a shader layer with a file are user shaders; a
    /// built-in and a shader layer with no file aren't. Replace… on either
    /// shader kind writes `content.source`, with or without a file.
    #[test]
    fn user_shaders_and_their_file_param() {
        let user = Content::Filter(FilterContent {
            source: "fx/a.wgsl".into(),
            ..FilterContent::default()
        });
        let builtin = Content::Filter(FilterContent {
            filter: "blur".into(),
            ..FilterContent::default()
        });
        let shader = Content::Shader(ShaderContent {
            source: "fx/b.wgsl".into(),
            ..ShaderContent::default()
        });
        let empty = Content::Shader(ShaderContent::default());
        assert_eq!(user.user_shader(), Some("fx/a.wgsl"));
        assert_eq!(builtin.user_shader(), None);
        assert_eq!(shader.user_shader(), Some("fx/b.wgsl"));
        assert_eq!(empty.user_shader(), None);
        assert_eq!(user.file_param(), Some("content.source"));
        assert_eq!(builtin.file_param(), None);
        assert_eq!(empty.file_param(), Some("content.source"));
        let mut layer = Layer::new(LayerId(1), "s", 1, empty);
        assert!(layer.media_paths().is_empty());
        assert!(layer.media_paths_mut().is_empty());
        layer.content = shader;
        assert_eq!(layer.media_paths(), vec!["fx/b.wgsl"]);
    }

    #[test]
    fn ids_are_never_reused() {
        let mut p = Project::default();
        let a = p.alloc_layer_id();
        let b = p.alloc_layer_id();
        assert_ne!(a, b);
        assert_eq!(p.next_layer_id, 3);
    }

    #[test]
    fn duration_and_beats_use_padding() {
        let p = Project {
            padding: Padding {
                head: 2.0,
                tail: 3.0,
            },
            ..Project::default()
        };
        assert_eq!(p.duration(60.0), 65.0);
        assert_eq!(p.audio_time(2.5), 0.5);
        assert_eq!(p.beat_at(2.0), 0.0, "beat 0 at the end of the head padding");
        assert_eq!(p.beat_at(3.0), 2.0);
        assert_eq!(p.bar_at(4.0), 1.0);
        assert_eq!(p.time_at_beat(2.0), 3.0);
    }

    /// A project with head padding 2 and these layers' timings (a video
    /// layer when `source_in` is given).
    fn padded(layers: &[(f64, Option<f64>, Option<f64>)]) -> Project {
        let mut p = Project {
            padding: Padding {
                head: 2.0,
                tail: 0.0,
            },
            ..Project::default()
        };
        for &(in_, out, source_in) in layers {
            let id = p.alloc_layer_id();
            let content = match source_in {
                Some(source_in) => Content::Video(VideoContent {
                    source_in,
                    ..VideoContent::default()
                }),
                None => Content::Image(ImageContent::default()),
            };
            let mut layer = Layer::new(id, "l", 1, content);
            layer.timing.in_ = in_;
            layer.timing.out = out;
            p.layers.push(layer);
        }
        p
    }

    fn timings(p: &Project) -> Vec<(f64, Option<f64>)> {
        p.layers
            .iter()
            .map(|l| (l.timing.in_, l.timing.out))
            .collect()
    }

    #[test]
    fn head_padding_moves_layers_with_the_song() {
        let mut p = padded(&[
            (3.0, Some(5.0), None),
            (0.0, Some(4.0), None),
            (1.0, None, None),
        ]);
        let before = p.clone();
        let undo = p.apply(before.head_padding_change(3.5)).unwrap();
        assert_eq!(p.padding.head, 3.5);
        assert_eq!(
            timings(&p),
            vec![(4.5, Some(6.5)), (0.0, Some(5.5)), (2.5, None)],
            "shifted by 1.5; an in at 0 and a null out stay"
        );
        p.apply(undo).unwrap();
        assert_eq!(p, before, "one command undoes it all");
    }

    #[test]
    fn head_padding_stops_layers_at_zero() {
        let mut p = padded(&[(1.0, Some(3.0), None), (0.5, Some(1.0), None)]);
        p.apply(p.head_padding_change(0.0)).unwrap();
        assert_eq!(timings(&p), vec![(0.0, Some(1.0)), (0.0, Some(0.0))]);
    }

    #[test]
    fn head_padding_keeps_a_clipped_video_on_the_song() {
        let mut p = padded(&[(1.0, Some(5.0), Some(2.0))]);
        p.apply(p.head_padding_change(0.5)).unwrap();
        let layer = &p.layers[0];
        assert_eq!((layer.timing.in_, layer.timing.out), (0.0, Some(3.5)));
        let Content::Video(v) = &layer.content else {
            unreachable!()
        };
        assert_eq!(
            v.source_in, 2.5,
            "the half second cut from the start skips that much source"
        );
    }

    #[test]
    fn crossovers_may_cross() {
        let mut p = Project::default();
        p.analysis.bass_mid_hz = 5000.0;
        assert!(p.validate().is_ok());
        p.analysis.mid_treble_hz = 0.0;
        assert!(p.validate().is_err());
        p.analysis.mid_treble_hz = f64::INFINITY;
        assert!(p.validate().is_err());
    }

    #[test]
    fn validation_catches_duplicate_and_unallocated_ids() {
        let mut p = Project::default();
        let id = p.alloc_layer_id();
        let layer = Layer::new(id, "a", 1, Content::Image(ImageContent::default()));
        p.layers.push(layer.clone());
        assert!(p.validate().is_ok());
        p.layers.push(layer);
        assert!(p.validate().unwrap_err().contains("used twice"));
        p.layers.pop();
        p.next_layer_id = 1;
        assert!(p.validate().unwrap_err().contains("next_layer_id"));
    }

    #[test]
    fn validation_catches_bad_timing() {
        let mut p = Project::default();
        let id = p.alloc_layer_id();
        let mut layer = Layer::new(id, "a", 1, Content::Image(ImageContent::default()));
        layer.timing.in_ = 3.0;
        layer.timing.out = Some(2.0);
        p.layers.push(layer);
        assert!(p.validate().unwrap_err().contains("before"));
    }

    #[test]
    fn video_layers_need_an_out_and_a_valid_source_in() {
        let mut layer = Layer::new(LayerId(1), "v", 1, Content::Video(VideoContent::default()));
        assert!(layer.validate().unwrap_err().contains("needs a timing.out"));
        layer.timing.out = Some(4.0);
        assert!(layer.validate().is_ok());
        for (source_in, why) in [(-1.0, "negative"), (f64::NAN, "finite")] {
            let mut bad = layer.clone();
            bad.content = Content::Video(VideoContent {
                source_in,
                ..VideoContent::default()
            });
            assert!(bad.validate().unwrap_err().contains(why), "{source_in}");
        }
    }

    #[test]
    fn rebasing_media() {
        let mut p = Project {
            audio: Some(AudioRef {
                path: "/music/a.flac".into(),
            }),
            ..Project::default()
        };
        let id = p.alloc_layer_id();
        let img = ImageContent {
            path: "img/bg.png".into(),
            ..ImageContent::default()
        };
        p.layers.push(Layer::new(id, "bg", 1, Content::Image(img)));
        let moved = p.with_media_rebased("/proj", "/music");
        assert_eq!(
            moved.media_paths(),
            vec![(None, "a.flac"), (Some(id), "../proj/img/bg.png")]
        );
    }
}
