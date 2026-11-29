//! What a script declares at its top level: `meta` and `params`
//! (`features/script-runtime.md` → Script file).
//!
//! Both are read after the chunk runs. Mistakes (an unknown key, a default
//! outside its range) are load errors, so a typo shows up at once instead of
//! being ignored.

use std::collections::BTreeMap;

use mlua::{Table, Value};
use serde_json::Value as Json;

/// `meta.mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Vector,
    Pixel,
}

/// `meta.seek`: what a seek does to the script's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeekMode {
    /// `init()` at the seek time.
    #[default]
    Reset,
    /// `init()` at the layer's in point, then `update` up to the seek time.
    Resimulate,
}

/// `meta.origin`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    Center,
    #[default]
    TopLeft,
}

/// `meta.filter`: how the buffer is scaled onto the canvas
/// (`features/script-drawing.md` → The buffer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    Smooth,
}

/// `meta.fit`: where the buffer lands on the canvas, as an image layer's fit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    #[default]
    Stretch,
    Contain,
    Cover,
}

/// `meta.edges`: pixel-mode access outside the buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edges {
    Wrap,
    #[default]
    Clip,
}

/// The `meta` table. Every field is optional.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub name: Option<String>,
    pub mode: Mode,
    /// The buffer size in pixels; `None` is the project's output size.
    pub resolution: Option<[u32; 2]>,
    /// `None` is the mode's default (see [`Meta::filter`]).
    pub filter: Option<Filter>,
    pub fit: Fit,
    pub seek: SeekMode,
    pub origin: Origin,
    pub edges: Edges,
    pub persist: bool,
    pub palette: bool,
}

impl Meta {
    /// The effective filter: smooth in vector mode, whose shapes are already
    /// anti-aliased, and nearest in pixel mode, unless the script chose.
    pub fn filter(&self) -> Filter {
        self.filter.unwrap_or(match self.mode {
            Mode::Vector => Filter::Smooth,
            Mode::Pixel => Filter::Nearest,
        })
    }
}

/// The largest pixel-mode buffer side.
pub const MAX_RESOLUTION: u32 = 8192;

/// One declared parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDecl {
    pub name: String,
    pub kind: ParamKind,
    pub on_change: OnChange,
}

/// A param's `on_change`: what editing its value does in the preview
/// (`features/script-runtime.md` → Live edits while paused).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnChange {
    /// `draw()` runs again at the frame.
    #[default]
    Draw,
    /// The layer starts over at the frame.
    Restart,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ParamKind {
    Number {
        default: f64,
        min: f64,
        max: f64,
        step: Option<f64>,
        /// The default and the step (when given) are whole numbers.
        integer: bool,
    },
    /// `#rrggbb` or `#rrggbbaa`.
    Color {
        default: String,
    },
    Bool {
        default: bool,
    },
    Choice {
        default: String,
        choices: Vec<String>,
    },
    /// Any string.
    Text {
        default: String,
    },
}

/// A parameter's value, as scripts read it from `params`.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
    Number(f64),
    /// A color or a choice.
    Text(String),
    Bool(bool),
}

impl ParamValue {
    pub fn to_json(&self) -> Json {
        match self {
            ParamValue::Number(v) => {
                serde_json::Number::from_f64(*v).map_or(Json::Null, Json::Number)
            }
            ParamValue::Text(s) => Json::String(s.clone()),
            ParamValue::Bool(b) => Json::Bool(*b),
        }
    }
}

impl ParamDecl {
    pub fn default_value(&self) -> ParamValue {
        match &self.kind {
            ParamKind::Number { default, .. } => ParamValue::Number(*default),
            ParamKind::Color { default }
            | ParamKind::Choice { default, .. }
            | ParamKind::Text { default } => ParamValue::Text(default.clone()),
            ParamKind::Bool { default } => ParamValue::Bool(*default),
        }
    }

    /// Clamps a number to the range, rounding integer parameters.
    pub fn clamp(&self, v: f64) -> f64 {
        match &self.kind {
            ParamKind::Number {
                min, max, integer, ..
            } => {
                let v = v.clamp(*min, *max);
                if *integer { v.round() } else { v }
            }
            _ => v,
        }
    }

