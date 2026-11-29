//! Key rows in the timeline strip (`features/keyframes.md` → Timeline
//! strip): which rows show under each layer, what each keyed path's row is
//! called, the frames that get a diamond, and the value line sampled per
//! pixel column. Drawing is in [`crate::strip`].

use std::collections::BTreeSet;

use eframe::egui::Color32;
use mvs_core::color;
use mvs_core::modulation::keyframes::{self, Key, KeyValue, Kind, key_frame, modulator_field};
use mvs_core::modulation::rate::Clock;
use mvs_core::project::{Layer, LayerId, Project};
use mvs_script::decl::ParamDecl;

/// Amber: keys, in the inspector's key button and the strip's diamonds.
pub const KEY_AMBER: Color32 = Color32::from_rgb(240, 170, 40);

/// A row of the strip under the waveform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// A layer's in/out bar, by index in `project.layers`.
    Layer(usize),
    /// A keyed path of the layer at that index.
    Path(usize, String),
}

impl Row {
    pub fn layer_index(&self) -> usize {
        match self {
            Row::Layer(i) | Row::Path(i, _) => *i,
        }
    }
}

/// The rows under the waveform: each layer, topmost first like the layer
/// list, followed by a row per keyed path while it's expanded. `declared`
/// gives the params a layer declares (`FramePipeline::declarations`).
pub fn rows<'a>(
    project: &Project,
    expanded: &BTreeSet<LayerId>,
    declared: impl Fn(&Layer) -> Option<&'a [ParamDecl]>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    for (i, layer) in project.layers.iter().enumerate().rev() {
        rows.push(Row::Layer(i));
        if expanded.contains(&layer.id) {
            let paths = paths(layer, declared(layer));
            rows.extend(paths.into_iter().map(|p| Row::Path(i, p)));
        }
    }
    rows
}

/// Parameter paths in the inspector's order, with their names there.
const LABELS: &[(&str, &str)] = &[
    ("enabled", "Enabled"),
    ("compositing.opacity", "Opacity"),
    ("compositing.clip", "Clip"),
    ("compositing.transform.x", "X"),
    ("compositing.transform.y", "Y"),
    ("compositing.transform.scale_x", "Scale X"),
    ("compositing.transform.scale_y", "Scale Y"),
    ("compositing.transform.rotation", "Rotation"),
    ("compositing.transform.anchor_x", "Anchor x"),
    ("compositing.transform.anchor_y", "Anchor y"),
    ("content.blur", "Blur"),
    ("content.dim", "Dim"),
    ("content.italic", "Italic"),
    ("content.size", "Size"),
    ("content.line_height", "Line height"),
    ("content.color", "Color"),
    ("content.offset_x", "Offset x"),
    ("content.offset_y", "Offset y"),
    ("content.outline.enabled", "Outline"),
    ("content.outline.width", "Outline width"),
    ("content.outline.color", "Outline color"),
    ("content.shadow.enabled", "Shadow"),
    ("content.shadow.x", "Shadow x"),
    ("content.shadow.y", "Shadow y"),
    ("content.shadow.blur", "Shadow blur"),
    ("content.shadow.color", "Shadow color"),
];

/// Where a path sorts: its parameter in the inspector's order (declared
/// params after the listed ones, in their declaration order; then, by
/// name, any the declarations don't have or all while they aren't known),
/// then the parameter itself before its modulator's amount and rate.
fn order<'a>(declared: Option<&[ParamDecl]>, path: &'a str) -> (usize, &'a str, u8) {
    let (param, field) = match modulator_field(path) {
        Some((param, "amount")) => (param, 1),
        Some((param, _)) => (param, 2),
        None => (path, 0),
    };
    let declared = param
        .strip_prefix("content.params.")
        .zip(declared)
        .and_then(|(name, decls)| decls.iter().position(|p| p.name == name));
    let rank = LABELS
        .iter()
        .position(|(p, _)| *p == param)
        .unwrap_or(LABELS.len() + declared.unwrap_or(usize::MAX - LABELS.len()));
    (rank, param, field)
}

/// A layer's keyed paths in row order, with the params it declares.
pub fn paths(layer: &Layer, declared: Option<&[ParamDecl]>) -> Vec<String> {
    let mut paths: Vec<&String> = layer.keyframes.keys().collect();
    paths.sort_by(|a, b| order(declared, a).cmp(&order(declared, b)));
    paths.into_iter().cloned().collect()
}

/// A parameter's name, as the inspector shows it.
fn param_label(layer: &Layer, param: &str) -> String {
    if param == "compositing.transform.scale_x" && layer.compositing.transform.scale_linked {
        return "Scale".into();
    }
    if let Some(name) = param.strip_prefix("content.params.") {
        return name.into();
    }
    LABELS
        .iter()
        .find(|(p, _)| *p == param)
        .map_or_else(|| param.into(), |(_, l)| (*l).into())
}

