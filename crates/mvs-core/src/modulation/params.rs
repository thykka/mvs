//! The modulatable parameters: every number field of a layer, with the range
//! its effective value is clamped to and a default amount for new modulators.
//! The inspector takes its field ranges from here too, so the two agree.

use crate::project::{Content, Layer, MAX_EFFECT_SIZE, MAX_TEXT_SIZE};

/// A modulatable parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Param {
    pub path: &'static str,
    pub min: f64,
    pub max: f64,
    /// Effective values are rounded after clamping.
    pub integer: bool,
    /// The amount a new modulator starts with, in stored units.
    pub default_amount: f64,
}

impl Param {
    /// Clamps to the range, then rounds integer parameters.
    pub fn clamp(&self, v: f64) -> f64 {
        let v = v.clamp(self.min, self.max);
        if self.integer { v.round() } else { v }
    }

    /// A script's number parameter, with the range it declares. Its path
    /// isn't static, so it's empty; callers keep the path.
    pub fn script(min: f64, max: f64, integer: bool) -> Self {
        let span = max - min;
        let default_amount = if span.is_finite() && span > 0.0 {
            span / 4.0
        } else {
            1.0
        };
        Self {
            path: "",
            min,
            max,
            integer,
            default_amount,
        }
    }

    /// The range, unless it's unbounded on both ends.
    pub fn range(&self) -> Option<std::ops::RangeInclusive<f64>> {
        (self.min.is_finite() || self.max.is_finite()).then_some(self.min..=self.max)
    }
}

const INF: f64 = f64::INFINITY;

const fn p(path: &'static str, min: f64, max: f64, default_amount: f64) -> Param {
    Param {
        path,
        min,
        max,
        integer: false,
        default_amount,
    }
}

/// Parameters every layer has.
const COMMON: &[Param] = &[
    p("compositing.opacity", 0.0, 1.0, 0.5),
    p("compositing.transform.x", -INF, INF, 100.0),
    p("compositing.transform.y", -INF, INF, 100.0),
    p("compositing.transform.scale_x", -INF, INF, 0.25),
    p("compositing.transform.scale_y", -INF, INF, 0.25),
    p("compositing.transform.rotation", -INF, INF, 30.0),
    p("compositing.transform.anchor_x", -INF, INF, 0.1),
    p("compositing.transform.anchor_y", -INF, INF, 0.1),
];

const IMAGE: &[Param] = &[
    p("content.blur", 0.0, MAX_EFFECT_SIZE, 20.0),
    p("content.dim", 0.0, 1.0, 0.3),
];

const TEXT: &[Param] = &[
    p("content.size", 1.0, MAX_TEXT_SIZE, 20.0),
    p("content.line_height", 0.1, 10.0, 0.2),
    p("content.offset_x", -INF, INF, 50.0),
    p("content.offset_y", -INF, INF, 50.0),
    p("content.outline.width", 0.0, MAX_EFFECT_SIZE, 4.0),
    p("content.shadow.x", -MAX_EFFECT_SIZE, MAX_EFFECT_SIZE, 10.0),
    p("content.shadow.y", -MAX_EFFECT_SIZE, MAX_EFFECT_SIZE, 10.0),
    p("content.shadow.blur", 0.0, MAX_EFFECT_SIZE, 10.0),
];

/// The modulatable parameters of a layer with this content.
/// A filter layer has no transform (`features/filter-layers.md` → Data
/// model), so only its opacity, the mix, is modulatable besides its params.
pub fn all(content: &Content) -> impl Iterator<Item = &'static Param> {
    let (common, own): (&[Param], &[Param]) = match content {
        Content::Image(_) | Content::Video(_) => (COMMON, IMAGE),
        Content::Text(_) => (COMMON, TEXT),
        Content::Script(_) | Content::Shader(_) => (COMMON, &[]),
        Content::Filter(_) => (&COMMON[..1], &[]),
    };
    common.iter().chain(own)
}

/// The name of the script or filter parameter at `path`
/// (`content.params.<name>`). Scripts and filters declare their parameters,
/// so every such path of a script or filter layer can be modulated: the
/// renderer applies the declared range and ignores a modulator on a name
/// that isn't declared as a number.
pub fn script_param<'p>(content: &Content, path: &'p str) -> Option<&'p str> {
    let name = path.strip_prefix("content.params.")?;
    let mut chars = name.chars();
    let ident = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    let declares = matches!(
        content,
        Content::Script(_) | Content::Filter(_) | Content::Shader(_)
    );
    (declares && ident).then_some(name)
}

/// The parameter at `path`, if a layer with this content can modulate it.
/// Script parameters aren't listed here; see [`script_param`].
pub fn find(content: &Content, path: &str) -> Option<&'static Param> {
    all(content).find(|p| p.path == path)
}