    /// The value for a stored project value: the stored one when it fits
    /// the declaration (numbers clamped to the range), else the default.
    pub fn value_for(&self, stored: Option<&Json>) -> ParamValue {
        let Some(stored) = stored else {
            return self.default_value();
        };
        let fits = match (&self.kind, stored) {
            (ParamKind::Number { .. }, Json::Number(n)) => {
                n.as_f64().map(|v| ParamValue::Number(self.clamp(v)))
            }
            (ParamKind::Color { .. }, Json::String(s)) if is_color(s) => {
                Some(ParamValue::Text(s.clone()))
            }
            (ParamKind::Choice { choices, .. }, Json::String(s)) if choices.contains(s) => {
                Some(ParamValue::Text(s.clone()))
            }
            (ParamKind::Text { .. }, Json::String(s)) => Some(ParamValue::Text(s.clone())),
            (ParamKind::Bool { .. }, Json::Bool(b)) => Some(ParamValue::Bool(*b)),
            _ => None,
        };
        fits.unwrap_or_else(|| self.default_value())
    }
}

/// The value of every declared parameter for the stored project values.
pub fn resolve(
    decls: &[ParamDecl],
    stored: &BTreeMap<String, Json>,
) -> BTreeMap<String, ParamValue> {
    decls
        .iter()
        .map(|d| (d.name.clone(), d.value_for(stored.get(&d.name))))
        .collect()
}

/// `#rrggbb` or `#rrggbbaa`.
pub fn is_color(s: &str) -> bool {
    s.strip_prefix('#')
        .is_some_and(|h| matches!(h.len(), 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A name that can be a path segment: letters, digits and `_`, not
/// starting with a digit.
pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Reads the `meta` global (`nil` gives the defaults).
pub fn parse_meta(value: Value) -> Result<Meta, String> {
    let mut meta = Meta::default();
    let table = match value {
        Value::Nil => return Ok(meta),
        Value::Table(t) => t,
        other => return Err(format!("meta must be a table, not a {}", other.type_name())),
    };
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| e.to_string())?;
        let Value::String(key) = key else {
            return Err("meta: keys must be names".into());
        };
        let key = key.to_string_lossy();
        let at = |what: &str| format!("meta.{key}: {what}");
        let word = |choices: &[&str]| -> Result<String, String> {
            match &value {
                Value::String(s) if choices.contains(&s.to_string_lossy().as_str()) => {
                    Ok(s.to_string_lossy())
                }
                _ => Err(at(&format!("must be {}", quoted(choices)))),
            }
        };
        let flag = || match value {
            Value::Boolean(b) => Ok(b),
            _ => Err(at("must be true or false")),
        };
        match key.as_str() {
            "name" => match &value {
                Value::String(s) => meta.name = Some(s.to_string_lossy()),
                _ => return Err(at("must be a string")),
            },
            "mode" => {
                meta.mode = match word(&["vector", "pixel"])?.as_str() {
                    "pixel" => Mode::Pixel,
                    _ => Mode::Vector,
                }
            }
            "resolution" => meta.resolution = Some(resolution(&value).map_err(|e| at(&e))?),
            "filter" => {
                meta.filter = Some(match word(&["nearest", "smooth"])?.as_str() {
                    "smooth" => Filter::Smooth,
                    _ => Filter::Nearest,
                })
            }
            "fit" => {
                meta.fit = match word(&["stretch", "contain", "cover"])?.as_str() {
                    "contain" => Fit::Contain,
                    "cover" => Fit::Cover,
                    _ => Fit::Stretch,
                }
            }
            "seek" => {
                meta.seek = match word(&["reset", "resimulate"])?.as_str() {
                    "resimulate" => SeekMode::Resimulate,
                    _ => SeekMode::Reset,
                }
            }
            "origin" => {
                meta.origin = match word(&["center", "topleft"])?.as_str() {
                    "center" => Origin::Center,
                    _ => Origin::TopLeft,
                }
            }
            "edges" => {
                meta.edges = match word(&["wrap", "clip"])?.as_str() {
                    "wrap" => Edges::Wrap,
                    _ => Edges::Clip,
                }
            }
            "persist" => meta.persist = flag()?,
            "palette" => meta.palette = flag()?,
            _ => return Err(format!("meta.{key} isn't a meta field")),
        }
    }
    Ok(meta)
}

fn quoted(choices: &[&str]) -> String {
    let q: Vec<String> = choices.iter().map(|c| format!("\"{c}\"")).collect();
    q.join(" or ")
}

fn resolution(value: &Value) -> Result<[u32; 2], String> {
    let msg = || format!("must be {{width, height}}, each 1…{MAX_RESOLUTION}");
    let Value::Table(t) = value else {
        return Err(msg());
    };
    if t.raw_len() != 2 {
        return Err(msg());
    }
    let side = |i: usize| -> Result<u32, String> {
        let v: f64 = t.raw_get(i).map_err(|_| msg())?;
        if v.fract() == 0.0 && (1.0..=f64::from(MAX_RESOLUTION)).contains(&v) {
            Ok(v as u32)
        } else {
            Err(msg())
        }
    };
    Ok([side(1)?, side(2)?])
}

/// Reads the `params` global (`nil` declares none). The result is in the
/// order the names first appear in `source` after `params`, so the inspector
/// lists them as written; Lua tables have no order.
pub fn parse_params(value: Value, source: &str) -> Result<Vec<ParamDecl>, String> {
    let table = match value {
        Value::Nil => return Ok(Vec::new()),
        Value::Table(t) => t,
        other => {
            return Err(format!(
                "params must be a table, not a {}",
                other.type_name()
            ));
        }
    };
    let mut decls = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair.map_err(|e| e.to_string())?;
        let name = match key {
            Value::String(s) if is_identifier(&s.to_string_lossy()) => s.to_string_lossy(),
            _ => return Err("params: every key must be a name (letters, digits, _)".into()),
        };
        let (kind, on_change) = parse_param(&value).map_err(|e| format!("params.{name}: {e}"))?;
        decls.push(ParamDecl {
            name,
            kind,
            on_change,
        });
    }
    let positions = source_order(source);
    decls.sort_by(|a, b| {
        let pos = |d: &ParamDecl| positions.get(&d.name).copied().unwrap_or(usize::MAX);
        pos(a).cmp(&pos(b)).then_with(|| a.name.cmp(&b.name))
    });
    Ok(decls)
}

