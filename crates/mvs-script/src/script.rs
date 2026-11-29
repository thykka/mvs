//! One script layer's Lua side (`features/script-runtime.md` → Lifecycle,
//! Hot reload, Errors): load and hot reload, the lifecycle calls with the
//! per-frame globals, and errors as `file:line: message` plus a traceback.
//!
//! [`Script`] is single-threaded; [`crate::worker`] runs one on its own
//! thread.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use mlua::{Function, Lua, Table, Value};
use mvs_audio::analysis::Analyzer;
use mvs_audio::data::AudioData;

use crate::decl::{self, Info, Mode, ParamValue};
use crate::draw::{self, DrawList, DrawShared, Phase};
use crate::pixel;
use crate::sandbox::{Options, ScriptRuntime};

/// The tempo at a frame, as scripts read it from `tempo`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TempoInputs {
    pub bpm: f64,
    /// Fractional beat since the first beat.
    pub beat: f64,
    /// Fractional bar.
    pub bar: f64,
    /// Position in the current beat, 0…1.
    pub beat_phase: f64,
    /// Position in the current bar, 0…1.
    pub bar_phase: f64,
}

/// Everything a lifecycle call sees of its frame.
#[derive(Clone, Debug, Default)]
pub struct FrameInputs {
    /// The project frame, which the audio is read at.
    pub n: u64,
    /// Frames since the layer's in point.
    pub frame: u64,
    /// Seconds since the layer's in point.
    pub t: f64,
    pub fps: u32,
    /// `W` and `H`.
    pub size: [f64; 2],
    /// Effective (modulated) parameter values.
    pub params: BTreeMap<String, ParamValue>,
    pub tempo: TempoInputs,
    pub audio: AudioData,
}

/// A script error: compile, runtime, or a bad declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptError {
    /// `file:line: message`, or just the message when there's no position.
    pub message: String,
    /// A short Lua stack traceback; may be empty.
    pub traceback: String,
}

impl ScriptError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            traceback: String::new(),
        }
    }

    /// Splits mlua's error text into the message and the traceback, and
    /// drops the noise mlua adds around errors raised in Rust callbacks.
    pub fn from_lua(e: &mlua::Error) -> Self {
        let text = match e {
            mlua::Error::CallbackError { traceback, cause } => {
                let mut cause: &mlua::Error = cause;
                while let mlua::Error::CallbackError { cause: inner, .. } = cause {
                    cause = inner;
                }
                let cause = Self::from_lua(cause).message;
                // The traceback's first line is where the callback was
                // called from; put the position before the message.
                let position = traceback
                    .lines()
                    .filter_map(|l| l.trim().split_once(": in ").map(|(pos, _)| pos))
                    .find(|p| p.contains(':') && !p.starts_with('['))
                    .map(str::to_string);
                let message = match position {
                    Some(p) => format!("{p}: {cause}"),
                    None => cause,
                };
                return Self {
                    message,
                    traceback: short_traceback(traceback),
                };
            }
            mlua::Error::RuntimeError(s) | mlua::Error::SyntaxError { message: s, .. } => s.clone(),
            other => other.to_string(),
        };
        match text.split_once("\nstack traceback:") {
            Some((message, tb)) => Self {
                message: message.to_string(),
                traceback: short_traceback(tb),
            },
            None => Self::new(text),
        }
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// The traceback lines worth showing: the script's own frames, at most a few.
fn short_traceback(tb: &str) -> String {
    let lines: Vec<&str> = tb
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("[C]") && !l.starts_with("stack traceback"))
        .filter(|l| !l.contains("__mlua") && !l.starts_with("[string") && !l.starts_with("[mvs]"))
        .take(6)
        .collect();
    lines.join("\n")
}

/// Shared between the state's Rust callbacks and [`Script`].
#[derive(Default)]
struct Shared {
    draw: Rc<DrawShared>,
    analyzer: RefCell<Option<Analyzer>>,
}

