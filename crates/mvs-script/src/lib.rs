//! Lua scripting runtime (`features/script-runtime.md`).
//!
//! - [`sandbox`]: the sandboxed Lua state (guardrail #4).
//! - [`decl`]: the `meta` and `params` declarations a script makes.
//! - [`script`]: one script's lifecycle (`init`, `update`, `draw`), hot
//!   reload, the per-frame globals and errors.
//! - [`worker`]: a script on its own thread, with the watchdog.

pub mod assets;
pub mod color;
pub mod decl;
pub mod draw;
pub mod fonts;
pub mod hinting;
pub mod image;
pub mod pixel;
pub mod pixel_buffer;
pub mod sandbox;
pub mod script;
pub mod worker;

pub use mlua::{Error, Result};
pub use sandbox::{Options, ScriptRuntime};