fn parse_param(value: &Value) -> Result<(ParamKind, OnChange), String> {
    let Value::Table(t) = value else {
        return Err("must be a table like {default, min = …, max = …}".into());
    };
    let mut ty: Option<String> = None;
    let mut min = None;
    let mut max = None;
    let mut step = None;
    let mut choices: Option<Vec<String>> = None;
    let mut on_change = OnChange::Draw;
    for pair in t.clone().pairs::<Value, Value>() {
        let (key, v) = pair.map_err(|e| e.to_string())?;
        let key = match key {
            Value::Integer(1) => continue,
            Value::Number(1.0) => continue,
            Value::String(s) => s.to_string_lossy(),
            _ => return Err("only the default (first) value may be unnamed".into()),
        };
        let number = || match v {
            Value::Integer(i) => Ok(i as f64),
            Value::Number(n) if n.is_finite() => Ok(n),
            _ => Err(format!("{key} must be a number")),
        };
        match key.as_str() {
            "type" => match &v {
                Value::String(s) => ty = Some(s.to_string_lossy()),
                _ => return Err("type must be a string".into()),
            },
            "min" => min = Some(number()?),
            "max" => max = Some(number()?),
            "step" => step = Some(number()?),
            "choices" => choices = Some(string_list(&v)?),
            "on_change" => {
                on_change = match &v {
                    Value::String(s) if *s.to_string_lossy() == *"draw" => OnChange::Draw,
                    Value::String(s) if *s.to_string_lossy() == *"restart" => OnChange::Restart,
                    _ => return Err("on_change must be \"draw\" or \"restart\"".into()),
                }
            }
            _ => return Err(format!("{key} isn't a param field")),
        }
    }
    let default: Value = t.raw_get(1).map_err(|e| e.to_string())?;
    let inferred = match (&default, &choices) {
        (Value::Integer(_) | Value::Number(_), _) => "number",
        (Value::Boolean(_), _) => "bool",
        (Value::String(_), Some(_)) => "choice",
        (Value::String(s), None) if is_color(&s.to_string_lossy()) => "color",
        (Value::String(_), None) => "text",
        (Value::Nil, _) => return Err("needs a default as its first value".into()),
        (other, _) => return Err(format!("a {} default isn't supported", other.type_name())),
    };
    let ty = ty.unwrap_or_else(|| inferred.to_string());
    let numeric_only = |what: &str, given: bool| {
        if given && ty != "number" {
            Err(format!("{what} only applies to numbers"))
        } else {
            Ok(())
        }
    };
    numeric_only("min", min.is_some())?;
    numeric_only("max", max.is_some())?;
    numeric_only("step", step.is_some())?;
    if choices.is_some() && ty != "choice" {
        return Err("choices only applies to type = \"choice\"".into());
    }
    let kind = match (ty.as_str(), default) {
        ("number", Value::Integer(i)) => number_param(NumberDecl {
            default: i as f64,
            min,
            max,
            step,
            whole: Whole::Infer,
        }),
        ("number", Value::Number(default)) => number_param(NumberDecl {
            default,
            min,
            max,
            step,
            whole: Whole::Infer,
        }),
        ("bool", Value::Boolean(default)) => Ok(ParamKind::Bool { default }),
        ("color", Value::String(s)) => color_param(s.to_string_lossy()),
        ("choice", Value::String(s)) => {
            let choices = choices.ok_or("needs choices = {\"a\", \"b\", …}")?;
            choice_param(s.to_string_lossy(), choices)
        }
        ("text", Value::String(s)) => Ok(ParamKind::Text {
            default: s.to_string_lossy(),
        }),
        ("number" | "bool" | "color" | "choice" | "text", d) => Err(format!(
            "a {} default doesn't fit type = \"{ty}\"",
            d.type_name()
        )),
        _ => Err(format!(
            "type must be \"number\", \"bool\", \"color\", \"choice\" or \"text\", not \"{ty}\""
        )),
    }?;
    Ok((kind, on_change))
}