/// One script's Lua state and what it declared.
pub struct Script {
    seed: u64,
    options: Options,
    rt: Option<ScriptRuntime>,
    /// The last version that loaded: `(chunk name, source)`.
    good: Option<(String, String)>,
    info: Info,
    shared: Rc<Shared>,
    /// Printed by states replaced since the last [`Script::take_log`].
    log: Vec<String>,
    /// The asset files the last good version loaded.
    assets: BTreeSet<PathBuf>,
    /// The asset files a failed version tried to load, so saving a missing
    /// one reloads the script.
    tried: BTreeSet<PathBuf>,
    /// The frame `draw()` last ran at, since the last `update()` or
    /// `init()`: a draw at that frame again is a redraw.
    drawn: Option<u64>,
}

impl Script {
    /// A script with no code yet. `seed` is the layer's: `math.random`
    /// restarts from it on every [`Script::restart`].
    pub fn new(seed: u64, options: Options) -> Self {
        Self {
            seed,
            rt: None,
            good: None,
            info: Info::default(),
            shared: Rc::new(Shared {
                draw: Rc::new(DrawShared {
                    cache: options.assets.clone(),
                    ..DrawShared::default()
                }),
                analyzer: RefCell::default(),
            }),
            options,
            log: Vec::new(),
            assets: BTreeSet::new(),
            tried: BTreeSet::new(),
            drawn: None,
        }
    }

    /// Sets the script's folder, which `load_image` paths are relative to.
    /// Takes effect at the next load.
    pub fn set_dir(&mut self, dir: Option<&Path>) {
        *self.shared.draw.dir.borrow_mut() = dir.map(Path::to_path_buf);
    }

    /// The asset files the script loads: the running version's, plus any a
    /// failed newer version tried. The app watches them for hot reload.
    pub fn assets(&self) -> BTreeSet<PathBuf> {
        self.assets.union(&self.tried).cloned().collect()
    }

    /// Records what a chunk run loaded.
    fn loaded(&mut self, ok: bool) {
        let loaded = std::mem::take(&mut *self.shared.draw.loaded.borrow_mut());
        if ok {
            self.assets = loaded;
            self.tried.clear();
        } else {
            self.tried = loaded;
        }
    }

    /// What the last good version declared.
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// Whether a version has loaded.
    pub fn is_loaded(&self) -> bool {
        self.rt.is_some()
    }

    /// Loads `source`, or hot-reloads it into the running state: the chunk
    /// re-runs in the same state, replacing functions and keeping other
    /// state, without calling `init()`. On any error (compile, the chunk's
    /// top level, a bad declaration) the last good version keeps running.
    /// `name` is the file, shown in error messages.
    pub fn load(&mut self, name: &str, source: &str) -> Result<&Info, ScriptError> {
        let created = match self.rt {
            Some(_) => None,
            None => Some(self.fresh_state()?),
        };
        let rt = created
            .as_ref()
            .or(self.rt.as_ref())
            .expect("either running or just created");
        let info = run_chunk(rt, &self.shared, name, source);
        self.loaded(info.is_ok());
        let info = info?;
        if let Some(rt) = created {
            self.rt = Some(rt);
        }
        self.good = Some((name.to_string(), source.to_string()));
        self.set_info(info);
        Ok(&self.info)
    }

    /// Starts over from the last good version in a fresh state, so nothing
    /// from before survives (the seek modes and Reset use it). `init()` isn't
    /// called; that's the caller's next step.
    pub fn restart(&mut self) -> Result<(), ScriptError> {
        let (name, source) = self
            .good
            .clone()
            .ok_or_else(|| ScriptError::new("the script hasn't loaded"))?;
        let rt = self.fresh_state()?;
        let info = run_chunk(&rt, &self.shared, &name, &source);
        self.loaded(info.is_ok());
        if let Some(old) = self.rt.replace(rt) {
            self.log.extend(old.take_log());
        }
        self.set_info(info?);
        Ok(())
    }

    fn set_info(&mut self, info: Info) {
        let pixel = info.meta.mode == Mode::Pixel;
        self.shared.draw.pixel_mode.set(pixel);
        self.info = info;
    }

    pub fn init(&mut self, inputs: &FrameInputs) -> Result<(), ScriptError> {
        self.drawn = None;
        self.call(Phase::Init, "init", inputs, false)
    }

    pub fn update(&mut self, inputs: &FrameInputs) -> Result<(), ScriptError> {
        self.drawn = None;
        self.call(Phase::Update, "update", inputs, true)
    }

