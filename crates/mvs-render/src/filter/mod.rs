//! Filter definitions (`features/filter-layers.md` → Filter definitions):
//! the manifest at the top of a filter's `.wgsl` file, the built-in
//! filters, and the layout of a filter's `Params` uniform. No GPU types:
//! drawing is in [`gpu`].
//!
//! A shader filter starts with a TOML manifest in a block comment
//! (`/* mvs-filter … */`). Its params use the script param types
//! ([`ParamDecl`]), so values resolve, key and modulate as script params do.
//! A native filter (Rust code, such as [`blur`]) has the same manifest in a
//! `.toml` file of its own.

pub mod blur;
pub mod color_adjust;
pub mod edge;
pub mod gpu;
pub mod kaleidoscope;
pub mod user;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use mvs_script::decl::{OnChange, ParamDecl, ParamKind, ParamValue, is_color};
use toml::{Table, Value};

/// A filter's id, name, params and shader.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterDef {
    /// What a layer stores in `content.filter`. Empty for a user file,
    /// which its path identifies.
    pub id: String,
    /// Shown in the UI.
    pub name: String,
    /// In manifest order, which is the inspector's and the `Params` struct's.
    pub params: Vec<ParamDecl>,
    /// Each param's unit, by index into `params`.
    pub units: Vec<Unit>,
    /// A shader filter's WGSL after the manifest: at least
    /// `fn pixel(uv: vec2f) -> vec4f`. Empty for a native filter.
    pub shader: String,
    /// The line of the file that `shader` starts on (1-based), so errors
    /// in it give the file's lines.
    pub first_line: usize,
    pub kind: Kind,
    /// Which of the on-demand audio the shader reads.
    pub audio: AudioUse,
}

/// The audio a shader's code names, so the host computes only that.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioUse {
    /// `spectrum_raw` or `band`.
    pub raw: bool,
    pub waveform: bool,
}

impl AudioUse {
    /// From the shader's own code: a name counts wherever it stands as a
    /// whole word, comments included, which at worst computes data that
    /// isn't read.
    fn of(shader: &str) -> Self {
        let names = |name: &str| words(shader).any(|w| w == name);
        Self {
            raw: names("spectrum_raw") || names("band"),
            waveform: names("waveform"),
        }
    }
}

/// The identifier-like words of `s`.
fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// How a filter is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// One pass of its own WGSL, after the prelude.
    #[default]
    Shader,
    /// Rust code in this crate, found by the filter's id.
    Native,
}

/// What a number param measures, for the inspector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    #[default]
    None,
    /// Spatial units (`compositor.md` → Spatial units).
    Units,
    Degrees,
}

/// The built-ins, in the order the UI lists them: a shader filter's
/// `.wgsl`, or a native filter's manifest.
const BUILTIN_SOURCES: &[(Kind, &str)] = &[
    (Kind::Shader, include_str!("color_adjust.wgsl")),
    (Kind::Shader, include_str!("kaleidoscope.wgsl")),
    (Kind::Native, include_str!("blur.toml")),
];

/// The filters built into mvs, parsed once. A built-in that doesn't parse
/// is a bug, which the unit tests catch.
pub fn builtins() -> &'static [Arc<FilterDef>] {
    static DEFS: OnceLock<Vec<Arc<FilterDef>>> = OnceLock::new();
    DEFS.get_or_init(|| {
        BUILTIN_SOURCES
            .iter()
            .map(|&(kind, src)| {
                match kind {
                    Kind::Shader => parse(src),
                    Kind::Native => {
                        parse_manifest(src, Origin::Builtin, Kind::Native, String::new())
                    }
                }
                .map(Arc::new)
                .unwrap_or_else(|e| panic!("a built-in filter: {e}"))
            })
            .collect()
    })
}

/// The definition with this id, if the build has one.
pub fn find(id: &str) -> Option<&'static Arc<FilterDef>> {
    builtins().iter().find(|d| d.id == id)
}