/// Whether a number param holds whole numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Whole {
    /// When its default and its step (if given) are: a Lua `params` entry.
    Infer,
    /// Always, and its min, max, default and step must be whole: a
    /// manifest's `type = "integer"`.
    Required,
    /// Never: a manifest's `type = "number"`.
    No,
}

/// A number param's declaration, from Lua `params` or a filter manifest,
/// before it's checked.
#[derive(Clone, Copy, Debug)]
pub struct NumberDecl {
    pub default: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub whole: Whole,
}

/// Checks a number param's declaration. Every declarer goes through this,
/// so a rule for numbers exists once.
pub fn number_param(d: NumberDecl) -> Result<ParamKind, String> {
    let NumberDecl {
        default,
        min,
        max,
        step,
        whole,
    } = d;
    if !default.is_finite() {
        return Err("the default must be a finite number".into());
    }
    let (min, max) = (
        min.unwrap_or(f64::NEG_INFINITY),
        max.unwrap_or(f64::INFINITY),
    );
    if min.is_nan() || max.is_nan() {
        return Err("min and max must be numbers".into());
    }
    if min > max {
        return Err("min is above max".into());
    }
    if !(min..=max).contains(&default) {
        return Err(format!("the default {default} is outside {min}…{max}"));
    }
    if step.is_some_and(|s| !(s > 0.0 && s.is_finite())) {
        return Err("step must be above 0".into());
    }
    let is_whole = |v: f64| v.fract() == 0.0;
    let integer = match whole {
        Whole::Infer => is_whole(default) && step.is_none_or(is_whole),
        Whole::Required => {
            if [min, max, default]
                .iter()
                .any(|v| v.is_finite() && !is_whole(*v))
            {
                return Err("an integer param's min, max and default are whole numbers".into());
            }
            if step.is_some_and(|s| !is_whole(s)) {
                return Err("an integer param's step is a whole number".into());
            }
            true
        }
        Whole::No => false,
    };
    Ok(ParamKind::Number {
        default,
        min,
        max,
        step,
        integer,
    })
}

/// Checks a color param's default.
pub fn color_param(default: String) -> Result<ParamKind, String> {
    if is_color(&default) {
        Ok(ParamKind::Color { default })
    } else {
        Err(format!(
            "the default \"{default}\" isn't a color like #rrggbb or #rrggbbaa"
        ))
    }
}

/// Checks a choice param's default against its choices.
pub fn choice_param(default: String, choices: Vec<String>) -> Result<ParamKind, String> {
    if choices.is_empty() {
        return Err("needs at least one choice".into());
    }
    if !choices.contains(&default) {
        return Err(format!(
            "the default \"{default}\" isn't one of the choices"
        ));
    }
    Ok(ParamKind::Choice { default, choices })
}

fn string_list(v: &Value) -> Result<Vec<String>, String> {
    let msg = || "choices must be a list of strings".to_string();
    let Value::Table(t) = v else {
        return Err(msg());
    };
    let list: Vec<String> = t
        .clone()
        .sequence_values::<Value>()
        .map(|v| match v {
            Ok(Value::String(s)) => Ok(s.to_string_lossy()),
            _ => Err(msg()),
        })
        .collect::<Result<_, _>>()?;
    if list.is_empty() {
        return Err(msg());
    }
    Ok(list)
}