    pub fn draw(&mut self, inputs: &FrameInputs) -> Result<DrawList, ScriptError> {
        let draw = self.shared.draw.clone();
        let canvas = &draw.canvas;
        let meta = &self.info.meta;
        let pixel = meta.mode == Mode::Pixel;
        canvas.borrow_mut().begin(meta.origin, inputs.size, pixel);
        if pixel {
            let how = pixel::Begin {
                size: inputs.size.map(|v| v.round().max(1.0) as u32),
                palette: meta.palette,
                edges: meta.edges,
                origin: meta.origin,
                redraw: self.drawn == Some(inputs.n),
            };
            self.pixels(|lua, shared| pixel::begin(lua, shared, &how))?;
        }
        let result = self.call(Phase::Draw, "draw", inputs, false);
        self.drawn = Some(inputs.n);
        let mut list = canvas.borrow_mut().finish();
        if pixel {
            self.pixels(pixel::finish)?;
            list.pixels = draw.pixels.borrow().frame().map(Arc::new);
        }
        result.map(|()| list)
    }

    /// Runs a pixel API control call (`begin`, `finish`). If it fails, the
    /// state may hold a pointer to a buffer that's gone, so it's dropped:
    /// nothing runs in it again, and Reset or a new version starts fresh.
    fn pixels(
        &mut self,
        f: impl FnOnce(&Lua, &DrawShared) -> mlua::Result<()>,
    ) -> Result<(), ScriptError> {
        let rt = self
            .rt
            .as_ref()
            .ok_or_else(|| ScriptError::new("the script hasn't loaded"))?;
        let result = f(&rt.lua, &self.shared.draw);
        result.map_err(|e| {
            if let Some(old) = self.rt.take() {
                self.log.extend(old.take_log());
            }
            ScriptError::from_lua(&e)
        })
    }

    /// The lines printed since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        let mut log = std::mem::take(&mut self.log);
        if let Some(rt) = &self.rt {
            log.extend(rt.take_log());
        }
        log
    }

    /// A new state with the API installed. The pixel buffer starts clear.
    fn fresh_state(&self) -> Result<ScriptRuntime, ScriptError> {
        self.shared.draw.pixels.borrow_mut().clear();
        let rt = ScriptRuntime::with_options(self.seed, &self.options)
            .map_err(|e| ScriptError::from_lua(&e))?;
        install_api(&rt.lua, &self.shared).map_err(|e| ScriptError::from_lua(&e))?;
        Ok(rt)
    }

    fn call(
        &mut self,
        phase: Phase,
        name: &str,
        inputs: &FrameInputs,
        pass_dt: bool,
    ) -> Result<(), ScriptError> {
        let rt = self
            .rt
            .as_ref()
            .ok_or_else(|| ScriptError::new("the script hasn't loaded"))?;
        let lua = &rt.lua;
        set_frame_globals(lua, &self.shared, inputs).map_err(|e| ScriptError::from_lua(&e))?;
        let f = match lua.globals().get::<Value>(name) {
            Ok(Value::Function(f)) => f,
            Ok(Value::Nil) => return Ok(()),
            Ok(other) => {
                return Err(ScriptError::new(format!(
                    "{name} is a {}, expected a function",
                    other.type_name()
                )));
            }
            Err(e) => return Err(ScriptError::from_lua(&e)),
        };
        self.shared.draw.phase.set(phase);
        let dt = 1.0 / f64::from(inputs.fps.max(1));
        let result = if pass_dt {
            f.call::<()>(dt)
        } else {
            f.call::<()>(())
        };
        self.shared.draw.phase.set(Phase::Load);
        result.map_err(|e| ScriptError::from_lua(&e))
    }
}

fn run_chunk(
    rt: &ScriptRuntime,
    shared: &Shared,
    name: &str,
    source: &str,
) -> Result<Info, ScriptError> {
    let lua = &rt.lua;
    let chunk: Function = lua
        .load(source)
        .set_name(format!("@{name}"))
        .into_function()
        .map_err(|e| ScriptError::from_lua(&e))?;
    shared.draw.phase.set(Phase::Load);
    shared.draw.loaded.borrow_mut().clear();
    chunk
        .call::<()>(())
        .map_err(|e| ScriptError::from_lua(&e))?;
    decl::read(&lua.globals(), source).map_err(|e| ScriptError::new(format!("{name}: {e}")))
}

