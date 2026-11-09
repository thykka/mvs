//! Lua scripting runtime.
//!
//! The sandbox (guardrail #4) makes scripts deterministic by construction:
//! - Libraries that can see the outside world aren't loaded: `os`, `io`,
//!   `package`/`require`, `debug`, `ffi`.
//! - `dofile` and `loadfile` are removed.
//! - `math.random` and `math.randomseed` use a per-runtime seeded RNG.
//! - `print` writes to the runtime's log instead of stdout.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{FromLuaMulti, IntoLuaMulti, Lua, LuaOptions, StdLib, Value};
use mvs_core::rng::SeededRng;

pub use mlua::{Error, Result};

pub struct ScriptRuntime {
    lua: Lua,
    log: Rc<RefCell<Vec<String>>>,
}

impl ScriptRuntime {
    pub fn new(seed: u64) -> Result<Self> {
        let libs = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::BIT;
        let lua = Lua::new_with(libs, LuaOptions::default())?;
        let log = Rc::new(RefCell::new(Vec::new()));
        install_sandbox(&lua, seed, log.clone())?;
        Ok(Self { lua, log })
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

    /// Takes the lines printed by the script since the last call.
    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }
}

fn install_sandbox(lua: &Lua, seed: u64, log: Rc<RefCell<Vec<String>>>) -> Result<()> {
    let globals = lua.globals();
    for name in ["dofile", "loadfile"] {
        globals.set(name, Value::Nil)?;
    }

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

    let rng = Rc::new(RefCell::new(SeededRng::new(seed)));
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
    math.set(
        "randomseed",
        lua.create_function(move |_, s: f64| {
            *rng.borrow_mut() = SeededRng::new(s.to_bits());
            Ok(())
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval<R: FromLuaMulti>(rt: &ScriptRuntime, expr: &str) -> R {
        rt.lua.load(format!("return {expr}")).eval().unwrap()
    }

    #[test]
    fn outside_world_is_unreachable() {
        let rt = ScriptRuntime::new(1).unwrap();
        for name in [
            "os", "io", "debug", "package", "require", "ffi", "dofile", "loadfile",
        ] {
            let ty: String = eval(&rt, &format!("type({name})"));
            assert_eq!(ty, "nil", "{name} should be unavailable");
        }
    }

    #[test]
    fn random_is_seeded() {
        let a = ScriptRuntime::new(9).unwrap();
        let b = ScriptRuntime::new(9).unwrap();
        let expr = "{math.random(), math.random(10), math.random(-3, 3)}";
        let xa: Vec<f64> = eval(&a, expr);
        let xb: Vec<f64> = eval(&b, expr);
        assert_eq!(xa, xb);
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
    fn print_goes_to_log() {
        let rt = ScriptRuntime::new(1).unwrap();
        rt.load("t", "print('hi', 2)").unwrap();
        assert_eq!(rt.take_log(), vec!["hi\t2".to_string()]);
    }
}