/// Where each `name =` first appears after the first `params =` in the
/// source, by name.
fn source_order(source: &str) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let tokens = assignments(source);
    let Some(start) = tokens.iter().position(|(_, name)| *name == "params") else {
        return out;
    };
    for (pos, name) in &tokens[start + 1..] {
        out.entry(name.to_string()).or_insert(*pos);
    }
    out
}

/// Every `identifier =` (not `==`) in the source, with its byte offset.
fn assignments(source: &str) -> Vec<(usize, &str)> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let mut j = i;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            let assigns = bytes.get(j) == Some(&b'=') && bytes.get(j + 1) != Some(&b'=');
            let preceded_by_dot = start > 0 && bytes[start - 1] == b'.';
            if assigns && !preceded_by_dot {
                out.push((start, &source[start..i]));
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Declared parameters plus `meta`: what a loaded script declares.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub meta: Meta,
    pub params: Vec<ParamDecl>,
}

/// Reads `meta` and `params` from a state's globals after the chunk ran.
pub fn read(globals: &Table, source: &str) -> Result<Info, String> {
    let meta = parse_meta(globals.get("meta").map_err(|e| e.to_string())?)?;
    let params = parse_params(globals.get("params").map_err(|e| e.to_string())?, source)?;
    Ok(Info { meta, params })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;
    use serde_json::json;

    fn info(source: &str) -> Result<Info, String> {
        let lua = Lua::new();
        lua.load(source).exec().unwrap();
        read(&lua.globals(), source)
    }

    fn params(source: &str) -> Vec<ParamDecl> {
        info(source).unwrap().params
    }

    #[test]
    fn nothing_declared_gives_defaults() {
        assert_eq!(info("x = 1").unwrap(), Info::default());
    }

    #[test]
    fn meta_fields() {
        let i = info(
            r#"meta = { name = "P", mode = "pixel", resolution = {480, 270}, filter = "smooth",
                fit = "cover", seek = "resimulate", origin = "center", edges = "wrap", persist = true,
                palette = true }"#,
        )
        .unwrap();
        assert_eq!(
            i.meta,
            Meta {
                name: Some("P".into()),
                mode: Mode::Pixel,
                resolution: Some([480, 270]),
                filter: Some(Filter::Smooth),
                fit: Fit::Cover,
                seek: SeekMode::Resimulate,
                origin: Origin::Center,
                edges: Edges::Wrap,
                persist: true,
                palette: true,
            }
        );
    }

    #[test]
    fn filter_defaults_by_mode() {
        let filter = |src: &str| info(src).unwrap().meta.filter();
        assert_eq!(filter("x = 1"), Filter::Smooth);
        assert_eq!(filter("meta = { mode = 'pixel' }"), Filter::Nearest);
        assert_eq!(filter("meta = { filter = 'nearest' }"), Filter::Nearest);
        assert_eq!(
            filter("meta = { mode = 'pixel', filter = 'smooth' }"),
            Filter::Smooth
        );
        assert_eq!(info("x = 1").unwrap().meta.fit, Fit::Stretch);
    }

    #[test]
    fn meta_mistakes_are_errors() {
        for (src, expect) in [
            (
                "meta = { mode = 'raster' }",
                "meta.mode: must be \"vector\" or \"pixel\"",
            ),
            ("meta = { colour = 1 }", "meta.colour isn't a meta field"),
            (
                "meta = { fit = 'tile' }",
                "meta.fit: must be \"stretch\" or \"contain\" or \"cover\"",
            ),
            ("meta = { resolution = {0, 10} }", "meta.resolution"),
            ("meta = { resolution = {10} }", "meta.resolution"),
            (
                "meta = { persist = 1 }",
                "meta.persist: must be true or false",
            ),
            ("meta = 3", "meta must be a table"),
        ] {
            let e = info(src).unwrap_err();
            assert!(e.contains(expect), "{src}: {e}");
        }
    }

    #[test]
    fn param_types_are_inferred() {
        let p = params(
            r##"params = {
              count = {200, min = 1, max = 5000},
              speed = {1.5, min = 0, max = 10, step = 0.1},
              color = {"#ff0080", type = "color"},
              trails = {true},
              shape = {"circle", choices = {"circle", "square"}},
              steps = {4, step = 0.5},
              tint = {"#00ff0080"},
              title = {"Hello"},
              tag = {"#ff0080", type = "text"},
            }"##,
        );
        let kinds: BTreeMap<_, _> = p.iter().map(|d| (d.name.as_str(), &d.kind)).collect();
        assert_eq!(
            kinds["count"],
            &ParamKind::Number {
                default: 200.0,
                min: 1.0,
                max: 5000.0,
                step: None,
                integer: true
            }
        );
        assert!(matches!(
            kinds["speed"],
            ParamKind::Number {
                integer: false,
                step: Some(_),
                ..
            }
        ));
        assert!(
            matches!(kinds["steps"], ParamKind::Number { integer: false, .. }),
            "fractional step"
        );
        assert_eq!(
            kinds["color"],
            &ParamKind::Color {
                default: "#ff0080".into()
            }
        );
        assert_eq!(
            kinds["tint"],
            &ParamKind::Color {
                default: "#00ff0080".into()
            }
        );
        assert_eq!(kinds["trails"], &ParamKind::Bool { default: true });
        let text = |s: &str| ParamKind::Text { default: s.into() };
        assert_eq!(kinds["title"], &text("Hello"), "not a color: text");
        assert_eq!(kinds["tag"], &text("#ff0080"), "type = \"text\" wins");
        assert_eq!(
            kinds["shape"],
            &ParamKind::Choice {
                default: "circle".into(),
                choices: vec!["circle".into(), "square".into()]
            }
        );
    }

    #[test]
    fn on_change_defaults_to_draw() {
        let p = params(
            "params = { a = {1}, b = {1, on_change = 'restart'}, c = {1, on_change = 'draw'} }",
        );
        let got: Vec<_> = p.iter().map(|d| (d.name.as_str(), d.on_change)).collect();
        assert_eq!(
            got,
            [
                ("a", OnChange::Draw),
                ("b", OnChange::Restart),
                ("c", OnChange::Draw)
            ]
        );
    }

    #[test]
    fn params_keep_source_order() {
        let p = params(
            "local speed = 3\nparams = {\n  zeta = {1},\n  alpha = {true},\n  speed = {2, min = 0},\n}",
        );
        let names: Vec<_> = p.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["zeta", "alpha", "speed"]);
    }

    #[test]
    fn param_mistakes_are_errors() {
        for (src, expect) in [
            (
                "params = { a = {5, min = 10} }",
                "params.a: the default 5 is outside 10",
            ),
            ("params = { a = {1, min = 3, max = 2} }", "min is above max"),
            ("params = { a = {'red', type = 'color'} }", "isn't a color"),
            ("params = { a = {1, type = 'text'} }", "doesn't fit"),
            (
                "params = { a = {'x', choices = {'y'}} }",
                "isn't one of the choices",
            ),
            (
                "params = { a = {true, min = 0} }",
                "min only applies to numbers",
            ),
            (
                "params = { a = {1, colour = 2} }",
                "colour isn't a param field",
            ),
            ("params = { a = {} }", "needs a default"),
            ("params = { a = 3 }", "must be a table"),
            ("params = { a = {1, type = 'color'} }", "doesn't fit"),
            ("params = { a = {1, step = 0} }", "step must be above 0"),
            ("params = { [1] = {1} }", "every key must be a name"),
            (
                "params = { a = {1, on_change = 'reset'} }",
                "on_change must be \"draw\" or \"restart\"",
            ),
        ] {
            let e = info(src).unwrap_err();
            assert!(e.contains(expect), "{src}: {e}");
        }
    }

    #[test]
    fn stored_values_are_used_when_they_fit() {
        let p = params(
            r##"params = { n = {5, min = 0, max = 10}, c = {"#ffffff"}, b = {false},
                 s = {"a", choices = {"a", "b"}}, t = {"hi"} }"##,
        );
        let stored: BTreeMap<String, Json> = [
            ("n", json!(12.4)),
            ("c", json!("#000000")),
            ("b", json!("yes")),
            ("s", json!("z")),
            ("t", json!("any text")),
            ("gone", json!(1)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let v = resolve(&p, &stored);
        assert_eq!(v["n"], ParamValue::Number(10.0), "clamped");
        assert_eq!(v["c"], ParamValue::Text("#000000".into()));
        assert_eq!(v["b"], ParamValue::Bool(false), "wrong type: default");
        assert_eq!(
            v["s"],
            ParamValue::Text("a".into()),
            "not a choice: default"
        );
        assert_eq!(v["t"], ParamValue::Text("any text".into()));
        assert!(!v.contains_key("gone"));
        let only_n = resolve(&p[..1], &BTreeMap::from([("n".to_string(), json!(3.6))]));
        assert_eq!(only_n["n"], ParamValue::Number(4.0), "integer rounding");
    }
}