/// The functions every script can call.
fn install_api(lua: &Lua, shared: &Rc<Shared>) -> mlua::Result<()> {
    draw::install(lua, &shared.draw)?;
    crate::pixel::install(lua, &shared.draw)
}

/// Sets `t`, `frame`, `fps`, `dt`, `W`, `H`, `params`, `audio` and `tempo`.
fn set_frame_globals(lua: &Lua, shared: &Rc<Shared>, inputs: &FrameInputs) -> mlua::Result<()> {
    let g = lua.globals();
    let fps = inputs.fps.max(1);
    g.set("t", inputs.t)?;
    g.set("frame", inputs.frame)?;
    g.set("fps", fps)?;
    g.set("dt", 1.0 / f64::from(fps))?;
    g.set("W", inputs.size[0])?;
    g.set("H", inputs.size[1])?;
    g.set(
        "params",
        read_only(lua, "params", params_table(lua, &inputs.params)?)?,
    )?;
    g.set("audio", audio_table(lua, shared, inputs)?)?;
    let tempo = lua.create_table()?;
    let tp = &inputs.tempo;
    tempo.set("bpm", tp.bpm)?;
    tempo.set("beat", tp.beat)?;
    tempo.set("bar", tp.bar)?;
    tempo.set("beat_phase", tp.beat_phase)?;
    tempo.set("bar_phase", tp.bar_phase)?;
    g.set("tempo", read_only(lua, "tempo", tempo)?)?;
    Ok(())
}

fn params_table(lua: &Lua, params: &BTreeMap<String, ParamValue>) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    for (name, value) in params {
        match value {
            ParamValue::Number(v) => t.set(name.as_str(), *v)?,
            ParamValue::Text(s) => t.set(name.as_str(), s.as_str())?,
            ParamValue::Bool(b) => t.set(name.as_str(), *b)?,
        }
    }
    Ok(t)
}

/// A proxy that reads from `values` and raises an error on writes.
fn read_only(lua: &Lua, what: &'static str, values: Table) -> mlua::Result<Table> {
    let proxy = lua.create_table()?;
    let mt = lua.create_table()?;
    mt.set("__index", values)?;
    mt.set(
        "__newindex",
        lua.create_function(move |_, (_, key): (Value, Value)| -> mlua::Result<()> {
            let key = key.to_string().unwrap_or_default();
            Err(mlua::Error::runtime(format!(
                "{what} is read-only (tried to set {what}.{key})"
            )))
        })?,
    )?;
    mt.set("__metatable", false)?;
    proxy.set_metatable(Some(mt))?;
    Ok(proxy)
}