const MANIFEST_START: &str = "/* mvs-filter";

/// Where a definition comes from, which decides its `id` and `name`.
#[derive(Clone, Copy)]
enum Origin<'a> {
    /// Built into mvs: needs an `id` and a `name`.
    Builtin,
    /// A user's file, with this file name without its extension: no `id`,
    /// and `name` defaults to the file name.
    User(&'a str),
}

/// Parses a built-in filter's file: the manifest, then the shader.
pub fn parse(source: &str) -> Result<FilterDef, String> {
    parse_source(source, Origin::Builtin)
}

/// Parses a user's shader file, named `stem` without its extension.
pub fn parse_user(source: &str, stem: &str) -> Result<FilterDef, String> {
    parse_source(source, Origin::User(stem))
}

fn parse_source(source: &str, origin: Origin) -> Result<FilterDef, String> {
    let rest = source
        .trim_start()
        .strip_prefix(MANIFEST_START)
        .ok_or("a filter file starts with a /* mvs-filter … */ manifest")?;
    let (manifest, shader) = rest
        .split_once("*/")
        .ok_or("the manifest's block comment isn't closed")?;
    let mut def = parse_manifest(manifest, origin, Kind::Shader, shader.to_owned())?;
    // `shader` is the source's tail.
    let before = &source[..source.len() - shader.len()];
    def.first_line = before.matches('\n').count() + 1;
    if !words(&def.shader)
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w == ["fn", "pixel"])
    {
        return Err(format!("{}: the shader has no fn pixel(uv)", def.name));
    }
    Ok(def)
}

/// Parses a manifest's TOML.
fn parse_manifest(
    manifest: &str,
    origin: Origin,
    kind: Kind,
    shader: String,
) -> Result<FilterDef, String> {
    let table: Table = manifest
        .parse()
        .map_err(|e: toml::de::Error| format!("manifest: {}", e.message()))?;
    let mut def = FilterDef {
        id: String::new(),
        name: String::new(),
        params: Vec::new(),
        units: Vec::new(),
        audio: AudioUse::of(&shader),
        shader,
        first_line: 1,
        kind,
    };
    for (key, value) in &table {
        match key.as_str() {
            "id" if matches!(origin, Origin::User(_)) => {
                return Err("only built-in filters have an id; a file is known by its path".into());
            }
            "id" => def.id = string(value, "id")?,
            "name" => def.name = string(value, "name")?,
            "params" => {
                let Value::Array(params) = value else {
                    return Err("params must be a list of [[params]] tables".into());
                };
                for p in params {
                    let Value::Table(p) = p else {
                        return Err("params must be a list of [[params]] tables".into());
                    };
                    let (decl, unit) = param(p)?;
                    if def.params.iter().any(|d| d.name == decl.name) {
                        return Err(format!("param {} is declared twice", decl.name));
                    }
                    def.params.push(decl);
                    def.units.push(unit);
                }
            }
            other => return Err(format!("unknown manifest key {other:?}")),
        }
    }
    match origin {
        Origin::Builtin => {
            if !is_identifier(&def.id) {
                return Err(format!("id {:?} must be an identifier", def.id));
            }
            if def.name.is_empty() {
                return Err(format!("filter {}: needs a name", def.id));
            }
        }
        Origin::User(stem) => {
            if def.name.is_empty() {
                stem.clone_into(&mut def.name);
            }
        }
    }
    Ok(def)
}

fn string(v: &Value, what: &str) -> Result<String, String> {
    v.as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{what} must be a string"))
}

fn number(v: &Value, what: &str) -> Result<f64, String> {
    match v {
        Value::Float(f) => Ok(*f),
        Value::Integer(i) => Ok(*i as f64),
        _ => Err(format!("{what} must be a number")),
    }
}

