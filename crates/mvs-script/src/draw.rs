//! The draw list a vector-mode `draw()` builds (`features/script-drawing.md`
//! → Vector mode). The runtime only provides the phase rule: drawing is
//! allowed in `draw()` alone, so `update` can be re-simulated without
//! drawing. The drawing calls themselves arrive with the vector mode API.

use mlua::{Function, Lua, Result};

/// Which lifecycle call is running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    /// Loading the chunk, or between calls.
    #[default]
    Load,
    Init,
    Update,
    Draw,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Load => "the script's top level",
            Phase::Init => "init()",
            Phase::Update => "update()",
            Phase::Draw => "draw()",
        }
    }
}

/// One drawing command.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    /// `cls()`: clear to transparent.
    Clear,
}

/// What one `draw()` call drew.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrawList {
    pub cmds: Vec<DrawCmd>,
}

impl DrawList {
    /// The exact contents, for determinism hashing.
    pub fn write_bytes(&self, out: &mut Vec<u8>) {
        for cmd in &self.cmds {
            match cmd {
                DrawCmd::Clear => out.push(0),
            }
        }
    }
}

/// Wraps a drawing function so it raises an error outside `draw()`.
/// `phase` tells which lifecycle call is running.
pub fn drawing_fn<P, F>(lua: &Lua, phase: P, name: &'static str, f: F) -> Result<Function>
where
    P: Fn() -> Phase + 'static,
    F: Fn(&Lua, mlua::MultiValue) -> Result<()> + 'static,
{
    lua.create_function(move |lua, args: mlua::MultiValue| {
        let now = phase();
        if now != Phase::Draw {
            return Err(mlua::Error::runtime(format!(
                "{name}() draws, so it can only be called in draw(), not in {}",
                now.name()
            )));
        }
        f(lua, args)
    })
}
