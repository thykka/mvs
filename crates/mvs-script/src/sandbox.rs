//! The Lua sandbox (guardrail #4), which makes scripts deterministic by
//! construction:
//! - Libraries that can see the outside world aren't loaded: `os`, `io`,
//!   `package`/`require`, `debug`, `jit`. `ffi` is loaded but taken out of
//!   the globals at once; only the pixel API's chunk gets it, from the
//!   registry ([`FFI_KEY`]).
//! - `dofile` and `loadfile` are removed; `load` and `loadstring` accept
//!   source text only, and `string.dump` is removed, so no bytecode gets in.
//! - `math.random`, `math.randomseed` and `rnd` use a per-state seeded RNG.
//! - `print` writes to the state's log instead of stdout.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mlua::{FromLuaMulti, HookTriggers, IntoLuaMulti, Lua, StdLib, Value, VmState};
use mvs_core::rng::SeededRng;

use crate::assets::AssetCache;
use crate::{Error, Result};

/// How a [`ScriptRuntime`] is built.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Run interpreted only. Tests use it so a stuck loop stays
    /// interruptible (compiled traces don't call the cancel hook).
    pub jit_off: bool,
    /// Set from outside to stop the state at its next hook check, with an
    /// error. Checked every [`CANCEL_CHECK_INSTRUCTIONS`] instructions of
    /// interpreted code only: a hot loop compiled by the JIT doesn't see it.
    pub cancel: Option<Arc<AtomicBool>>,
    /// Decoded `load_image` files, shared by every state built with a clone
    /// of these options.
    pub assets: AssetCache,
}

/// Where the `ffi` module is kept, out of scripts' reach.
pub(crate) const FFI_KEY: &str = "mvs.ffi";

/// How often the cancel hook runs, in VM instructions.
pub const CANCEL_CHECK_INSTRUCTIONS: u32 = 100_000;

/// A sandboxed Lua state.
pub struct ScriptRuntime {
    pub(crate) lua: Lua,
    log: Rc<RefCell<Vec<String>>>,
    rng: Rc<RefCell<SeededRng>>,
    /// LuaJIT's compiler is on.
    jit_on: bool,
}

impl ScriptRuntime {
    pub fn new(seed: u64) -> Result<Self> {
        Self::with_options(seed, &Options::default())
    }

    pub fn with_options(seed: u64, options: &Options) -> Result<Self> {
        // Opening `jit` is what turns LuaJIT's compiler on; without it,
        // everything runs in the interpreter. The module itself is then
        // removed.
        let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::BIT | StdLib::JIT;
        let lua = crate::pixel_buffer::lua_with_ffi(libs);
        let ffi: Value = lua.globals().get("ffi")?;
        lua.globals().set("ffi", Value::Nil)?;
        lua.set_named_registry_value(FFI_KEY, ffi)?;
        if options.jit_off {
            lua.load("jit.off(); jit.flush()").exec()?;
        }
        let jit_on: bool = lua.load("return (jit.status())").eval()?;
        lua.globals().set("jit", Value::Nil)?;
        if let Some(cancel) = &options.cancel {
            let cancel = cancel.clone();
            let every = HookTriggers::new().every_nth_instruction(CANCEL_CHECK_INSTRUCTIONS);
            lua.set_hook(every, move |_, _| {
                if cancel.load(Ordering::Relaxed) {
                    Err(Error::runtime("stopped by the watchdog"))
                } else {
                    Ok(VmState::Continue)
                }
            })?;
        }
        let log = Rc::new(RefCell::new(Vec::new()));
        let rng = Rc::new(RefCell::new(SeededRng::new(seed)));
        install_sandbox(&lua, rng.clone(), log.clone())?;
        Ok(Self {
            lua,
            log,
            rng,
            jit_on,
        })
    }

    /// Runs a script chunk. `name` appears in error messages.
    pub fn load(&self, name: &str, source: &str) -> Result<()> {
        self.lua.load(source).set_name(name).exec()
    }

    /// Calls a global function if the script defines it. Returns `Ok(None)` if it doesn't.
    pub fn call_optional<A, R>(&self, name: &str, args: A) -> Result<Option<R>>
    where
        A: IntoLuaMulti,
        R: FromLuaMulti,
    {
        match self.lua.globals().get::<Value>(name)? {
            Value::Function(f) => f.call(args).map(Some),
            Value::Nil => Ok(None),
            other => Err(Error::runtime(format!(
                "global '{name}' is a {}, expected a function",
                other.type_name()
            ))),
        }
    }

