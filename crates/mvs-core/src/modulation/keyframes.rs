//! Keyframes (`features/keyframes.md`): a layer parameter, or a modulator's
//! `amount` or source `rate`, animated by hand with keys placed on project beats.
//!
//! - [`Key`] is the stored data, in sorted lists per path in
//!   `Layer::keyframes`.
//! - [`kind`] says which paths can be keyed and with what values.
//! - [`value_at`] evaluates a path's keys at a frame, and [`resolve`] sets a
//!   layer's keyed parameters to their values at a frame, before modulation.
//!   A keyed rate isn't a value but the source's clock ([`super::rate`]).

use std::fmt;

use serde::{Deserialize, Serialize};

use super::params::{self, Param};
use super::{Easing, MIN_RATE, rate};
use crate::color;
use crate::project::{Content, Layer, Project};
use crate::time::frame_containing;

/// One key of a path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    /// Project beats (`Tempo::beat_at`); negative before the first beat.
    pub beat: f64,
    pub value: KeyValue,
    /// Shapes the segment from this key to the next one.
    pub ease: Ease,
}

/// A key's value: its JSON form is the parameter's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum KeyValue {
    Number(f64),
    Bool(bool),
    /// `#rrggbb` or `#rrggbbaa`.
    Color(String),
}

impl KeyValue {
    pub fn as_number(&self) -> Option<f64> {
        match self {
            KeyValue::Number(v) => Some(*v),
            _ => None,
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            KeyValue::Number(_) => "a number",
            KeyValue::Bool(_) => "a bool",
            KeyValue::Color(_) => "a color",
        }
    }

    fn same_type(&self, other: &KeyValue) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// How a segment moves from its key's value to the next key's: `hold`, or
/// one of the modulation curve's easings, stored by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Ease {
    /// Keep this key's value until the next key's frame.
    Hold,
    Eased(Easing),
}

impl Ease {
    /// The default for new keys.
    pub const LINEAR: Ease = Ease::Eased(Easing::Linear);

    /// `hold`, then the 31 easings.
    pub fn all() -> Vec<Ease> {
        std::iter::once(Ease::Hold)
            .chain(Easing::all().into_iter().map(Ease::Eased))
            .collect()
    }
}

impl fmt::Display for Ease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ease::Hold => f.write_str("hold"),
            Ease::Eased(e) => e.fmt(f),
        }
    }
}

impl From<Ease> for String {
    fn from(e: Ease) -> String {
        e.to_string()
    }
}

impl TryFrom<String> for Ease {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        if name == "hold" {
            Ok(Ease::Hold)
        } else {
            Easing::try_from(name).map(Ease::Eased)
        }
    }
}

/// What a keyable path holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// A number or integer parameter, clamped to its range.
    Number(Param),
    Bool,
    Color,
    /// A script parameter: the script declares its type and range, so the
    /// keys only need to agree with each other here. The runtime ignores keys
    /// whose type the script doesn't declare.
    Script,
    /// A modulator's `amount`, unbounded.
    Amount,
    /// An LFO's or random source's `rate` in beats, at least
    /// [`MIN_RATE`]; interpolated in log space ([`super::rate`]).
    Rate,
}

/// Bool parameters every layer has.
const COMMON_BOOLS: &[&str] = &["enabled", "compositing.clip"];
const TEXT_BOOLS: &[&str] = &[
    "content.italic",
    "content.outline.enabled",
    "content.shadow.enabled",
];
const TEXT_COLORS: &[&str] = &[
    "content.color",
    "content.outline.color",
    "content.shadow.color",
];

/// The parameter path of a modulator field path
/// (`modulation.<path>.amount` or `modulation.<path>.source.rate`), with the
/// field's name.
pub fn modulator_field(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix("modulation.")?;
    if let Some(param) = rest.strip_suffix(".source.rate") {
        return Some((param, "source.rate"));
    }
    let (param, field) = rest.rsplit_once('.')?;
    Some((param, field))
}

/// The path of a modulator's keyed `amount`.
pub fn amount_path(param: &str) -> String {
    format!("modulation.{param}.amount")
}