/// The stored value at `path`, for any path [`find`] knows.
pub fn slot<'a>(layer: &'a mut Layer, path: &str) -> Option<&'a mut f64> {
    let c = &mut layer.compositing;
    let tr = &mut c.transform;
    let common = match path {
        "compositing.opacity" => Some(&mut c.opacity),
        "compositing.transform.x" => Some(&mut tr.x),
        "compositing.transform.y" => Some(&mut tr.y),
        "compositing.transform.scale_x" => Some(&mut tr.scale_x),
        "compositing.transform.scale_y" => Some(&mut tr.scale_y),
        "compositing.transform.rotation" => Some(&mut tr.rotation),
        "compositing.transform.anchor_x" => Some(&mut tr.anchor_x),
        "compositing.transform.anchor_y" => Some(&mut tr.anchor_y),
        _ => None,
    };
    if common.is_some() {
        return common;
    }
    match &mut layer.content {
        Content::Image(img) => match path {
            "content.blur" => Some(&mut img.blur),
            "content.dim" => Some(&mut img.dim),
            _ => None,
        },
        Content::Text(t) => match path {
            "content.size" => Some(&mut t.size),
            "content.line_height" => Some(&mut t.line_height),
            "content.offset_x" => Some(&mut t.offset_x),
            "content.offset_y" => Some(&mut t.offset_y),
            "content.outline.width" => Some(&mut t.outline.width),
            "content.shadow.x" => Some(&mut t.shadow.x),
            "content.shadow.y" => Some(&mut t.shadow.y),
            "content.shadow.blur" => Some(&mut t.shadow.blur),
            _ => None,
        },
        Content::Video(v) => match path {
            "content.blur" => Some(&mut v.blur),
            "content.dim" => Some(&mut v.dim),
            _ => None,
        },
        Content::Script(_) | Content::Filter(_) | Content::Shader(_) => None,
    }
}

/// The stored value at `path`.
pub fn value(layer: &Layer, path: &str) -> Option<f64> {
    // Layers are small; this is for the UI and tests, not per-frame work.
    slot(&mut layer.clone(), path).map(|v| *v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{ImageContent, LayerId, ScriptContent, TextContent};

    fn layers() -> [Layer; 3] {
        [
            Content::Image(ImageContent::default()),
            Content::Text(TextContent::default()),
            Content::Script(ScriptContent::default()),
        ]
        .map(|c| Layer::new(LayerId(1), "", 1, c))
    }

    #[test]
    fn every_listed_param_has_a_slot_that_matches_its_json() {
        for layer in layers() {
            let json = serde_json::to_value(&layer).unwrap();
            for p in all(&layer.content) {
                let stored = p.path.split('.').try_fold(&json, |v, k| v.get(k));
                let stored = stored.and_then(|v| v.as_f64());
                assert_eq!(value(&layer, p.path), stored, "{}", p.path);
                assert!(stored.is_some(), "{} isn't a number in the JSON", p.path);
                assert!(p.min < p.max && p.default_amount > 0.0, "{}", p.path);
            }
        }
    }

    #[test]
    fn unknown_paths_have_no_slot() {
        let [img, text, _] = layers();
        assert!(find(&img.content, "content.size").is_none());
        assert!(value(&img, "content.size").is_none());
        assert!(value(&text, "content.blur").is_none());
        assert!(value(&text, "compositing.blend").is_none());
    }

    #[test]
    fn script_params_by_path() {
        let [img, _, script] = layers();
        assert_eq!(
            script_param(&script.content, "content.params.count"),
            Some("count")
        );
        assert_eq!(script_param(&script.content, "content.params.a.b"), None);
        assert_eq!(script_param(&script.content, "content.params."), None);
        assert_eq!(script_param(&img.content, "content.params.count"), None);
        let p = Param::script(0.0, 8.0, true);
        assert_eq!((p.clamp(9.4), p.default_amount), (8.0, 2.0));
        assert_eq!(Param::script(-INF, INF, false).default_amount, 1.0);
    }

    #[test]
    fn clamping_and_integer_rounding() {
        let opacity = find(&layers()[0].content, "compositing.opacity").unwrap();
        assert_eq!(opacity.clamp(1.4), 1.0);
        assert_eq!(opacity.clamp(-0.2), 0.0);
        assert_eq!(opacity.clamp(0.42), 0.42);
        let int = Param {
            integer: true,
            ..p("x", 1.0, 10.0, 1.0)
        };
        assert_eq!(int.clamp(3.6), 4.0);
        assert_eq!(int.clamp(12.7), 10.0);
        assert_eq!(int.clamp(-5.0), 1.0);
    }
}