/// A path row's name: the parameter's, and for a modulator field, the
/// field's after it ("Rotation · mod amount").
pub fn label(layer: &Layer, path: &str) -> String {
    match modulator_field(path) {
        Some((param, "amount")) => format!("{} · mod amount", param_label(layer, param)),
        Some((param, _)) => format!("{} · mod rate", param_label(layer, param)),
        None => param_label(layer, path),
    }
}

/// The frames a path's keys take effect on, in order (negative before the
/// project start). Keys sharing a frame after a tempo change give one.
pub fn key_frames(keys: &[Key], project: &Project) -> Vec<i64> {
    let mut frames: Vec<i64> = keys.iter().map(|k| key_frame(project, k.beat)).collect();
    frames.dedup();
    frames
}

/// Every frame where any of the layer's paths has a key: a collapsed
/// row's diamonds.
pub fn layer_key_frames(layer: &Layer, project: &Project) -> Vec<i64> {
    let frames: BTreeSet<i64> = layer
        .keyframes
        .values()
        .flat_map(|keys| key_frames(keys, project))
        .collect();
    frames.into_iter().collect()
}

/// A path row's value line, one entry per sampled pixel column.
#[derive(Clone, Debug, PartialEq)]
pub enum Track {
    /// Numbers, 0 at the bottom of the row and 1 at the top, fitted to the
    /// keys' values (rates in log space).
    Line(Vec<f32>),
    /// Bools, as a step line.
    Steps(Vec<bool>),
    Colors(Vec<Color32>),
}

/// Fits numbers into 0…1 between the smallest and largest key value, in
/// log space for rates. All keys equal sit in the middle.
struct Fit {
    lo: f64,
    hi: f64,
    log: bool,
}

impl Fit {
    fn of(keys: &[Key], log: bool) -> Self {
        let map = |v: f64| {
            if log {
                v.max(f64::MIN_POSITIVE).ln()
            } else {
                v
            }
        };
        let (lo, hi) = keys
            .iter()
            .filter_map(|k| k.value.as_number())
            .map(map)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                (lo.min(v), hi.max(v))
            });
        Self { lo, hi, log }
    }

    fn y(&self, v: f64) -> f32 {
        let v = if self.log {
            v.max(f64::MIN_POSITIVE).ln()
        } else {
            v
        };
        let span = self.hi - self.lo;
        if !(span.is_finite() && span > 0.0) {
            return 0.5;
        }
        ((v - self.lo) / span).clamp(0.0, 1.0) as f32
    }
}

fn to_color32(hex: &str) -> Color32 {
    let [r, g, b, a] = color::parse_hex(hex).unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let u = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(u(r), u(g), u(b), u(a))
}