/// What `path` holds, if it can be keyed on `layer`. A modulator's amount
/// is keyable while the layer has that modulator, and its rate while its
/// source is an LFO or random.
pub fn kind(layer: &Layer, path: &str) -> Option<Kind> {
    let content = &layer.content;
    if let Some((param, field)) = modulator_field(path) {
        let m = layer.modulation.get(param)?;
        return match field {
            "amount" => Some(Kind::Amount),
            "source.rate" => rate::source_rate(&m.source).map(|_| Kind::Rate),
            _ => None,
        };
    }
    if let Some(p) = params::find(content, path) {
        return Some(Kind::Number(*p));
    }
    if params::script_param(content, path).is_some() {
        return Some(Kind::Script);
    }
    let text = matches!(content, Content::Text(_));
    if COMMON_BOOLS.contains(&path) || text && TEXT_BOOLS.contains(&path) {
        return Some(Kind::Bool);
    }
    (text && TEXT_COLORS.contains(&path)).then_some(Kind::Color)
}

/// Checks a path's keys against what the path holds: values of the right
/// type, finite beats in increasing order. Two keys landing on one frame
/// depend on the tempo, so the command checks that ([`check_frames`]).
pub fn validate(layer: &Layer, path: &str, keys: &[Key]) -> Result<(), String> {
    let Some(kind) = kind(layer, path) else {
        return Err(format!("{path} can't be keyed"));
    };
    let Some(first) = keys.first() else {
        return Err(format!("{path} has an empty key list"));
    };
    for (i, key) in keys.iter().enumerate() {
        if !key.beat.is_finite() {
            return Err(format!("{path}: key beats must be finite numbers"));
        }
        if i > 0 && key.beat <= keys[i - 1].beat {
            return Err(format!("{path}: keys must be sorted by beat, one per beat"));
        }
        let ok = match (&kind, &key.value) {
            (Kind::Number(_) | Kind::Amount, KeyValue::Number(v)) => v.is_finite(),
            (Kind::Rate, KeyValue::Number(v)) => v.is_finite() && *v > 0.0,
            (Kind::Bool, KeyValue::Bool(_)) => true,
            (Kind::Color, KeyValue::Color(c)) => color::parse_hex(c).is_some(),
            (Kind::Script, v) => {
                v.same_type(&first.value)
                    && match v {
                        KeyValue::Number(n) => n.is_finite(),
                        KeyValue::Color(c) => color::parse_hex(c).is_some(),
                        KeyValue::Bool(_) => true,
                    }
            }
            _ => false,
        };
        if !ok {
            let want = match kind {
                Kind::Number(_) | Kind::Amount => "a finite number",
                Kind::Rate => "a positive number of beats",
                Kind::Bool => "a bool",
                Kind::Color => "a #rrggbb or #rrggbbaa color",
                Kind::Script => first.value.type_name(),
            };
            return Err(format!("{path}: key values must be {want}"));
        }
    }
    Ok(())
}

/// The frame a key at `beat` takes effect on: the one containing it.
/// Negative before the project start.
pub fn key_frame(project: &Project, beat: f64) -> i64 {
    frame_containing(project.time_at_beat(beat), project.output.fps.max(1))
}

/// Refuses keys that share a frame at the project's current tempo and fps.
pub fn check_frames(project: &Project, path: &str, keys: &[Key]) -> Result<(), String> {
    let frames: Vec<i64> = keys.iter().map(|k| key_frame(project, k.beat)).collect();
    if frames.windows(2).any(|w| w[0] == w[1]) {
        return Err(format!("{path}: two keys can't share a frame"));
    }
    Ok(())
}

/// Tidies keys as they're entered: numbers clamped to the parameter's
/// range, rates to at least [`MIN_RATE`], and bools always holding.
pub fn normalize(kind: Kind, keys: &mut [Key]) {
    for key in keys {
        match (&kind, &mut key.value) {
            (Kind::Number(p), KeyValue::Number(v)) => *v = p.clamp(*v),
            (Kind::Rate, KeyValue::Number(v)) => *v = v.max(MIN_RATE),
            (_, KeyValue::Bool(_)) => key.ease = Ease::Hold,
            _ => {}
        }
    }
}

/// Blends two key values at eased position `y`. Bools, and values of
/// different types, hold `a`.
fn blend(a: &KeyValue, b: &KeyValue, y: f64) -> KeyValue {
    match (a, b) {
        (KeyValue::Number(a), KeyValue::Number(b)) => KeyValue::Number(a + (b - a) * y),
        (KeyValue::Color(ca), KeyValue::Color(cb)) => {
            match (color::parse_hex(ca), color::parse_hex(cb)) {
                (Some(x), Some(z)) => {
                    let mixed = color::mix_oklab(x.map(f64::from), z.map(f64::from), y);
                    KeyValue::Color(color::to_hex(mixed))
                }
                _ => KeyValue::Color(ca.clone()),
            }
        }
        _ => a.clone(),
    }
}