    /// Restarts `math.random` and `rnd` from `seed`.
    pub fn reseed(&self, seed: u64) {
        *self.rng.borrow_mut() = SeededRng::new(seed);
    }

    /// Whether LuaJIT's compiler is on ([`Options::jit_off`] turns it off).
    pub fn jit_on(&self) -> bool {
        self.jit_on
    }

    /// Takes the lines printed by the script since the last call.
    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }
}

/// The state's print log, as app data, so the API can write to it.
struct Log(Rc<RefCell<Vec<String>>>);

/// Writes a line to the state's print log, as `print` does.
pub(crate) fn log_line(lua: &Lua, line: String) {
    if let Some(log) = lua.app_data_ref::<Log>() {
        log.0.borrow_mut().push(line);
    }
}

/// Replaces `load` and `loadstring` with text-only versions and removes
/// `string.dump`. Run as Lua so the original `load` stays a private upvalue.
const LOAD_POLICY: &str = r#"
local raw_load = load
local function load_text(chunk, name, _, env)
  return raw_load(chunk, name, "t", env)
end
load = load_text
loadstring = load_text
string.dump = nil
"#;

fn install_sandbox(
    lua: &Lua,
    rng: Rc<RefCell<SeededRng>>,
    log: Rc<RefCell<Vec<String>>>,
) -> Result<()> {
    let globals = lua.globals();
    for name in ["dofile", "loadfile"] {
        globals.set(name, Value::Nil)?;
    }
    lua.load(LOAD_POLICY).set_name("=sandbox").exec()?;

    lua.set_app_data(Log(log.clone()));
    globals.set(
        "print",
        lua.create_function(move |_, args: mlua::Variadic<Value>| {
            let parts: Vec<String> = args
                .iter()
                .map(|v| v.to_string().unwrap_or_else(|_| v.type_name().to_string()))
                .collect();
            log.borrow_mut().push(parts.join("\t"));
            Ok(())
        })?,
    )?;

    let math: mlua::Table = globals.get("math")?;
    let r = rng.clone();
    math.set(
        "random",
        lua.create_function(move |_, (m, n): (Option<i64>, Option<i64>)| {
            let x = r.borrow_mut().next_f64();
            let (lo, hi) = match (m, n) {
                (None, _) => return Ok(Value::Number(x)),
                (Some(m), None) => (1, m),
                (Some(m), Some(n)) => (m, n),
            };
            if lo > hi {
                return Err(Error::runtime(
                    "bad argument to 'random' (interval is empty)",
                ));
            }
            let span = (hi - lo + 1) as f64;
            Ok(Value::Integer(lo + (x * span).floor() as i64))
        })?,
    )?;
    let r = rng.clone();
    globals.set(
        "rnd",
        lua.create_function(move |_, (a, b): (Option<f64>, Option<f64>)| {
            let x = r.borrow_mut().next_f64();
            let (lo, hi) = match (a, b) {
                (None, _) => (0.0, 1.0),
                (Some(n), None) => (n.min(0.0), n.max(0.0)),
                (Some(a), Some(b)) => (a.min(b), a.max(b)),
            };
            Ok(rnd_between(x, lo, hi))
        })?,
    )?;
    math.set(
        "randomseed",
        lua.create_function(move |_, s: f64| {
            *rng.borrow_mut() = SeededRng::new(s.to_bits());
            Ok(())
        })?,
    )?;
    Ok(())
}