/// The value line of `path`'s keys at each of `frames` (a frame per pixel
/// column). Numbers are clamped to the parameter's range as evaluation
/// does; a rate follows its log-space interpolation.
pub fn sample(layer: &Layer, path: &str, keys: &[Key], project: &Project, frames: &[u64]) -> Track {
    let kind = keyframes::kind(layer, path);
    let values = || {
        frames
            .iter()
            .map(|&n| keyframes::value_at(keys, project, n))
    };
    match keys.first().map(|k| &k.value) {
        Some(KeyValue::Bool(_)) => Track::Steps(
            values()
                .map(|v| matches!(v, Some(KeyValue::Bool(true))))
                .collect(),
        ),
        Some(KeyValue::Color(_)) => Track::Colors(
            values()
                .map(|v| match v {
                    Some(KeyValue::Color(c)) => to_color32(&c),
                    _ => Color32::TRANSPARENT,
                })
                .collect(),
        ),
        _ if kind == Some(Kind::Rate) => {
            let fit = Fit::of(keys, true);
            let clock = Clock::new(1.0, Some(keys), project);
            let fps = f64::from(project.output.fps.max(1));
            Track::Line(
                frames
                    .iter()
                    .map(|&n| fit.y(clock.rate(project.beat_at(n as f64 / fps))))
                    .collect(),
            )
        }
        _ => {
            let fit = Fit::of(keys, false);
            let clamp = |v: f64| match kind {
                Some(Kind::Number(p)) => p.clamp(v),
                _ => v,
            };
            Track::Line(
                values()
                    .map(|v| fit.y(clamp(v.and_then(|v| v.as_number()).unwrap_or(fit.lo))))
                    .collect(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::modulation::keyframes::Ease;
    use mvs_core::modulation::{Lfo, Modulator, Source};
    use mvs_core::project::{Content, TextContent};

    /// 120 BPM from 0 s, 10 fps: a beat is 5 frames.
    fn project() -> Project {
        let mut p = Project::default();
        p.output.fps = 10;
        p.tempo.bpm = 120.0;
        p.tempo.first_beat = 0.0;
        p.padding.head = 0.0;
        p
    }

    fn key(beat: f64, value: KeyValue, ease: Ease) -> Key {
        Key { beat, value, ease }
    }

    fn num(beat: f64, v: f64) -> Key {
        key(beat, KeyValue::Number(v), Ease::LINEAR)
    }

    fn text_layer(id: u64) -> Layer {
        Layer::new(LayerId(id), "t", 1, Content::Text(TextContent::default()))
    }

    #[test]
    fn expanded_layers_list_their_paths_under_them_topmost_first() {
        let mut p = project();
        let mut a = text_layer(1);
        a.keyframes.insert("content.color".into(), vec![]);
        a.keyframes
            .insert("compositing.opacity".into(), vec![num(0.0, 1.0)]);
        let b = text_layer(2);
        p.layers = vec![a, b];
        assert_eq!(
            rows(&p, &BTreeSet::new(), |_| None),
            vec![Row::Layer(1), Row::Layer(0)]
        );
        let open = BTreeSet::from([LayerId(1)]);
        assert_eq!(
            rows(&p, &open, |_| None),
            vec![
                Row::Layer(1),
                Row::Layer(0),
                Row::Path(0, "compositing.opacity".into()),
                Row::Path(0, "content.color".into()),
            ]
        );
    }

    #[test]
    fn filter_params_follow_their_manifest() {
        let mut l = Layer::new(
            LayerId(1),
            "k",
            1,
            Content::Filter(mvs_core::project::FilterContent {
                filter: "kaleidoscope".into(),
                ..Default::default()
            }),
        );
        for path in [
            "content.params.zoom",
            "compositing.opacity",
            "content.params.angle",
        ] {
            l.keyframes.insert(path.into(), vec![]);
        }
        let manifest = &mvs_render::filter::find("kaleidoscope").unwrap().params;
        assert_eq!(
            paths(&l, Some(manifest)),
            [
                "compositing.opacity",
                "content.params.angle",
                "content.params.zoom"
            ]
        );
    }

    /// A user shader's rows follow its manifest too, not its names, and a
    /// keyed param the file no longer declares comes after the declared.
    #[test]
    fn user_shader_params_follow_their_manifest() {
        let def = mvs_render::filter::parse_user(
            "/* mvs-filter\n\
             [[params]]\nname = \"zoom\"\ntype = \"number\"\ndefault = 1\n\
             [[params]]\nname = \"angle\"\ntype = \"number\"\ndefault = 0\n\
             */\nfn pixel(uv: vec2f) -> vec4f { return vec4f(0.0); }\n",
            "warp",
        )
        .unwrap();
        let mut l = Layer::new(
            LayerId(1),
            "w",
            1,
            Content::Shader(mvs_core::project::ShaderContent {
                source: "warp.wgsl".into(),
                ..Default::default()
            }),
        );
        for path in [
            "content.params.angle",
            "content.params.gone",
            "compositing.opacity",
            "modulation.content.params.zoom.amount",
            "content.params.zoom",
        ] {
            l.keyframes.insert(path.into(), vec![]);
        }
        assert_eq!(
            paths(&l, Some(&def.params)),
            [
                "compositing.opacity",
                "content.params.zoom",
                "modulation.content.params.zoom.amount",
                "content.params.angle",
                "content.params.gone",
            ]
        );
        let mut p = project();
        p.layers = vec![l];
        let open = BTreeSet::from([LayerId(1)]);
        let rows = rows(&p, &open, |_| Some(&def.params));
        assert_eq!(rows[1], Row::Path(0, "compositing.opacity".into()));
        assert_eq!(rows[2], Row::Path(0, "content.params.zoom".into()));
    }

    #[test]
    fn paths_follow_the_inspector_with_modulator_fields_after_their_param() {
        let mut l = text_layer(1);
        for path in [
            "modulation.compositing.transform.rotation.source.rate",
            "content.shadow.color",
            "modulation.compositing.transform.rotation.amount",
            "compositing.transform.rotation",
            "enabled",
            "compositing.opacity",
        ] {
            l.keyframes.insert(path.into(), vec![]);
        }
        assert_eq!(
            paths(&l, None),
            vec![
                "enabled",
                "compositing.opacity",
                "compositing.transform.rotation",
                "modulation.compositing.transform.rotation.amount",
                "modulation.compositing.transform.rotation.source.rate",
                "content.shadow.color",
            ]
        );
    }

    #[test]
    fn rows_are_named_after_the_parameter_and_field() {
        let mut l = text_layer(1);
        let rot = "compositing.transform.rotation";
        assert_eq!(label(&l, rot), "Rotation");
        assert_eq!(
            label(&l, &format!("modulation.{rot}.amount")),
            "Rotation · mod amount"
        );
        assert_eq!(
            label(&l, &format!("modulation.{rot}.source.rate")),
            "Rotation · mod rate"
        );
        assert_eq!(label(&l, "content.params.speed"), "speed");
        assert_eq!(
            label(&l, "modulation.content.params.speed.amount"),
            "speed · mod amount"
        );
        l.compositing.transform.scale_linked = true;
        assert_eq!(label(&l, "compositing.transform.scale_x"), "Scale");
        l.compositing.transform.scale_linked = false;
        assert_eq!(label(&l, "compositing.transform.scale_x"), "Scale X");
    }

    #[test]
    fn diamonds_sit_on_each_frame_with_a_key_once() {
        let p = project();
        let mut l = text_layer(1);
        // Beat 1 is frame 5; beat 1.1 (0.55 s) is in frame 5 too.
        l.keyframes.insert(
            "compositing.opacity".into(),
            vec![num(0.0, 0.0), num(1.0, 1.0)],
        );
        l.keyframes.insert(
            "enabled".into(),
            vec![
                key(-1.0, KeyValue::Bool(false), Ease::Hold),
                key(1.1, KeyValue::Bool(true), Ease::Hold),
                key(4.0, KeyValue::Bool(false), Ease::Hold),
            ],
        );
        assert_eq!(key_frames(&l.keyframes["enabled"], &p), vec![-5, 5, 20]);
        assert_eq!(layer_key_frames(&l, &p), vec![-5, 0, 5, 20]);
    }

    #[test]
    fn number_lines_fit_the_keys_and_clamp_like_evaluation() {
        let p = project();
        let l = text_layer(1);
        // Opacity 0.2 → 0.6 over frames 0..10: fits the row.
        let keys = vec![num(0.0, 0.2), num(2.0, 0.6)];
        let t = sample(&l, "compositing.opacity", &keys, &p, &[0, 5, 10, 15]);
        let Track::Line(ys) = t else { panic!("{t:?}") };
        assert_eq!(ys, vec![0.0, 0.5, 1.0, 1.0]);
        // Keys above opacity's range draw clamped to it.
        let keys = vec![num(0.0, 0.0), num(2.0, 2.0)];
        let Track::Line(ys) = sample(&l, "compositing.opacity", &keys, &p, &[0, 5, 10]) else {
            panic!()
        };
        assert_eq!(ys, vec![0.0, 0.5, 0.5]);
        // All keys equal: the middle.
        let keys = vec![num(0.0, 3.0), num(2.0, 3.0)];
        let Track::Line(ys) = sample(&l, "compositing.transform.x", &keys, &p, &[0, 7]) else {
            panic!()
        };
        assert_eq!(ys, vec![0.5, 0.5]);
    }

    #[test]
    fn a_rate_line_is_log_interpolated() {
        let p = project();
        let mut l = text_layer(1);
        let param = "compositing.transform.rotation";
        l.modulation.insert(
            param.into(),
            Modulator::new(Source::Lfo(Lfo::default()), 1.0),
        );
        // 4 beats → 1 beat over frames 0..10: 2 beats halfway, the middle
        // of the line in log space.
        let keys = vec![num(0.0, 4.0), num(2.0, 1.0)];
        let path = format!("modulation.{param}.source.rate");
        let Track::Line(ys) = sample(&l, &path, &keys, &p, &[0, 5, 10]) else {
            panic!()
        };
        assert!((ys[0] - 1.0).abs() < 1e-6, "{ys:?}");
        assert!((ys[1] - 0.5).abs() < 1e-6, "{ys:?}");
        assert!(ys[2].abs() < 1e-6, "{ys:?}");
    }

    #[test]
    fn bools_step_and_colors_blend() {
        let p = project();
        let l = text_layer(1);
        let keys = vec![
            key(0.0, KeyValue::Bool(false), Ease::Hold),
            key(1.0, KeyValue::Bool(true), Ease::Hold),
        ];
        let t = sample(&l, "enabled", &keys, &p, &[0, 4, 5, 9]);
        assert_eq!(t, Track::Steps(vec![false, false, true, true]));
        let keys = vec![
            key(0.0, KeyValue::Color("#000000".into()), Ease::LINEAR),
            key(1.0, KeyValue::Color("#ffffff80".into()), Ease::LINEAR),
        ];
        let Track::Colors(cs) = sample(&l, "content.color", &keys, &p, &[0, 5]) else {
            panic!()
        };
        assert_eq!(cs[0], Color32::from_rgb(0, 0, 0));
        assert_eq!(cs[1], Color32::from_rgba_unmultiplied(255, 255, 255, 128));
    }
}