/// One `[[params]]` table.
fn param(p: &Table) -> Result<(ParamDecl, Unit), String> {
    let name = p
        .get("name")
        .ok_or("a param needs a name")
        .and_then(|v| v.as_str().ok_or("a param's name must be a string"))?
        .to_owned();
    if !is_identifier(&name) {
        return Err(format!("param name {name:?} must be an identifier"));
    }
    let what = |field: &str| format!("param {name}: {field}");
    let ty = p
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| what("needs a type (number, integer, bool, color or choice)"))?;
    let allowed: &[&str] = match ty {
        "number" => &["min", "max", "default", "unit", "step"],
        "integer" => &["min", "max", "default", "step"],
        "bool" | "color" => &["default"],
        "choice" => &["choices", "default"],
        other => return Err(what(&format!("unknown type {other:?}"))),
    };
    for key in p.keys() {
        if !matches!(key.as_str(), "name" | "type") && !allowed.contains(&key.as_str()) {
            return Err(what(&format!("unknown key {key:?} for a {ty} param")));
        }
    }
    let default = p.get("default").ok_or_else(|| what("needs a default"))?;
    let mut unit = Unit::None;
    let kind = match ty {
        "number" | "integer" => {
            let integer = ty == "integer";
            let bound =
                |key: &str, none: f64| p.get(key).map_or(Ok(none), |v| number(v, &what(key)));
            let min = bound("min", f64::NEG_INFINITY)?;
            let max = bound("max", f64::INFINITY)?;
            let default = number(default, &what("default"))?;
            if integer
                && [min, max, default]
                    .iter()
                    .any(|v| v.is_finite() && v.fract() != 0.0)
            {
                return Err(what(
                    "an integer param's min, max and default are whole numbers",
                ));
            }
            if !(min <= default && default <= max) {
                return Err(what(&format!("default {default} is outside {min}…{max}")));
            }
            let step = p
                .get("step")
                .map(|v| number(v, &what("step")))
                .transpose()?;
            if step.is_some_and(|s| !(s > 0.0 && s.is_finite())) {
                return Err(what("step must be above 0"));
            }
            if integer && step.is_some_and(|s| s.fract() != 0.0) {
                return Err(what("an integer param's step is a whole number"));
            }
            if let Some(u) = p.get("unit") {
                unit = match u.as_str() {
                    Some("units") => Unit::Units,
                    Some("degrees") => Unit::Degrees,
                    _ => return Err(what("unit must be \"units\" or \"degrees\"")),
                };
            }
            ParamKind::Number {
                default,
                min,
                max,
                step: step.or(integer.then_some(1.0)),
                integer,
            }
        }
        "bool" => ParamKind::Bool {
            default: default
                .as_bool()
                .ok_or_else(|| what("default must be true or false"))?,
        },
        "color" => {
            let default = string(default, &what("default"))?;
            if !is_color(&default) {
                return Err(what("default must be #rrggbb or #rrggbbaa"));
            }
            ParamKind::Color { default }
        }
        _ => {
            let choices = p
                .get("choices")
                .and_then(Value::as_array)
                .ok_or_else(|| what("needs a list of choices"))?
                .iter()
                .map(|c| string(c, &what("choices")))
                .collect::<Result<Vec<_>, _>>()?;
            let default = string(default, &what("default"))?;
            if !choices.contains(&default) {
                return Err(what(&format!(
                    "default {default:?} isn't one of the choices"
                )));
            }
            ParamKind::Choice { default, choices }
        }
    };
    let decl = ParamDecl {
        name,
        kind,
        on_change: OnChange::Draw,
    };
    Ok((decl, unit))
}

fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where a param sits in the `Params` uniform, and its WGSL type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub offset: usize,
    pub wgsl: &'static str,
}