/// A path's value at frame `n`, unclamped (callers clamp with the
/// parameter's range). Holds before the first key and after the last;
/// between keys, the segment's ease shapes the blend in frame time.
pub fn value_at(keys: &[Key], project: &Project, n: u64) -> Option<KeyValue> {
    let n = n as i64;
    let frame = |k: &Key| key_frame(project, k.beat);
    // The last key at or before `n`. Keys sharing a frame (after a tempo
    // change) resolve to the later one.
    let i = keys.partition_point(|k| frame(k) <= n);
    let (a, b) = match i {
        0 => return keys.first().map(|k| k.value.clone()),
        i if i == keys.len() => return keys.last().map(|k| k.value.clone()),
        i => (&keys[i - 1], &keys[i]),
    };
    let Ease::Eased(easing) = a.ease else {
        return Some(a.value.clone());
    };
    let (fa, fb) = (frame(a), frame(b));
    let x = (n - fa) as f64 / (fb - fa) as f64;
    if x <= 0.0 {
        return Some(a.value.clone());
    }
    Some(blend(&a.value, &b.value, easing.apply(x)))
}

/// A modulator's amount at frame `n`: keyed, or the stored one.
pub fn amount_at(layer: &Layer, param: &str, stored: f64, project: &Project, n: u64) -> f64 {
    if layer.keyframes.is_empty() {
        return stored;
    }
    layer
        .keyframes
        .get(&amount_path(param))
        .and_then(|keys| value_at(keys, project, n))
        .and_then(|v| v.as_number())
        .unwrap_or(stored)
}

/// Sets each keyed parameter of `layer` to its value at frame `n`, clamped
/// to its range. Script parameters are left to the script runtime, which
/// knows their declared types, and modulator amounts to modulation.
pub fn resolve(layer: &mut Layer, project: &Project, n: u64) {
    if layer.keyframes.is_empty() {
        return;
    }
    let keyframes = std::mem::take(&mut layer.keyframes);
    for (path, keys) in &keyframes {
        let Some(kind) = kind(layer, path) else {
            continue;
        };
        let Some(value) = value_at(keys, project, n) else {
            continue;
        };
        match (kind, value) {
            (Kind::Number(p), KeyValue::Number(v)) => {
                if let Some(slot) = params::slot(layer, path) {
                    *slot = p.clamp(v);
                }
            }
            (Kind::Bool, KeyValue::Bool(v)) => {
                if let Some(slot) = bool_slot(layer, path) {
                    *slot = v;
                }
            }
            (Kind::Color, KeyValue::Color(v)) => {
                if let Some(slot) = color_slot(layer, path) {
                    *slot = v;
                }
            }
            _ => {}
        }
    }
    layer.keyframes = keyframes;
}

/// A keyed `enabled` at frame `n`, or the stored one. Script layers keep
/// updating while it's off; only their drawing is skipped.
pub fn enabled_at(layer: &Layer, project: &Project, n: u64) -> bool {
    match layer.keyframes.get("enabled") {
        Some(keys) => match value_at(keys, project, n) {
            Some(KeyValue::Bool(v)) => v,
            _ => layer.enabled,
        },
        None => layer.enabled,
    }
}

/// Whether the layer runs at all: its stored `enabled`, or a keyed one
/// (which turns visibility on and off without stopping a script).
pub fn runs(layer: &Layer) -> bool {
    layer.enabled || layer.keyframes.contains_key("enabled")
}

/// The stored bool at `path`, for the paths [`kind`] lists as bools.
pub fn bool_slot<'a>(layer: &'a mut Layer, path: &str) -> Option<&'a mut bool> {
    match path {
        "enabled" => return Some(&mut layer.enabled),
        "compositing.clip" => return Some(&mut layer.compositing.clip),
        _ => {}
    }
    let Content::Text(t) = &mut layer.content else {
        return None;
    };
    match path {
        "content.italic" => Some(&mut t.italic),
        "content.outline.enabled" => Some(&mut t.outline.enabled),
        "content.shadow.enabled" => Some(&mut t.shadow.enabled),
        _ => None,
    }
}

/// The stored color at `path`, for the paths [`kind`] lists as colors.
pub fn color_slot<'a>(layer: &'a mut Layer, path: &str) -> Option<&'a mut String> {
    let Content::Text(t) = &mut layer.content else {
        return None;
    };
    match path {
        "content.color" => Some(&mut t.color),
        "content.outline.color" => Some(&mut t.outline.color),
        "content.shadow.color" => Some(&mut t.shadow.color),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