/// `audio`: the stored features as fields, and `waveform`, `spectrum_raw`
/// and `band` computed on first use in the frame.
fn audio_table(lua: &Lua, shared: &Rc<Shared>, inputs: &FrameInputs) -> mlua::Result<Table> {
    let n = inputs.n;
    let levels = inputs.audio.levels(n);
    let values = lua.create_table()?;
    values.set("rms", levels.rms)?;
    values.set("bass", levels.bass)?;
    values.set("mid", levels.mid)?;
    values.set("treble", levels.treble)?;
    values.set("spectrum", lua.create_sequence_from(levels.spectrum)?)?;

    // The raw spectrum, computed at most once per frame, for
    // `spectrum_raw` and `band`.
    let raw: Rc<RefCell<Option<Rc<Vec<f32>>>>> = Rc::default();
    let raw_of = {
        let (audio, shared, raw) = (inputs.audio.clone(), shared.clone(), raw.clone());
        move || -> Rc<Vec<f32>> {
            raw.borrow_mut()
                .get_or_insert_with(|| {
                    let mut analyzer = shared.analyzer.borrow_mut();
                    Rc::new(audio.spectrum_raw(&mut analyzer, n))
                })
                .clone()
        }
    };
    let band = {
        let (audio, raw_of) = (inputs.audio.clone(), raw_of.clone());
        lua.create_function(move |_, (lo, hi): (f64, f64)| Ok(audio.band(&raw_of(), lo, hi)))?
    };
    values.set("band", band)?;

    let audio = inputs.audio.clone();
    let lazy = lua.create_function(move |lua, (t, key): (Table, Value)| {
        let key = match &key {
            Value::String(s) => s.to_string_lossy(),
            _ => return Ok(Value::Nil),
        };
        let list = match key.as_str() {
            "waveform" => audio.waveform(n),
            "spectrum_raw" => raw_of().as_ref().clone(),
            _ => return Ok(Value::Nil),
        };
        let seq = lua.create_sequence_from(list)?;
        t.raw_set(key, &seq)?;
        Ok(Value::Table(seq))
    })?;
    let mt = lua.create_table()?;
    mt.set("__index", lazy)?;
    values.set_metatable(Some(mt))?;
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::{DrawCmd, Shape};

    fn inputs(frame: u64) -> FrameInputs {
        FrameInputs {
            n: frame,
            frame,
            t: frame as f64 / 30.0,
            fps: 30,
            size: [1920.0, 1080.0],
            ..FrameInputs::default()
        }
    }

    fn loaded(source: &str) -> Script {
        let mut s = Script::new(1, Options::default());
        s.load("test.lua", source).unwrap();
        s
    }

    #[test]
    fn lifecycle_order_and_globals() {
        let mut s = loaded(
            r#"
            function init() print("init", frame, t) end
            function update(d) print("update", frame, d == dt, fps, W, H) end
            function draw() print("draw", frame) end
            "#,
        );
        s.init(&inputs(0)).unwrap();
        s.update(&inputs(0)).unwrap();
        s.draw(&inputs(0)).unwrap();
        s.update(&inputs(1)).unwrap();
        assert_eq!(
            s.take_log(),
            [
                "init\t0\t0",
                "update\t0\ttrue\t30\t1920\t1080",
                "draw\t0",
                "update\t1\ttrue\t30\t1920\t1080",
            ]
        );
    }

    #[test]
    fn missing_functions_are_fine() {
        let mut s = loaded("x = 1");
        s.init(&inputs(0)).unwrap();
        s.update(&inputs(0)).unwrap();
        assert_eq!(s.draw(&inputs(0)).unwrap(), DrawList::default());
    }

    #[test]
    fn drawing_outside_draw_is_an_error() {
        let mut s = loaded("function update() cls() end\nfunction draw() cls() end");
        let e = s.update(&inputs(0)).unwrap_err();
        assert!(
            e.message
                .contains("only be called in draw(), not in update()"),
            "{e:?}"
        );
        assert!(e.message.starts_with("test.lua:1:"), "{e:?}");
        assert_eq!(s.draw(&inputs(0)).unwrap().cmds, [DrawCmd::Clear([0.0; 4])]);
        let mut top = Script::new(1, Options::default());
        assert!(
            top.load("top.lua", "cls()").is_err(),
            "not at the top level either"
        );
    }

    #[test]
    fn errors_have_file_line_and_traceback() {
        let mut s = loaded("local function f()\n  error('boom')\nend\nfunction update() f() end");
        let e = s.update(&inputs(0)).unwrap_err();
        assert_eq!(e.message, "test.lua:2: boom");
        assert!(e.traceback.contains("test.lua:4"), "{e:?}");
        let mut bad = Script::new(1, Options::default());
        let e = bad.load("bad.lua", "x = = 1").unwrap_err();
        assert!(e.message.starts_with("bad.lua:1:"), "{e:?}");
        assert!(!bad.is_loaded());
    }

    #[test]
    fn hot_reload_keeps_state_and_survives_errors() {
        let mut s = loaded(
            "function init() n = 0 end\nfunction update() n = n + 1 end\nfunction draw() print(n) end",
        );
        s.init(&inputs(0)).unwrap();
        s.update(&inputs(0)).unwrap();
        // A syntax error: the old version keeps running.
        let e = s
            .load("test.lua", "function update( n = n + 100 end")
            .unwrap_err();
        assert!(e.message.starts_with("test.lua:1:"), "{e:?}");
        s.update(&inputs(1)).unwrap();
        s.draw(&inputs(1)).unwrap();
        assert_eq!(s.take_log(), ["2"]);
        // The fix: functions are replaced, state is kept, init isn't called.
        s.load(
            "test.lua",
            "function init() n = 0 end\nfunction update() n = n + 100 end\nfunction draw() print(n) end",
        )
        .unwrap();
        s.update(&inputs(2)).unwrap();
        s.draw(&inputs(2)).unwrap();
        assert_eq!(s.take_log(), ["102"]);
    }

    #[test]
    fn restart_starts_fresh_from_the_last_good_version() {
        let mut s =
            loaded("count = (count or 0) + 1\nfunction draw() print(count, math.random()) end");
        s.load(
            "test.lua",
            "count = (count or 0) + 1\nfunction draw() print(count, math.random()) end",
        )
        .unwrap();
        s.draw(&inputs(0)).unwrap();
        s.restart().unwrap();
        s.draw(&inputs(0)).unwrap();
        s.restart().unwrap();
        s.draw(&inputs(0)).unwrap();
        let log = s.take_log();
        assert!(log[0].starts_with("2\t"), "reloaded in place: {log:?}");
        assert!(log[1].starts_with("1\t"), "fresh: {log:?}");
        assert_eq!(log[1], log[2], "same seed, same randomness");
    }

    #[test]
    fn params_are_read_only_values() {
        let mut s = loaded(
            "params = { count = {3, min = 1, max = 9} }\n\
             function update() print(params.count, params.nope) end\n\
             function draw() params.count = 2 end",
        );
        assert_eq!(s.info().params.len(), 1);
        let mut i = inputs(0);
        i.params.insert("count".into(), ParamValue::Number(7.0));
        s.update(&i).unwrap();
        assert_eq!(s.take_log(), ["7\tnil"]);
        let e = s.draw(&i).unwrap_err();
        assert!(e.message.contains("params is read-only"), "{e:?}");
    }

    #[test]
    fn audio_and_tempo_globals() {
        let mut s = loaded(
            "function update() print(audio.rms, #audio.spectrum, #audio.waveform, \
             #audio.spectrum_raw, audio.band(20, 200), tempo.bpm, tempo.beat_phase) end",
        );
        let mut i = inputs(3);
        i.tempo.bpm = 120.0;
        i.tempo.beat_phase = 0.5;
        s.update(&i).unwrap();
        assert_eq!(s.take_log(), ["0\t128\t1024\t1024\t0\t120\t0.5"]);
    }

    /// A script in a fresh folder holding `sheet.png` (8×4) and `sub/a.png`
    /// (2×2).
    fn with_images(name: &str, source: &str) -> (Script, PathBuf) {
        let dir = crate::assets::temp_dir(name);
        std::fs::write(dir.join("sheet.png"), crate::assets::png([8, 4], [255; 4])).unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/a.png"), crate::assets::png([2, 2], [255; 4])).unwrap();
        let mut s = Script::new(1, Options::default());
        s.set_dir(Some(&dir));
        s.load("test.lua", source).unwrap();
        (s, dir)
    }

    #[test]
    fn images_load_at_the_top_level_and_draw() {
        let (mut s, dir) = with_images(
            "script-images",
            "local img = load_image('sheet.png')\n\
             local spr = img:sprite(4, 0, 4, 2)\n\
             local tiny = spr:sprite(1, 1, 2, 1)\n\
             local a = load_image('sub/a.png')\n\
             print(img.w, img.h, spr.w, spr.h, tiny.w, tostring(a))\n\
             function draw() image(img, 1, 2) image(tiny, 0, 0, -4, 8) end",
        );
        assert_eq!(
            s.take_log()[0],
            format!(
                "8\t4\t4\t2\t2\timage {} (2x2)",
                dir.join("sub/a.png").display()
            )
        );
        assert_eq!(
            s.assets(),
            BTreeSet::from([dir.join("sheet.png"), dir.join("sub/a.png")])
        );
        let list = s.draw(&inputs(0)).unwrap();
        let shapes: Vec<_> = list
            .cmds
            .iter()
            .map(|c| match c {
                DrawCmd::Draw(d) => match &d.shape {
                    Shape::Image { src, at, size, .. } => (*src, *at, *size),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            shapes,
            [
                ([0.0, 0.0, 8.0, 4.0], [1.0, 2.0], [8.0, 4.0]),
                ([5.0, 1.0, 2.0, 1.0], [0.0, 0.0], [-4.0, 8.0]),
            ]
        );
        // A fresh state shares the decode.
        let cache = s.shared.draw.cache.clone();
        let decodes = cache.decodes();
        s.restart().unwrap();
        assert_eq!(cache.decodes(), decodes);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn image_errors() {
        let (mut s, dir) = with_images(
            "script-image-errors",
            "img = load_image('sheet.png')\n\
             function init() load_image('sheet.png') end\n\
             function update() img:sprite(6, 0, 4, 1) end\n\
             function draw() image(img, 0, 0, 5) end",
        );
        for (e, says) in [
            (
                s.init(&inputs(0)).unwrap_err(),
                "test.lua:2: load_image() only works at the script's top level, not in init()",
            ),
            (
                s.update(&inputs(0)).unwrap_err(),
                "test.lua:3: sprite(6, 0, 4, 1) must lie inside the 8x4 image",
            ),
            (
                s.draw(&inputs(0)).unwrap_err(),
                "test.lua:4: image() needs both w and h",
            ),
        ] {
            assert!(e.message.starts_with(says), "{e:?}");
        }
        for (source, says) in [
            (
                "load_image('../x.png')",
                "test.lua:1: couldn't load image ../x.png: the path can't leave",
            ),
            (
                "load_image('/x.png')",
                "test.lua:1: couldn't load image /x.png: the path must be relative",
            ),
            (
                "load_image('missing.png')",
                "test.lua:1: couldn't load image missing.png: ",
            ),
            ("function draw() image({}, 0, 0) end", ""),
        ] {
            let r = s.load("test.lua", source);
            if says.is_empty() {
                let e = s.draw(&inputs(0)).unwrap_err();
                assert!(
                    e.message.contains("needs an image from load_image()"),
                    "{e:?}"
                );
            } else {
                let e = r.unwrap_err();
                assert!(e.message.starts_with(says), "{source}: {e:?}");
            }
        }
        // The failed version's files are watched too, so saving a missing
        // one reloads.
        s.load(
            "test.lua",
            "load_image('sheet.png') load_image('missing.png')",
        )
        .unwrap_err();
        assert_eq!(
            s.assets(),
            BTreeSet::from([dir.join("sheet.png"), dir.join("missing.png")])
        );
        let mut no_dir = Script::new(1, Options::default());
        let e = no_dir.load("x.lua", "load_image('a.png')").unwrap_err();
        assert!(e.message.contains("the script has no folder"), "{e:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A script in a fresh folder holding `f/inter.ttf` (Inter, as a file)
    /// and `bad.ttf` (not a font).
    fn with_fonts(name: &str, source: &str) -> (Script, PathBuf) {
        let dir = crate::assets::temp_dir(name);
        std::fs::create_dir_all(dir.join("f")).unwrap();
        std::fs::write(dir.join("f/inter.ttf"), crate::fonts::INTER).unwrap();
        std::fs::write(dir.join("bad.ttf"), b"not a font").unwrap();
        let mut s = Script::new(1, Options::default());
        s.set_dir(Some(&dir));
        s.load("test.lua", source).unwrap();
        (s, dir)
    }

    #[test]
    fn fonts_resolve_by_fallback_and_text_draws() {
        let (mut s, dir) = with_fonts(
            "script-fonts",
            "local file = load_font('f/inter.ttf', {weight = 700})\n\
             local fam = load_font('inter variable', {italic = true})\n\
             local none = load_font('No Such Font 123')\n\
             print(tostring(file), tostring(fam), tostring(none))\n\
             function init() print(text_size('Hi')) end\n\
             function draw()\n\
               local w0, h0 = text_size('Hi')\n\
               font(file, 32)\n\
               local w, h = text('Hi', 10, 20, '#ff0000')\n\
               local w2, h2 = text_size('Hi')\n\
               print(w == w2, h == h2, h, w > w0, h0)\n\
               print(text_size('a\\nb'))\n\
               font(nil, 0) print(text('x', 0, 0))\n\
               text('', 0, 0, '#00ff00')\n\
               pset(0, 0)\n\
             end",
        );
        let log = s.take_log();
        assert_eq!(
            log[0],
            "no font file or installed family \"No Such Font 123\"; using Inter"
        );
        assert_eq!(
            log[1],
            format!(
                "font {} (700)\tfont Inter Variable (400 italic)\tfont Inter Variable (400)",
                dir.join("f/inter.ttf").display()
            )
        );
        // Names that aren't files are watched too, so creating one reloads.
        assert!(s.assets().contains(&dir.join("f/inter.ttf")));
        assert!(s.assets().contains(&dir.join("No Such Font 123")));

        s.init(&inputs(0)).unwrap();
        let w0 = s.take_log()[0].clone();
        let list = s.draw(&inputs(0)).unwrap();
        let log = s.take_log();
        assert_eq!(
            log[0],
            format!(
                "true\ttrue\t38.400001525878906\ttrue\t{}",
                w0.split('\t').nth(1).unwrap()
            )
        );
        assert_eq!(
            log[1].split('\t').nth(1),
            Some("76.80000305175781"),
            "two lines of 32 × 1.2, in the size set"
        );
        assert_eq!(log[2], "0\t0", "size 0 draws nothing");
        let DrawCmd::Draw(d) = &list.cmds[0] else {
            panic!("{list:?}")
        };
        let Shape::Text { runs, at, size } = &d.shape else {
            panic!("{d:?}")
        };
        assert_eq!((*at, *size), ([10.0, 20.0], 32.0));
        assert_eq!(runs[0].weight, 700);
        assert_eq!(runs.iter().map(|r| r.glyphs.len()).sum::<usize>(), 2);
        assert_eq!(d.color, [1.0, 0.0, 0.0, 1.0]);
        // Empty text draws nothing, but its color sticks.
        assert_eq!(list.cmds.len(), 2);
        let DrawCmd::Draw(p) = &list.cmds[1] else {
            panic!("{list:?}")
        };
        assert_eq!(p.color, [0.0, 1.0, 0.0, 1.0]);

        // A fresh state shares the decode.
        let cache = s.shared.draw.cache.clone();
        let decodes = cache.decodes();
        s.restart().unwrap();
        assert_eq!(cache.decodes(), decodes);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn font_errors() {
        let (mut s, dir) = with_fonts(
            "script-font-errors",
            "fnt = load_font('f/inter.ttf')\n\
             function init() load_font('f/inter.ttf') end\n\
             function update() text('x', 0, 0) end\n\
             function draw() font({}) end",
        );
        for (e, says) in [
            (
                s.init(&inputs(0)).unwrap_err(),
                "test.lua:2: load_font() only works at the script's top level, not in init()",
            ),
            (
                s.update(&inputs(0)).unwrap_err(),
                "test.lua:3: text() draws, so it can only be called in draw()",
            ),
            (
                s.draw(&inputs(0)).unwrap_err(),
                "test.lua:4: font() needs a font from load_font()",
            ),
        ] {
            assert!(e.message.starts_with(says), "{e:?}");
        }
        for (source, says) in [
            (
                "load_font('../x.ttf')",
                "test.lua:1: couldn't load font ../x.ttf: the path can't leave",
            ),
            (
                "load_font('/x.ttf')",
                "test.lua:1: couldn't load font /x.ttf: the path must be relative",
            ),
            (
                "load_font('bad.ttf')",
                "test.lua:1: couldn't load font bad.ttf: not a TTF",
            ),
            (
                "load_font('f/inter.ttf', {weight = 50})",
                "test.lua:1: load_font(): weight must be 100…900",
            ),
        ] {
            let e = s.load("test.lua", source).unwrap_err();
            assert!(e.message.starts_with(says), "{source}: {e:?}");
        }
        let mut no_dir = Script::new(1, Options::default());
        let e = no_dir.load("x.lua", "load_font('/a.ttf')").unwrap_err();
        assert!(e.message.contains("must be relative"), "{e:?}");
        no_dir.load("x.lua", "load_font('Inter Variable')").unwrap();
        no_dir.load("x.lua", "load_font('Inter')").unwrap();
        assert!(no_dir.take_log().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn declaration_errors_keep_the_last_good_version() {
        let mut s = loaded("params = { a = {1} }");
        let e = s
            .load("test.lua", "params = { a = {1, min = 5} }")
            .unwrap_err();
        assert!(e.message.starts_with("test.lua: params.a:"), "{e:?}");
        assert_eq!(s.info().params[0].name, "a");
    }
}