/// `x` in `[0, 1)` mapped to `[lo, hi)`. Rounding can't reach `hi`; an empty
/// interval gives `lo`.
fn rnd_between(x: f64, lo: f64, hi: f64) -> f64 {
    let v = lo + x * (hi - lo);
    if v >= hi && hi > lo {
        hi.next_down().max(lo)
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval<R: FromLuaMulti>(rt: &ScriptRuntime, expr: &str) -> R {
        rt.lua.load(format!("return {expr}")).eval().unwrap()
    }

    #[test]
    fn outside_world_is_unreachable() {
        for options in [
            Options::default(),
            Options {
                jit_off: true,
                ..Options::default()
            },
        ] {
            let rt = ScriptRuntime::with_options(1, &options).unwrap();
            for name in [
                "os",
                "io",
                "debug",
                "package",
                "require",
                "ffi",
                "jit",
                "dofile",
                "loadfile",
                "string.dump",
            ] {
                let ty: String = eval(&rt, &format!("type({name})"));
                assert_eq!(ty, "nil", "{name} should be unavailable");
            }
        }
    }

    #[test]
    fn the_jit_compiles_unless_turned_off() {
        assert!(ScriptRuntime::new(1).unwrap().jit_on());
        let off = Options {
            jit_off: true,
            ..Options::default()
        };
        assert!(!ScriptRuntime::with_options(1, &off).unwrap().jit_on());
    }

    #[test]
    fn load_takes_text_but_not_bytecode() {
        let rt = ScriptRuntime::new(1).unwrap();
        let x: i64 = eval(&rt, "load('return 1 + 2')()");
        assert_eq!(x, 3);
        let x: i64 = eval(&rt, "loadstring('return 4')()");
        assert_eq!(x, 4);
        // A binary chunk starts with ESC; text mode refuses it.
        let (f, err): (Value, String) = rt
            .lua
            .load("return load('\\27LJ\\2junk', 'b', 'b')")
            .eval()
            .unwrap();
        assert!(f.is_nil());
        assert!(err.contains("binary") || err.contains("mode"), "{err}");
        let (f, _): (Value, String) = rt
            .lua
            .load("return loadstring('\\27LJ\\2junk')")
            .eval()
            .unwrap();
        assert!(f.is_nil());
    }

    #[test]
    fn random_is_seeded() {
        let a = ScriptRuntime::new(9).unwrap();
        let b = ScriptRuntime::new(9).unwrap();
        let expr = "{math.random(), math.random(10), math.random(-3, 3)}";
        let xa: Vec<f64> = eval(&a, expr);
        let xb: Vec<f64> = eval(&b, expr);
        assert_eq!(xa, xb);
        b.reseed(9);
        let again: Vec<f64> = eval(&b, expr);
        assert_eq!(xa, again, "reseeding restarts the sequence");
    }

    #[test]
    fn random_ranges() {
        let rt = ScriptRuntime::new(3).unwrap();
        let ok: bool = eval(
            &rt,
            "(function() for _ = 1, 1000 do local a, b = math.random(4), math.random(-2, 2) \
             if a < 1 or a > 4 or b < -2 or b > 2 then return false end end return true end)()",
        );
        assert!(ok);
    }

    #[test]
    fn rnd_ranges() {
        let rt = ScriptRuntime::new(5).unwrap();
        let ok: bool = eval(
            &rt,
            "(function() for _ = 1, 1000 do \
               local a, b, c, d, e = rnd(), rnd(10), rnd(-4), rnd(2, 5), rnd(5, 2) \
               if a < 0 or a >= 1 or b < 0 or b >= 10 or c < -4 or c >= 0 \
                 or d < 2 or d >= 5 or e < 2 or e >= 5 then return false end \
             end return true end)()",
        );
        assert!(ok);
        let x: f64 = eval(&rt, "rnd(3, 3)");
        assert_eq!(x, 3.0);
        // Rounding near the top never reaches the upper bound.
        let below_one = 1.0f64.next_down();
        assert!(rnd_between(below_one, 1e17, 1e17 + 16.0) < 1e17 + 16.0);
        assert_eq!(rnd_between(below_one, 0.0, 1.0), below_one);
    }

    #[test]
    fn rnd_shares_the_seeded_stream() {
        let a = ScriptRuntime::new(9).unwrap();
        let b = ScriptRuntime::new(9).unwrap();
        let expr = "{rnd(), rnd(10), math.random(), rnd(-3, 3)}";
        let xa: Vec<f64> = eval(&a, expr);
        let xb: Vec<f64> = eval(&b, expr);
        assert_eq!(xa, xb);
        let c = ScriptRuntime::new(9).unwrap();
        let first: f64 = eval(&c, "math.random()");
        assert_eq!(first, xa[0], "rnd() and math.random() share one stream");
        b.reseed(9);
        let again: Vec<f64> = eval(&b, expr);
        assert_eq!(xa, again, "reseeding restarts rnd too");
    }

    #[test]
    fn print_goes_to_log() {
        let rt = ScriptRuntime::new(1).unwrap();
        rt.load("t", "print('hi', 2)").unwrap();
        assert_eq!(rt.take_log(), vec!["hi\t2".to_string()]);
    }

    #[test]
    fn cancel_stops_a_stuck_interpreted_loop() {
        let cancel = Arc::new(AtomicBool::new(true));
        let options = Options {
            jit_off: true,
            cancel: Some(cancel),
            ..Options::default()
        };
        let rt = ScriptRuntime::with_options(1, &options).unwrap();
        let err = rt.load("t", "while true do end").unwrap_err();
        assert!(err.to_string().contains("watchdog"), "{err}");
    }
}