/// The `Params` struct's fields, by index into `params`, and its size in
/// bytes: WGSL's uniform layout, with 4-byte scalars, 16-byte-aligned
/// colors and the struct rounded up to 16 bytes.
pub fn layout(params: &[ParamDecl]) -> (Vec<Field>, usize) {
    let mut offset: usize = 0;
    let fields = params
        .iter()
        .map(|d| {
            let (wgsl, align, size) = match &d.kind {
                ParamKind::Number { integer: false, .. } => ("f32", 4, 4),
                ParamKind::Number { integer: true, .. } => ("i32", 4, 4),
                ParamKind::Color { .. } => ("vec4f", 16, 16),
                // Bool, choice (its index) and text, which filters don't use.
                _ => ("u32", 4, 4),
            };
            offset = offset.next_multiple_of(align);
            let field = Field { offset, wgsl };
            offset += size;
            field
        })
        .collect();
    (fields, offset.next_multiple_of(16).max(16))
}

/// The WGSL declaration of the `Params` struct.
pub fn params_struct(params: &[ParamDecl]) -> String {
    let (fields, _) = layout(params);
    let mut s = String::from("struct Params {\n");
    for (d, f) in params.iter().zip(&fields) {
        s.push_str(&format!("    {}: {},\n", d.name, f.wgsl));
    }
    if params.is_empty() {
        // WGSL has no empty structs.
        s.push_str("    _none: u32,\n");
    }
    s.push_str("}\n");
    s
}

/// A number param's value in packed `Params` bytes ([`pack`]), for native
/// filters: a float or an integer as f64, a bool or a choice's index as
/// 0, 1, 2… `None` for a name the params don't have, or a color.
pub fn unpack(params: &[ParamDecl], bytes: &[u8], name: &str) -> Option<f64> {
    let (fields, _) = layout(params);
    let i = params.iter().position(|d| d.name == name)?;
    let f = fields[i];
    let word = <[u8; 4]>::try_from(bytes.get(f.offset..f.offset + 4)?).ok()?;
    match f.wgsl {
        "f32" => Some(f64::from(f32::from_le_bytes(word))),
        "i32" => Some(f64::from(i32::from_le_bytes(word))),
        "u32" => Some(f64::from(u32::from_le_bytes(word))),
        _ => None,
    }
}

/// The `Params` uniform's bytes for resolved values. Colors are converted
/// as other colors are (linear when linear blending is on), with straight
/// alpha, as the shader sees its input.
pub fn pack(
    params: &[ParamDecl],
    values: &BTreeMap<String, ParamValue>,
    linear_blending: bool,
) -> Vec<u8> {
    let (fields, size) = layout(params);
    let mut bytes = vec![0u8; size];
    for (d, f) in params.iter().zip(&fields) {
        let value = values
            .get(&d.name)
            .cloned()
            .unwrap_or_else(|| d.default_value());
        let at = &mut bytes[f.offset..];
        match (&d.kind, value) {
            (ParamKind::Number { integer: false, .. }, ParamValue::Number(v)) => {
                at[..4].copy_from_slice(&(v as f32).to_le_bytes());
            }
            (ParamKind::Number { integer: true, .. }, ParamValue::Number(v)) => {
                at[..4].copy_from_slice(&(v as i32).to_le_bytes());
            }
            (ParamKind::Color { .. }, ParamValue::Text(hex)) => {
                let [r, g, b, a] = mvs_core::color::parse_hex(&hex).unwrap_or([0.0; 4]);
                let conv = |c: f32| {
                    if linear_blending {
                        crate::color::srgb_to_linear(c)
                    } else {
                        c
                    }
                };
                for (i, c) in [conv(r), conv(g), conv(b), a].iter().enumerate() {
                    at[i * 4..i * 4 + 4].copy_from_slice(&c.to_le_bytes());
                }
            }
            (ParamKind::Bool { .. }, ParamValue::Bool(b)) => {
                at[..4].copy_from_slice(&u32::from(b).to_le_bytes());
            }
            (ParamKind::Choice { choices, .. }, ParamValue::Text(c)) => {
                let index = choices.iter().position(|x| *x == c).unwrap_or(0) as u32;
                at[..4].copy_from_slice(&index.to_le_bytes());
            }
            _ => {}
        }
    }
    bytes
}

#[cfg(test)]
mod tests;
