//! The inspector (`features/layer-list-inspector.md` → Inspector core): every
//! parameter of the selected layer, in sections, with reset buttons.
//!
//! Fields read and write the layer through its JSON form, by parameter path
//! (`compositing.opacity`), the same paths `Command::SetParam` takes. The
//! panel only reports what the user did as [`Edit`]s; the app turns them into
//! commands and gestures.

mod keys;
mod modulation;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use eframe::egui;
use egui::ecolor::Hsva;
use mvs_core::color::parse_hex;
use mvs_core::modulation::keyframes::{self, Key};
use mvs_core::modulation::params::Param;
use mvs_core::modulation::{Modulator, Reading, params};
use mvs_core::project::{
    Content, FilterContent, FontRef, ImageContent, Layer, Project, ScriptContent, ShaderContent,
    TextContent, VideoContent,
};
use mvs_core::rng::SeededRng;
use mvs_core::time::{Timing, frame_count};
use mvs_render::filter;
use mvs_render::filter::user::ShaderStatus;
use mvs_render::scripts::{ScriptView, keyed_param};
use mvs_script::decl::{OnChange, ParamDecl, ParamKind};
use serde_json::Value;

use crate::families::{Families, matching};
use crate::time_field::{self, Field, Grid, Step};

/// Something the user did in the inspector.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    /// A gesture starts (a drag, a focused text field, a held color picker):
    /// the edits until [`Edit::End`] are one undo step.
    Begin,
    End,
    /// Sets the value at a parameter path of the inspected layer.
    Set(String, Value),
    /// Gives the layer a new random seed.
    Randomize,
    /// Picks a new file for the layer's media (`content.path`).
    Replace,
    /// Splits the video layer at the playhead.
    Split,
    /// Sets the layer's timing (`Command::SetTiming`).
    Timing(Timing),
    /// Sets (`Some`) or removes (`None`) the modulator of a parameter path
    /// (`Command::SetModulation`).
    Modulate(String, Option<Box<Modulator>>),
    /// Reset: starts the script layer fresh at the playhead.
    RestartScript,
    /// Sets (`Some`) or removes (`None`) the keys of a path
    /// (`Command::SetKeyframes`).
    Keys(String, Option<Vec<Key>>),
    /// Moves the playhead to a frame (◀ ▶).
    Seek(u64),
}

/// What the time fields count on.
#[derive(Clone, Copy, Debug)]
pub struct TimeContext {
    pub grid: Grid,
    /// The playhead's frame time, for **Set to playhead**.
    pub playhead: f64,
    /// The playhead's frame: where keys are added, and the frame whose keyed
    /// values the fields show.
    pub frame: u64,
    /// The project end: where a null out is, and where its drag starts.
    pub end: f64,
}

/// A time field moves one step per this many pixels of drag.
const TIME_STEP_PX: f32 = 6.0;

/// The largest seed the seed field shows exactly: its drag field works in
/// `f64`.
pub const MAX_SEED: u64 = (1 << 53) - 1;

/// A fresh seed for **Randomize**: the clock mixed through SplitMix64, kept
/// at or below [`MAX_SEED`]. It doesn't affect determinism: the seed is
/// stored, and rendering only reads the stored value.
#[allow(clippy::disallowed_methods)] // UI: the clock only picks a value to store.
pub fn new_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    seed_from(nanos)
}

/// The seed for a clock reading: SplitMix64 of it, masked to [`MAX_SEED`].
pub fn seed_from(entropy: u64) -> u64 {
    SeededRng::new(entropy).next_u64() & MAX_SEED
}

/// A color as the project stores it: `#rrggbb`, or `#rrggbbaa` when it isn't
/// opaque.
pub fn to_hex([r, g, b, a]: [u8; 4]) -> String {
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// The bytes of a `#rrggbb[aa]` color, straight alpha.
pub fn hex_bytes(hex: &str) -> Option<[u8; 4]> {
    parse_hex(hex).map(|c| c.map(|v| (v * 255.0).round() as u8))
}

/// The value at a dotted parameter path, such as `compositing.opacity`.
pub fn value_at<'a>(json: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(json, |v, key| v.get(key))
}

/// The model's defaults for a layer of the same content type as `layer`:
/// what **reset** restores. Seed 1, like new layers.
pub fn defaults_for(layer: &Layer) -> Layer {
    let content = match &layer.content {
        Content::Image(_) => Content::Image(ImageContent::default()),
        Content::Text(_) => Content::Text(TextContent::default()),
        Content::Script(_) => Content::Script(ScriptContent::default()),
        Content::Video(_) => Content::Video(VideoContent::default()),
        // Reset keeps the filter: the type can't change.
        Content::Filter(f) => Content::Filter(FilterContent {
            filter: f.filter.clone(),
            source: f.source.clone(),
            ..FilterContent::default()
        }),
        Content::Shader(s) => Content::Shader(ShaderContent {
            source: s.source.clone(),
            ..ShaderContent::default()
        }),
    };
    Layer::new(layer.id, "", 1, content)
}

/// The decimals a step needs to show: 0.25 → 2, 5 → 0. At most 6.
fn step_decimals(step: f64) -> usize {
    (0..=6)
        .find(|&d| {
            let scaled = step * 10f64.powi(d as i32);
            (scaled - scaled.round()).abs() < 1e-9 * scaled.abs().max(1.0)
        })
        .unwrap_or(6)
}

/// A filter layer's definition: a built-in's, or the running version of a
/// user file.
fn filter_def<'a>(
    content: &FilterContent,
    shader: Option<&'a ShaderStatus>,
) -> Option<&'a std::sync::Arc<filter::FilterDef>> {
    if content.is_user() {
        shader?.running.as_ref()
    } else {
        filter::find(&content.filter)
    }
}

/// Puts every declared script or filter param's value (keyed at frame `n`,
/// stored in `stored`, or the default) into the inspected layer's JSON, and
/// its default into the defaults, so the generic fields read them like any
/// other parameter.
fn fill_declared_params(
    json: &mut Value,
    defaults: &mut Value,
    (project, layer, n): (&Project, &Layer, u64),
    stored: &BTreeMap<String, Value>,
    decls: &[ParamDecl],
) {
    let values: serde_json::Map<String, Value> = decls
        .iter()
        .map(|d| {
            let path = format!("content.params.{}", d.name);
            let value = keyed_param(project, layer, d, &path, n)
                .unwrap_or_else(|| d.value_for(stored.get(&d.name)));
            (d.name.clone(), value.to_json())
        })
        .collect();
    let default_values: serde_json::Map<String, Value> = decls
        .iter()
        .map(|d| (d.name.clone(), d.default_value().to_json()))
        .collect();
    if let Some(c) = json.get_mut("content") {
        c["params"] = Value::Object(values);
    }
    if let Some(c) = defaults.get_mut("content") {
        c["params"] = Value::Object(default_values);
    }
}

/// How a number shows: stored × `factor`, with a suffix.
#[derive(Clone, Copy)]
struct Unit {
    factor: f64,
    suffix: &'static str,
    decimals: usize,
    speed: f64,
    /// Ctrl-drag moves in steps of this size (in display units), faster.
    coarse: Option<f64>,
}

/// A Ctrl-drag moves this many coarse steps per pixel.
const COARSE_STEPS_PER_PX: f64 = 0.25;

/// A Ctrl-dragged value: the nearest multiple of `step`, kept in `range`.
pub fn coarse_value(v: f64, step: f64, range: Option<&RangeInclusive<f64>>) -> f64 {
    let snapped = (v / step).round() * step;
    match range {
        Some(r) => snapped.clamp(*r.start(), *r.end()),
        None => snapped,
    }
}

const PERCENT: Unit = Unit {
    factor: 100.0,
    suffix: " %",
    decimals: 1,
    speed: 0.5,
    coarse: None,
};
const DEGREES: Unit = Unit {
    factor: 1.0,
    suffix: "°",
    decimals: 1,
    speed: 0.5,
    coarse: None,
};
const UNITS: Unit = Unit {
    factor: 1.0,
    suffix: " u",
    decimals: 1,
    speed: 0.5,
    coarse: Some(10.0),
};
const TIMES: Unit = Unit {
    factor: 1.0,
    suffix: "×",
    decimals: 2,
    speed: 0.01,
    coarse: None,
};

/// Option lists for the dropdowns: the serde names of each enum's variants.
/// Shown with spaces for underscores.
pub const BLEND_MODES: &[&str] = &["normal", "add", "screen", "multiply", "difference"];
pub const FITS: &[&str] = &[
    "contain",
    "cover",
    "stretch",
    "blur_extend",
    "mirror_extend",
];
pub const ALIGNS: &[&str] = &["left", "center", "right"];
pub const SEEK_CHOICES: &[&str] = &["script", "reset", "resimulate"];
pub const ANCHORS: &[&str] = &[
    "top_left",
    "top",
    "top_right",
    "left",
    "center",
    "right",
    "bottom_left",
    "bottom",
    "bottom_right",
];

/// The layer the inspector shows, with what it shows about it.
pub struct Inspected<'a> {
    pub project: &'a Project,
    pub layer: &'a Layer,
    /// Why the layer's media can't be used.
    pub media_error: Option<String>,
    /// The layer's modulated parameters at the frame on screen.
    pub readings: &'a BTreeMap<String, Reading>,
    /// A script layer's runtime state.
    pub script: Option<&'a ScriptView>,
    /// A user shader file's status, for a user filter or a shader layer.
    pub shader: Option<&'a ShaderStatus>,
}

/// The inspector's own UI state.
#[derive(Default)]
pub struct Inspector {
    /// The text field that holds the open gesture.
    text_focus: Option<egui::Id>,
    /// The hex color field being typed in, with its text so far: it may not
    /// be a valid color yet.
    hex: Option<(egui::Id, String)>,
    /// A color picker change while the pointer is held opened a gesture.
    picker_held: bool,
    /// Focus the text content field on its next frame (after Add text).
    focus_text: bool,
    /// The time field being typed in, with its text so far.
    time_text: Option<(egui::Id, String)>,
    /// The time field just opened for typing: focus it on its first frame.
    time_fresh: bool,
    /// Drag distance not yet turned into time steps.
    time_drag: f32,
    /// The last value typed into a time field that couldn't be read, with
    /// why.
    time_error: Option<(egui::Id, String)>,
    /// What's typed in the font dropdown's filter.
    font_filter: String,
    /// The font dropdown was open last frame.
    font_open: bool,
    /// Parameters whose modulation editor is open, by layer ID and path.
    mod_open: BTreeSet<(u64, String)>,
    /// Modulation editors showing their neutral chain stages.
    chain_open: BTreeSet<(u64, String)>,
}

impl Inspector {
    /// Focuses the text content field when the next text layer shows, with
    /// its text selected.
    pub fn focus_text(&mut self) {
        self.focus_text = true;
    }

    /// Shows the layer's sections, or nothing without one. Returns what the
    /// user did.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        inspected: Option<Inspected>,
        time: &TimeContext,
        families: &Families,
    ) -> Vec<Edit> {
        let mut edits = Vec::new();
        // Before the fields too, so a button clicked after leaving a text
        // field isn't part of its undo step.
        self.finish_gestures(ui, &mut edits);
        if let Some(Inspected {
            project,
            layer,
            media_error,
            readings,
            script,
            shader,
        }) = inspected
        {
            // The fields show keyed parameters at the playhead.
            let mut shown = layer.clone();
            keyframes::resolve(&mut shown, project, time.frame);
            let mut json = serde_json::to_value(&shown).unwrap_or_default();
            let mut defaults = serde_json::to_value(defaults_for(layer)).unwrap_or_default();
            let decls = script
                .and_then(|s| s.info.as_ref())
                .map(|i| i.params.as_slice());
            let at = (project, layer, time.frame);
            match (&layer.content, decls) {
                (Content::Script(s), Some(decls)) => {
                    fill_declared_params(&mut json, &mut defaults, at, &s.params, decls);
                }
                (Content::Filter(f), _) => {
                    if let Some(def) = filter_def(f, shader) {
                        fill_declared_params(&mut json, &mut defaults, at, &f.params, &def.params);
                    }
                }
                (Content::Shader(s), _) => {
                    if let Some(def) = shader.and_then(|s| s.running.as_ref()) {
                        fill_declared_params(&mut json, &mut defaults, at, &s.params, &def.params);
                    }
                }
                _ => {}
            }
            let mut f = Fields {
                state: self,
                project,
                layer,
                readings,
                json: &json,
                defaults: &defaults,
                salt: layer.id.0,
                edits: &mut edits,
                field_width: 0.0,
                label_hint: None,
                time,
                families,
                script,
                shader,
            };
            // Both ways: a panel narrower than the fields scrolls sideways
            // instead of growing (`DESIGN.md` → MVP UI).
            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .show(ui, |ui| f.sections(ui, layer, media_error));
        }
        self.finish_gestures(ui, &mut edits);
        edits
    }

    /// Ends a text field's gesture when it lost focus (on Enter, a click
    /// elsewhere, or because the field is gone), and a color picker's when
    /// the pointer is released.
    fn finish_gestures(&mut self, ui: &egui::Ui, edits: &mut Vec<Edit>) {
        if let Some(id) = self.text_focus
            && !ui.memory(|m| m.has_focus(id))
        {
            self.text_focus = None;
            self.hex = None;
            edits.push(Edit::End);
        }
        if self.picker_held && !ui.input(|i| i.pointer.any_down()) {
            self.picker_held = false;
            edits.push(Edit::End);
        }
    }
}

/// The width of the label column.
const LABEL_WIDTH: f32 = 76.0;
/// The width of the reset column.
const RESET_WIDTH: f32 = 40.0;
const COLUMN_GAP: f32 = 8.0;
/// The font dropdown's smallest width and its list's largest height.
const FONT_POPUP_WIDTH: f32 = 220.0;
const FONT_LIST_HEIGHT: f32 = 300.0;

/// One frame's fields of one layer.
struct Fields<'a> {
    state: &'a mut Inspector,
    project: &'a Project,
    /// The layer as stored. Its keyed parameters show at the playhead
    /// through `json`.
    layer: &'a Layer,
    /// The layer's modulated parameters at the frame on screen.
    readings: &'a BTreeMap<String, Reading>,
    /// The layer's JSON, with keyed parameters at the playhead and script
    /// params filled in.
    json: &'a Value,
    defaults: &'a Value,
    /// Keeps widget IDs apart between layers, so a field's focus and drag
    /// end when the selection changes.
    salt: u64,
    edits: &'a mut Vec<Edit>,
    /// The field column's width in the current grid, so every section's
    /// reset buttons line up on the right.
    field_width: f32,
    /// A tooltip for the next row's label.
    label_hint: Option<&'static str>,
    time: &'a TimeContext,
    families: &'a Families,
    /// The script layer's runtime state, for a script layer.
    script: Option<&'a ScriptView>,
    /// The user shader file's status, for a user filter or a shader layer.
    shader: Option<&'a ShaderStatus>,
}

impl Fields<'_> {
    fn sections(&mut self, ui: &mut egui::Ui, layer: &Layer, media_error: Option<String>) {
        // Every grid is indented once. A margin below the available width
        // keeps the grids from pushing the resizable panel wider.
        let fixed = ui.spacing().indent + LABEL_WIDTH + RESET_WIDTH + 2.0 * COLUMN_GAP + 16.0;
        self.field_width = (ui.available_width() - fixed).max(100.0);
        ui.indent("layer", |ui| {
            ui.strong("Layer");
            self.grid(ui, "layer", |f, ui| {
                f.row(ui, "Name", None, |f, ui| f.text(ui, "name", false));
                f.checkbox(ui, "Enabled", "enabled");
                f.row(ui, "Seed", Some("seed"), |f, ui| f.seed(ui));
            });
        });
        // Every layer has Timing and Compositing, so they start collapsed and
        // leave the room to the layer's own content.
        self.section(ui, "Timing", false, |f, ui| {
            for field in Field::ALL {
                f.time_row(ui, field, &layer.timing);
            }
            if let Content::Video(v) = &layer.content {
                f.source_in_row(ui, v.source_in);
                f.split_row(ui, &layer.timing, v.source_in);
            }
        });
        if let Content::Filter(content) = &layer.content {
            // A filter has no transform or clip: its opacity and blend are
            // its mix with its input (`features/filter-layers.md` → Mix).
            self.section(ui, "Mix", true, |f, ui| {
                f.label_hint = Some("1 is fully filtered, 0 the unfiltered input");
                f.param(ui, "Opacity", "compositing.opacity", PERCENT);
                f.label_hint = Some("How the filtered result combines with the input");
                f.choice(ui, "Blend", "compositing.blend", BLEND_MODES);
            });
            self.section(ui, "Filter", true, |f, ui| {
                f.filter_content(ui, content, media_error);
            });
            return;
        }
        self.section(ui, "Compositing", false, |f, ui| {
            f.param(ui, "Opacity", "compositing.opacity", PERCENT);
            f.choice(ui, "Blend", "compositing.blend", BLEND_MODES);
            f.checkbox(ui, "Clip", "compositing.clip");
            let tr = "compositing.transform";
            f.param(ui, "X", &format!("{tr}.x"), UNITS);
            f.param(ui, "Y", &format!("{tr}.y"), UNITS);
            if layer.compositing.transform.scale_linked {
                f.param(ui, "Scale", &format!("{tr}.scale_x"), PERCENT);
            } else {
                f.param(ui, "Scale X", &format!("{tr}.scale_x"), PERCENT);
                f.param(ui, "Scale Y", &format!("{tr}.scale_y"), PERCENT);
            }
            f.scale_link(ui, layer.compositing.transform.scale_linked);
            f.param(ui, "Rotation", &format!("{tr}.rotation"), DEGREES);
            f.param(ui, "Anchor x", &format!("{tr}.anchor_x"), PERCENT);
            f.param(ui, "Anchor y", &format!("{tr}.anchor_y"), PERCENT);
        });
        self.section(ui, "Content", true, |f, ui| match &layer.content {
            Content::Image(_) => {
                f.media(ui, "Image", media_error, true);
                f.choice(ui, "Fit", "content.fit", FITS);
                f.param(ui, "Blur", "content.blur", UNITS);
                f.param(ui, "Dim", "content.dim", PERCENT);
            }
            Content::Video(_) => {
                f.media(ui, "Video", media_error, true);
                f.choice(ui, "Fit", "content.fit", FITS);
                f.param(ui, "Blur", "content.blur", UNITS);
                f.param(ui, "Dim", "content.dim", PERCENT);
            }
            Content::Script(_) => f.script_content(ui, media_error),
            Content::Shader(_) => {
                f.shader_file(ui, media_error);
                f.shader_params(ui);
            }
            Content::Text(text) => f.text_content(ui, text),
            Content::Filter(_) => unreachable!("filters have sections of their own"),
        });
    }

    /// The scope, then the params the filter declares. An unknown filter
    /// shows its id and stored params, read-only.
    fn filter_content(
        &mut self,
        ui: &mut egui::Ui,
        content: &FilterContent,
        media_error: Option<String>,
    ) {
        self.row(ui, "Scope", Some("content.scope"), |f, ui| {
            let current = f
                .get("content.scope")
                .as_str()
                .unwrap_or("below")
                .to_owned();
            let label = |o: &str| match o {
                "layer" => "Layer below",
                _ => "Everything below",
            };
            let mut picked = None;
            egui::ComboBox::from_id_salt(f.id("content.scope"))
                .selected_text(label(&current))
                .show_ui(ui, |ui| {
                    for o in ["below", "layer"] {
                        if ui.selectable_label(o == current, label(o)).clicked() {
                            picked = Some(o);
                        }
                    }
                })
                .response
                .on_hover_text(
                    "Everything below: filters the frame so far. Layer below: filters \
                     the layer directly under it, which is then drawn filtered",
                );
            if let Some(o) = picked {
                f.set("content.scope", o.into());
            }
        });
        if content.is_user() {
            self.shader_file(ui, media_error);
            self.shader_params(ui);
            return;
        }
        let Some(def) = filter::find(&content.filter) else {
            self.error_row(
                ui,
                &format!(
                    "This version of mvs has no filter {:?}. The layer passes its input \
                     through, and its params are kept as they are.",
                    content.filter
                ),
            );
            for (name, value) in &content.params {
                self.row(ui, &name.replace('_', " "), None, |_, ui| {
                    ui.weak(show_default(value));
                });
            }
            return;
        };
        for (decl, unit) in def.params.iter().zip(&def.units) {
            self.filter_param(ui, decl, *unit);
        }
    }

    /// A user shader's file with Replace…, and its error with its line.
    fn shader_file(&mut self, ui: &mut egui::Ui, media_error: Option<String>) {
        self.media_at(ui, "Shader", "content.source", media_error, true);
        let running = self.shader.and_then(|s| s.running.as_ref());
        let failing = self.shader.is_some_and(|s| s.error.is_some());
        if running.is_some() && failing {
            ui.label("");
            ui.vertical(|ui| {
                ui.set_width(self.field_width);
                ui.add(egui::Label::new(
                    egui::RichText::new("The last version that compiled keeps running.").weak(),
                ));
            });
            ui.label("");
            ui.end_row();
        }
    }

    /// The params the running version of a user shader declares.
    fn shader_params(&mut self, ui: &mut egui::Ui) {
        let Some(def) = self.shader.and_then(|s| s.running.clone()) else {
            return;
        };
        for (decl, unit) in def.params.iter().zip(&def.units) {
            self.filter_param(ui, decl, *unit);
        }
    }

    /// One declared filter param, with the unit its manifest gives.
    fn filter_param(&mut self, ui: &mut egui::Ui, decl: &ParamDecl, unit: filter::Unit) {
        let ParamKind::Number {
            min,
            max,
            integer,
            step,
            ..
        } = &decl.kind
        else {
            return self.declared_param(ui, decl);
        };
        let path = format!("content.params.{}", decl.name);
        let label = decl.name.replace('_', " ");
        let mut shown = match unit {
            filter::Unit::Units => UNITS,
            filter::Unit::Degrees => DEGREES,
            filter::Unit::None => {
                let span = max - min;
                Unit {
                    factor: 1.0,
                    suffix: "",
                    decimals: if *integer { 0 } else { 3 },
                    speed: if *integer {
                        0.2
                    } else if span.is_finite() {
                        span / 200.0
                    } else {
                        0.05
                    },
                    coarse: None,
                }
            }
        };
        if let Some(step) = *step {
            // The manifest's step: a drag moves one step per pixel (an
            // integer's, one per 5 pixels), and the field shows its decimals.
            shown.speed = if *integer { 0.2 * step } else { step };
            shown.decimals = shown.decimals.max(step_decimals(step));
        }
        let param = Param::script(*min, *max, *integer);
        self.param_with(ui, &label, &path, shown, &param);
    }

    /// The script file, its seek mode, Reset, its state, then the params it
    /// declares; its print log in a section of its own.
    fn script_content(&mut self, ui: &mut egui::Ui, media_error: Option<String>) {
        let script = self.script;
        // The problem row below shows a script's error in full; the media
        // row's text is only its first line.
        let shown_below = script.and_then(ScriptView::problem).is_some();
        self.media(ui, "Script", media_error, !shown_below);
        let declared = script
            .and_then(|s| s.info.as_ref())
            .map(|i| match i.meta.seek {
                mvs_script::decl::SeekMode::Reset => "reset",
                mvs_script::decl::SeekMode::Resimulate => "resimulate",
            })
            .unwrap_or("reset");
        self.row(ui, "Seek", Some("content.seek"), |f, ui| {
            let current = f
                .get("content.seek")
                .as_str()
                .unwrap_or("script")
                .to_owned();
            let label = |o: &str| match o {
                "script" => format!("as the script says ({declared})"),
                other => other.to_owned(),
            };
            let mut picked = None;
            egui::ComboBox::from_id_salt(f.id("content.seek"))
                .selected_text(label(&current))
                .show_ui(ui, |ui| {
                    for &o in SEEK_CHOICES {
                        if ui.selectable_label(o == current, label(o)).clicked() {
                            picked = Some(o);
                        }
                    }
                })
                .response
                .on_hover_text(
                    "After a seek: reset calls init() at the seek; resimulate runs \
                     update() from the layer's start up to it",
                );
            if let Some(o) = picked {
                f.set("content.seek", o.into());
            }
        });
        self.row(ui, "State", None, |f, ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Start the script fresh at the playhead: init() runs again")
                .clicked()
            {
                f.edits.push(Edit::RestartScript);
            }
            match script {
                Some(s) if s.hung => {
                    ui.colored_label(ui.visuals().error_fg_color, "hung")
                        .on_hover_text("A call took too long. Fix the script and save it.");
                }
                Some(s) if s.error.is_some() => {
                    ui.colored_label(ui.visuals().error_fg_color, "error, frozen");
                }
                Some(s) if s.load_error.is_some() => {
                    ui.colored_label(ui.visuals().warn_fg_color, "save didn't load");
                }
                Some(s) if s.resimulating.is_some() => {
                    ui.label("resimulating");
                }
                Some(s) if s.info.is_some() => {
                    ui.label("running");
                }
                _ => {
                    ui.weak("not loaded");
                }
            }
        });
        if let Some(problem) = script.and_then(ScriptView::problem) {
            self.error_row(ui, &problem);
        }
        let abandoned = mvs_script::worker::abandoned();
        if abandoned > 0 {
            ui.label("");
            ui.weak(format!(
                "{abandoned} hung script thread{} still running; each uses a CPU core \
                 until mvs restarts",
                if abandoned == 1 { " is" } else { "s are" }
            ));
            ui.label("");
            ui.end_row();
        }
        let decls = script
            .and_then(|s| s.info.as_ref())
            .map(|i| i.params.clone())
            .unwrap_or_default();
        for decl in &decls {
            self.declared_param(ui, decl);
        }
        let log = script.map(|s| &s.log).filter(|l| !l.is_empty());
        if let Some(log) = log {
            ui.label("Log");
            ui.vertical(|ui| {
                ui.set_width(self.field_width);
                egui::ScrollArea::vertical()
                    .id_salt(self.id("log"))
                    .max_height(120.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in log {
                            ui.add(egui::Label::new(egui::RichText::new(line).monospace()));
                        }
                    });
            });
            ui.label("");
            ui.end_row();
        }
    }

    /// One declared script or filter parameter. Reset removes the stored
    /// value, so the declared default (even a changed one) applies.
    fn declared_param(&mut self, ui: &mut egui::Ui, decl: &ParamDecl) {
        let path = format!("content.params.{}", decl.name);
        let mut label = decl.name.replace('_', " ");
        if decl.on_change == OnChange::Restart {
            // `features/script-runtime.md` → Live edits while paused.
            label.push_str(" ↻");
            self.label_hint = Some("Changing this restarts the layer");
        }
        match &decl.kind {
            ParamKind::Number {
                min,
                max,
                step,
                integer,
                ..
            } => {
                let span = max - min;
                let speed = step.unwrap_or(if span.is_finite() { span / 200.0 } else { 0.05 });
                let unit = Unit {
                    factor: 1.0,
                    suffix: "",
                    decimals: if *integer { 0 } else { 3 },
                    speed: if *integer { speed.max(0.2) } else { speed },
                    coarse: None,
                };
                let param = Param::script(*min, *max, *integer);
                self.param_with(ui, &label, &path, unit, &param);
            }
            ParamKind::Bool { .. } => self.checkbox(ui, &label, &path),
            ParamKind::Color { .. } => self.color(ui, &label, &path),
            ParamKind::Text { .. } => {
                self.row(ui, &label, Some(&path), |f, ui| f.text(ui, &path, false));
            }
            ParamKind::Choice { choices, .. } => {
                let options: Vec<&str> = choices.iter().map(String::as_str).collect();
                self.choice(ui, &label, &path, &options);
            }
        }
        self.label_hint = None;
    }

    fn text_content(&mut self, ui: &mut egui::Ui, text: &TextContent) {
        self.row(ui, "Text", None, |f, ui| f.text(ui, "content.text", true));
        self.row(ui, "Font", Some("content.font"), |f, ui| {
            f.font(ui, &text.font)
        });
        self.integer(ui, "Weight", "content.weight", 1..=1000);
        self.checkbox(ui, "Italic", "content.italic");
        self.param(ui, "Size", "content.size", UNITS);
        self.param(ui, "Line height", "content.line_height", TIMES);
        self.color(ui, "Color", "content.color");
        self.choice(ui, "Align", "content.align", ALIGNS);
        self.choice(ui, "Anchor", "content.anchor", ANCHORS);
        self.param(ui, "Offset x", "content.offset_x", UNITS);
        self.param(ui, "Offset y", "content.offset_y", UNITS);
        self.checkbox(ui, "Outline", "content.outline.enabled");
        self.param(ui, "   width", "content.outline.width", UNITS);
        self.color(ui, "   color", "content.outline.color");
        self.checkbox(ui, "Shadow", "content.shadow.enabled");
        self.param(ui, "   x", "content.shadow.x", UNITS);
        self.param(ui, "   y", "content.shadow.y", UNITS);
        self.param(ui, "   blur", "content.shadow.blur", UNITS);
        self.color(ui, "   color", "content.shadow.color");
    }

    /// A collapsible section, open at first when `open`.
    fn section(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        open: bool,
        add: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(egui::RichText::new(title).strong())
            .id_salt(title)
            .default_open(open)
            .show(ui, |ui| self.grid(ui, title, add));
    }

    /// The label, field and reset columns.
    fn grid(&mut self, ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut Self, &mut egui::Ui)) {
        egui::Grid::new(("inspector", name))
            .num_columns(3)
            .spacing([COLUMN_GAP, 4.0])
            .show(ui, |ui| add(self, ui));
    }

    /// One grid row: the label, the field in a column of fixed width, and
    /// reset for `reset` (a parameter path) when given.
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        reset: Option<&str>,
        field: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        self.row_with(ui, label, field, |f, ui| {
            if let Some(path) = reset {
                f.reset(ui, path);
            }
        });
    }

    /// One grid row with its own last column (reset, clear or nothing).
    fn row_with(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        field: impl FnOnce(&mut Self, &mut egui::Ui),
        last: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let height = ui.spacing().interact_size.y;
        let left = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(LABEL_WIDTH, height), left, |ui| {
            ui.set_min_width(LABEL_WIDTH);
            let label = ui.add(egui::Label::new(label).truncate());
            if let Some(hint) = self.label_hint.take() {
                label.on_hover_text(hint);
            }
        });
        ui.vertical(|ui| {
            ui.set_width(self.field_width);
            ui.horizontal(|ui| field(self, ui));
        });
        last(self, ui);
        ui.end_row();
    }

    fn id(&self, path: &str) -> egui::Id {
        egui::Id::unique(("inspector", self.salt, path))
    }

    fn get(&self, path: &str) -> &Value {
        value_at(self.json, path).unwrap_or(&Value::Null)
    }

    /// Sets a parameter: the key under the playhead while the path has keys
    /// (auto-key), the stored value otherwise.
    fn set(&mut self, path: &str, value: Value) {
        if *self.get(path) != value && !self.auto_key(path, &value) {
            self.edits.push(Edit::Set(path.into(), value));
        }
    }

    /// The reset button: restores the model's default, disabled when the
    /// value already is the default.
    fn reset(&mut self, ui: &mut egui::Ui, path: &str) {
        let default = value_at(self.defaults, path)
            .cloned()
            .unwrap_or(Value::Null);
        if let Some(name) = path.strip_prefix("content.params.") {
            // A script or filter param: reset removes the stored value.
            let whose = match &self.layer.content {
                Content::Script(_) => "the script's default",
                _ => "the default",
            };
            if self.keys(path).is_some() {
                // Keyed: reset keys the default at the playhead.
                let differs = *self.get(path) != default;
                if ui
                    .add_enabled(differs, egui::Button::new("reset").small())
                    .on_hover_text(format!(
                        "Key {whose} at the playhead, {}",
                        show_default(&default)
                    ))
                    .clicked()
                {
                    self.set(path, default);
                }
                return;
            }
            let stored = self
                .layer
                .content
                .declared_params()
                .is_some_and(|p| p.contains_key(name));
            if ui
                .add_enabled(stored, egui::Button::new("reset").small())
                .on_hover_text(format!("Back to {whose}, {}", show_default(&default)))
                .clicked()
            {
                self.edits.push(Edit::Set(path.into(), Value::Null));
            }
            return;
        }
        let differs = *self.get(path) != default;
        let tip = if self.keys(path).is_some() {
            "Key the default at the playhead"
        } else {
            "Back to the default"
        };
        if ui
            .add_enabled(differs, egui::Button::new("reset").small())
            .on_hover_text(format!("{tip}, {}", show_default(&default)))
            .clicked()
        {
            self.set(path, default);
        }
    }

    /// A drag field's edits: one undo step per drag.
    fn drag_edits(&mut self, resp: &egui::Response, path: &str, value: Option<Value>) {
        if resp.drag_started() {
            self.edits.push(Edit::Begin);
        }
        if let Some(value) = value.filter(|_| resp.changed()) {
            self.set(path, value);
        }
        if resp.drag_stopped() {
            self.edits.push(Edit::End);
        }
    }

    /// A number field of a modulatable parameter: a drag field in display
    /// units with the **mod** button, then reset; and the modulation editor
    /// under it while open. The range is the one modulation clamps to
    /// ([`params`]).
    fn param(&mut self, ui: &mut egui::Ui, label: &str, path: &str, unit: Unit) {
        let param = params::find(&self.layer.content, path)
            .unwrap_or_else(|| panic!("{path} isn't in the modulatable parameters"));
        self.param_with(ui, label, path, unit, param);
    }

    /// [`Fields::param`] with the parameter given, for a script's own.
    fn param_with(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        path: &str,
        unit: Unit,
        param: &Param,
    ) {
        let range = param.range();
        self.row(ui, label, Some(path), |f, ui| {
            let stored = f.get(path).as_f64().unwrap_or_default();
            let mut shown = stored * unit.factor;
            let coarse = unit.coarse.filter(|_| ui.input(|i| i.modifiers.command));
            let speed = coarse.map_or(unit.speed, |step| step * COARSE_STEPS_PER_PX);
            let mut drag = egui::DragValue::new(&mut shown)
                .speed(speed)
                .max_decimals(unit.decimals)
                .suffix(unit.suffix)
                .clamp_existing_to_range(false);
            let shown_range = range
                .as_ref()
                .map(|r| r.start() * unit.factor..=r.end() * unit.factor);
            if let Some(r) = &shown_range {
                drag = drag.range(r.clone());
            }
            let hint = match unit.coarse {
                Some(step) => format!("Drag (Ctrl: steps of {step}), or double-click to type"),
                None => "Drag, or double-click to type".to_owned(),
            };
            let resp = ui.add(drag).on_hover_text(hint);
            if let Some(step) = coarse.filter(|_| resp.dragged() && resp.changed()) {
                shown = coarse_value(shown, step, shown_range.as_ref());
            }
            let value = shown / unit.factor;
            f.drag_edits(&resp, path, value.is_finite().then(|| value.into()));
            // At the column's right edge, so the buttons line up.
            let shown = f.get(path).clone();
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                f.mod_button(ui, path);
                f.key_buttons(ui, path, &shown);
            });
        });
        self.ease_row(ui, path);
        self.mod_editor(ui, path, param, unit);
    }

    /// An integer drag field (not modulatable), then reset.
    fn integer(&mut self, ui: &mut egui::Ui, label: &str, path: &str, range: RangeInclusive<u64>) {
        self.row(ui, label, Some(path), |f, ui| {
            let mut v = f.get(path).as_u64().unwrap_or_default();
            let resp = ui.add(
                egui::DragValue::new(&mut v)
                    .range(range)
                    .speed(1.0)
                    .clamp_existing_to_range(false),
            );
            f.drag_edits(&resp, path, Some(v.into()));
        });
    }

    /// The seed field with Randomize.
    fn seed(&mut self, ui: &mut egui::Ui) {
        let mut v = self.get("seed").as_u64().unwrap_or_default();
        let resp = ui.add(
            egui::DragValue::new(&mut v)
                .range(0..=MAX_SEED)
                .speed(1.0)
                .clamp_existing_to_range(false),
        );
        self.drag_edits(&resp, "seed", Some(v.into()));
        if ui
            .small_button("Randomize")
            .on_hover_text("A new random seed: all of the layer's randomness derives from it")
            .clicked()
        {
            self.edits.push(Edit::Randomize);
        }
    }

    fn checkbox(&mut self, ui: &mut egui::Ui, label: &str, path: &str) {
        self.row(ui, label, Some(path), |f, ui| {
            let mut on = f.get(path).as_bool().unwrap_or_default();
            if ui.checkbox(&mut on, "").changed() {
                f.set(path, on.into());
            }
            f.right_key_buttons(ui, path);
        });
    }

    /// The key buttons at the field column's right edge.
    fn right_key_buttons(&mut self, ui: &mut egui::Ui, path: &str) {
        let shown = self.get(path).clone();
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, |ui| self.key_buttons(ui, path, &shown));
    }

    /// The toggle that links scale Y to scale X. Either way it also sets
    /// scale Y to scale X, in the same undo step, so unlinking doesn't make
    /// the layer jump.
    fn scale_link(&mut self, ui: &mut egui::Ui, linked: bool) {
        const LINKED: &str = "compositing.transform.scale_linked";
        let default = value_at(self.defaults, LINKED).and_then(Value::as_bool);
        let (mut toggled, mut reset) = (None, None);
        self.row_with(
            ui,
            "Link X and Y",
            |_, ui| {
                let mut on = linked;
                if ui
                    .checkbox(&mut on, "")
                    .on_hover_text(
                        "On: one scale for both axes, which keeps the aspect ratio. \
                         Off: scale X and Y apart, for example −100 % to flip.",
                    )
                    .changed()
                {
                    toggled = Some(on);
                }
            },
            |_, ui| {
                if let Some(default) = default
                    && ui
                        .add_enabled(linked != default, egui::Button::new("reset").small())
                        .on_hover_text(format!(
                            "Back to the default, {}",
                            show_default(&default.into())
                        ))
                        .clicked()
                {
                    reset = Some(default);
                }
            },
        );
        if let Some(on) = toggled.or(reset) {
            let x = self.get("compositing.transform.scale_x").clone();
            self.edits.push(Edit::Begin);
            self.set(LINKED, on.into());
            self.set("compositing.transform.scale_y", x);
            self.edits.push(Edit::End);
        }
    }

    /// A dropdown of serde names.
    fn choice(&mut self, ui: &mut egui::Ui, label: &str, path: &str, options: &[&str]) {
        self.row(ui, label, Some(path), |f, ui| {
            let current = f.get(path).as_str().unwrap_or_default().to_owned();
            let mut picked = None;
            egui::ComboBox::from_id_salt(f.id(path))
                .selected_text(option_label(&current))
                .show_ui(ui, |ui| {
                    for &option in options {
                        if ui
                            .selectable_label(option == current, option_label(option))
                            .clicked()
                        {
                            picked = Some(option);
                        }
                    }
                });
            if let Some(option) = picked {
                f.set(path, option.into());
            }
        });
    }

    /// Starts the gesture of a focused text field, once per focus.
    fn track_focus(&mut self, ui: &egui::Ui, id: egui::Id) {
        if ui.memory(|m| m.has_focus(id)) && self.state.text_focus != Some(id) {
            self.state.text_focus = Some(id);
            self.edits.push(Edit::Begin);
        }
    }

    /// A text field (the name, the text content): live while typing, one
    /// undo step per focus. In the multi-line field Enter adds a newline and
    /// Ctrl+Enter commits.
    fn text(&mut self, ui: &mut egui::Ui, path: &str, multiline: bool) {
        let id = self.id(path);
        let mut text = self.get(path).as_str().unwrap_or_default().to_owned();
        if multiline
            && ui.memory(|m| m.has_focus(id))
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
        {
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        let edit = if multiline {
            egui::TextEdit::multiline(&mut text)
                .desired_rows(3)
                .hint_text("Enter adds a line; Ctrl+Enter finishes")
        } else {
            egui::TextEdit::singleline(&mut text)
        };
        let mut out = edit.id(id).desired_width(f32::INFINITY).show(ui);
        if multiline && std::mem::take(&mut self.state.focus_text) {
            out.state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::select_all_str(&text)));
            out.state.store(ui.ctx(), id);
            out.response.request_focus();
        }
        self.track_focus(ui, id);
        if out.response.changed() {
            self.set(path, text.into());
        }
    }

    /// A color: a swatch that opens the picker (with alpha) and a hex field,
    /// both editing the same `#rrggbb[aa]`, then reset.
    fn color(&mut self, ui: &mut egui::Ui, label: &str, path: &str) {
        self.row(ui, label, Some(path), |f, ui| {
            f.color_field(ui, path);
            f.right_key_buttons(ui, path);
        });
        self.ease_row(ui, path);
    }

    fn color_field(&mut self, ui: &mut egui::Ui, path: &str) {
        let stored = self.get(path).as_str().unwrap_or_default().to_owned();
        let bytes = hex_bytes(&stored).unwrap_or([0, 0, 0, 255]);
        let mut hsva = Hsva::from_srgba_unmultiplied(bytes);
        let resp = ui
            .push_id(self.id(path), |ui| {
                egui::color_picker::color_edit_button_hsva(
                    ui,
                    &mut hsva,
                    egui::color_picker::Alpha::OnlyBlend,
                )
            })
            .inner;
        if resp.changed() {
            let hex = to_hex(hsva.to_srgba_unmultiplied());
            if hex_bytes(&hex) != Some(bytes) {
                // A drag in the picker is one undo step.
                if ui.input(|i| i.pointer.any_down()) && !self.state.picker_held {
                    self.state.picker_held = true;
                    self.edits.push(Edit::Begin);
                }
                self.set(path, hex.into());
            }
        }
        let id = self.id(&format!("{path}#hex"));
        let focused = ui.memory(|m| m.has_focus(id));
        let mut text = match &self.state.hex {
            Some((hex_id, text)) if *hex_id == id && focused => text.clone(),
            _ => stored,
        };
        let resp = ui.add(
            egui::TextEdit::singleline(&mut text)
                .id(id)
                .desired_width(90.0)
                .font(egui::TextStyle::Monospace),
        );
        self.track_focus(ui, id);
        if ui.memory(|m| m.has_focus(id)) {
            self.state.hex = Some((id, text.clone()));
        }
        if resp.changed() && parse_hex(text.trim()).is_some() {
            self.set(path, text.trim().to_lowercase().into());
        }
    }

    /// A timing value: the time field, **Set to playhead** for in and out,
    /// then reset (to 0) or, for out, clear (to the project end).
    fn time_row(&mut self, ui: &mut egui::Ui, field: Field, timing: &Timing) {
        let fps = self.time.grid.fps;
        let field_ui = |f: &mut Self, ui: &mut egui::Ui| {
            f.time_field(ui, field, timing);
            if field.kind() == time_field::Kind::Position
                && ui
                    .small_button("playhead")
                    .on_hover_text("Set to the playhead")
                    .clicked()
            {
                let n = time_field::frame_of(f.time.playhead, fps);
                f.set_timing(timing, field.set(timing, Some(n), fps));
            }
        };
        self.row_with(ui, field.label(), field_ui, |f, ui| {
            let (label, tip, target) = match field {
                Field::Out => ("clear", "Back to null: the project end", None),
                _ => ("reset", "Back to the default, 0", Some(0)),
            };
            let new = field.set(timing, target, fps);
            if ui
                .add_enabled(new != *timing, egui::Button::new(label).small())
                .on_hover_text(tip)
                .clicked()
            {
                f.set_timing(timing, new);
            }
        });
    }

    /// A video layer's `source_in`, read-only: trimming the clip's left
    /// edge sets it.
    fn source_in_row(&mut self, ui: &mut egui::Ui, source_in: f64) {
        let shown = time_field::format(source_in, time_field::Kind::Duration, &self.time.grid);
        self.row(ui, "Source in", None, |_, ui| {
            ui.monospace(shown).on_hover_text(format!(
                "The clip starts {source_in:.3} s into its file. Trimming its left edge \
                 changes it."
            ));
        });
    }

    /// Split, enabled while the playhead is inside the clip, at least a
    /// frame from either edge.
    fn split_row(&mut self, ui: &mut egui::Ui, timing: &Timing, source_in: f64) {
        let (t, fps) = (self.time.playhead, self.time.grid.fps);
        let can = mvs_core::video::split(timing, source_in, t, fps).is_some();
        self.row(ui, "", None, |f, ui| {
            let resp = ui
                .add_enabled(can, egui::Button::new("Split"))
                .on_hover_text("Split the clip at the playhead (S)")
                .on_disabled_hover_text(
                    "Put the playhead inside the clip, at least a frame from either edge",
                );
            if resp.clicked() {
                f.edits.push(Edit::Split);
            }
        });
    }

    fn set_timing(&mut self, old: &Timing, new: Timing) {
        if *old != new {
            self.edits.push(Edit::Timing(new));
        }
    }

    /// A time field: `bar:beat.ff`, `null` for a null out. Drag one beat a
    /// step (Shift a frame, Ctrl a bar); click to type.
    fn time_field(&mut self, ui: &mut egui::Ui, field: Field, timing: &Timing) {
        let id = self.id(field.path());
        let grid = self.time.grid;
        let kind = field.kind();
        let stored = field.get(timing);
        let shown = match stored {
            Some(t) => time_field::format(t, kind, &grid),
            None => "null".to_owned(),
        };
        let width = 80.0;
        let typing = matches!(&self.state.time_text, Some((tid, _)) if *tid == id);
        if typing {
            let mut text = self
                .state
                .time_text
                .as_ref()
                .map(|(_, t)| t.clone())
                .unwrap_or_default();
            let mut out = egui::TextEdit::singleline(&mut text)
                .id(id)
                .desired_width(width)
                .font(egui::TextStyle::Monospace)
                .show(ui);
            let resp = out.response;
            self.state.time_text = Some((id, text.clone()));
            if std::mem::take(&mut self.state.time_fresh) {
                // Opened with the value selected, so typing replaces it.
                out.state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::select_all_str(&text)));
                out.state.store(ui.ctx(), id);
                resp.request_focus();
            } else if !resp.has_focus() {
                // Enter or a click elsewhere commits; Esc cancels.
                self.state.time_text = None;
                if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    match time_field::parse(&text, kind, &grid) {
                        Ok(n) => {
                            self.state.time_error = None;
                            self.set_timing(timing, field.set(timing, Some(n), grid.fps));
                        }
                        Err(e) => self.state.time_error = Some((id, format!("`{text}`: {e}"))),
                    }
                }
            }
            return;
        }
        let error = match &self.state.time_error {
            Some((eid, e)) if *eid == id => Some(e.clone()),
            _ => None,
        };
        let mut label = egui::RichText::new(&shown).monospace();
        if error.is_some() {
            label = label.color(ui.visuals().error_fg_color);
        }
        let resp = ui
            .add(
                egui::Button::new(label)
                    .min_size(egui::vec2(width, 0.0))
                    .sense(egui::Sense::click_and_drag()),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text(match &error {
                Some(e) => format!("Not changed: {e}"),
                None => "Drag: a beat a step, Shift a frame, Ctrl a bar. Click to type \
                         5 (a bar), 5:3, 5:3.7 (frames) or 83.25 (seconds)"
                    .to_owned(),
            });
        if resp.clicked() {
            let text = if stored.is_some() {
                shown
            } else {
                String::new()
            };
            self.state.time_text = Some((id, text));
            self.state.time_error = None;
            self.state.time_fresh = true;
        }
        if resp.drag_started() {
            self.state.time_drag = 0.0;
            self.state.time_error = None;
            self.edits.push(Edit::Begin);
        }
        if resp.dragged() {
            self.state.time_drag += resp.drag_delta().x;
            let steps = (self.state.time_drag / TIME_STEP_PX).trunc();
            if steps != 0.0 {
                self.state.time_drag -= steps * TIME_STEP_PX;
                let by = ui.input(|i| {
                    if i.modifiers.shift {
                        Step::Frame
                    } else if i.modifiers.command {
                        Step::Bar
                    } else {
                        Step::Beat
                    }
                });
                let from = match stored {
                    Some(t) => time_field::frame_of(t, grid.fps),
                    None => frame_count(self.time.end, grid.fps) as i64,
                };
                let n = time_field::step(from, steps as i64, by, kind, &grid);
                self.set_timing(timing, field.set(timing, Some(n), grid.fps));
            }
        }
        if resp.drag_stopped() {
            self.edits.push(Edit::End);
        }
    }

    /// The font: a dropdown of the installed families, with a filter that
    /// has focus while it's open. A family that isn't installed stays
    /// selected and says so in red; a font file shows its path, and picking
    /// a family switches to it.
    fn font(&mut self, ui: &mut egui::Ui, font: &FontRef) {
        let families = self.families;
        let missing = |name: &str| families.contains(name) == Some(false);
        let not_installed = |ui: &egui::Ui, name: &str| {
            egui::RichText::new(format!("{name} (not installed)"))
                .color(ui.visuals().error_fg_color)
        };
        let (shown, tip) = match font {
            FontRef::Family(name) if missing(name) => (
                egui::RichText::new(name).color(ui.visuals().error_fg_color),
                format!("{name} isn't installed; another font is used"),
            ),
            FontRef::Family(name) => (name.into(), "The font family".to_owned()),
            FontRef::File(path) => (
                path.into(),
                format!("A font file: {path}. Picking a family switches to it"),
            ),
        };
        let current = match font {
            FontRef::Family(name) => Some(name.as_str()),
            FontRef::File(_) => None,
        };
        let id = self.id("content.font");
        let state = &mut *self.state;
        let combo = egui::ComboBox::from_id_salt(id)
            .selected_text(shown)
            .width(ui.available_width())
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            // Room for the filter above the list, which scrolls on its own.
            .height(FONT_LIST_HEIGHT + 200.0)
            .show_ui(ui, |ui| {
                ui.set_min_width(FONT_POPUP_WIDTH);
                let first = !state.font_open;
                let filter = ui.add(
                    egui::TextEdit::singleline(&mut state.font_filter)
                        .hint_text("Type to filter")
                        .desired_width(f32::INFINITY),
                );
                let enter = filter.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if first || enter {
                    filter.request_focus();
                }
                let names = families.names();
                let entries = matching(names.unwrap_or_default(), &state.font_filter);
                let mut picked = enter.then(|| entries.first().copied()).flatten();
                if let Some(name) = current.filter(|n| missing(n)) {
                    ui.label(not_installed(ui, name))
                        .on_hover_text("Another font is used");
                }
                if names.is_none() {
                    ui.weak("Looking for installed fonts…");
                } else if entries.is_empty() {
                    ui.weak("No family matches");
                }
                let row = ui.spacing().interact_size.y;
                let mut scroll = egui::ScrollArea::vertical()
                    .max_height(FONT_LIST_HEIGHT)
                    .auto_shrink([false, true]);
                let at = current.and_then(|c| entries.iter().position(|n| *n == c));
                if let Some(at) = at.filter(|_| first) {
                    // Opens with the selected family in view.
                    let step = row + ui.spacing().item_spacing.y;
                    scroll = scroll.vertical_scroll_offset((at as f32 - 3.0).max(0.0) * step);
                }
                scroll.show_rows(ui, row, entries.len(), |ui, rows| {
                    for &name in &entries[rows] {
                        if ui.selectable_label(Some(name) == current, name).clicked() {
                            picked = Some(name);
                        }
                    }
                });
                if picked.is_some() {
                    ui.close();
                }
                picked.map(str::to_owned)
            });
        combo.response.on_hover_text(tip);
        let opened = combo.inner;
        self.state.font_open = opened.is_some();
        if !self.state.font_open {
            self.state.font_filter.clear();
        }
        if let Some(name) = opened.flatten() {
            self.set("content.font", serde_json::json!({ "family": name }));
        }
    }

    /// A media path, read-only, with Replace… and the `error` the list row
    /// shows. No reset.
    /// The media file's row; with `show_error`, its error in full on a row
    /// below, where it can be selected and copied.
    fn media(&mut self, ui: &mut egui::Ui, label: &str, error: Option<String>, show_error: bool) {
        self.media_at(ui, label, "content.path", error, show_error);
    }

    /// As [`Fields::media`], for a file stored at `key`.
    fn media_at(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        key: &str,
        error: Option<String>,
        show_error: bool,
    ) {
        let path = self.get(key).as_str().unwrap_or_default().to_owned();
        self.row(ui, label, None, |f, ui| {
            if ui
                .button("Replace…")
                .on_hover_text("Pick another file")
                .clicked()
            {
                f.edits.push(Edit::Replace);
            }
            if let Some(error) = &error {
                ui.colored_label(ui.visuals().error_fg_color, "error")
                    .on_hover_text(error);
            }
            ui.add(egui::Label::new(&path).truncate())
                .on_hover_text(&path);
        });
        if let Some(error) = error.filter(|_| show_error) {
            self.error_row(ui, &error);
        }
    }

    /// A message across the field column, wrapped, in monospace and the
    /// error color. Labels are selectable, so it can be copied.
    fn error_row(&self, ui: &mut egui::Ui, text: &str) {
        ui.label("");
        ui.vertical(|ui| {
            ui.set_width(self.field_width);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .monospace()
                        .color(ui.visuals().error_fg_color),
                )
                .wrap(),
            );
        });
        ui.label("");
        ui.end_row();
    }
}

/// A serde name as a dropdown shows it: `blur_extend` → `blur extend`.
pub(crate) fn option_label(name: &str) -> String {
    name.replace('_', " ")
}

/// A default value for the reset button's tooltip.
fn show_default(v: &Value) -> String {
    match v {
        Value::String(s) => option_label(s),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn step_decimals_show_the_step() {
        assert_eq!(step_decimals(5.0), 0);
        assert_eq!(step_decimals(0.5), 1);
        assert_eq!(step_decimals(0.25), 2);
        assert_eq!(step_decimals(0.001), 3);
        assert_eq!(step_decimals(1.0 / 3.0), 6);
    }
    use super::*;
    use mvs_core::project::{BlendMode, Fit, LayerId, TextAlign, TextAnchor};

    macro_rules! all_parse {
        ($ty:ty, $options:expr) => {
            for o in $options {
                serde_json::from_value::<$ty>(Value::from(*o))
                    .unwrap_or_else(|e| panic!("{o:?} isn't a variant: {e}"));
            }
        };
    }

    #[test]
    fn dropdown_options_are_variants() {
        all_parse!(BlendMode, BLEND_MODES);
        all_parse!(Fit, FITS);
        all_parse!(TextAlign, ALIGNS);
        all_parse!(TextAnchor, ANCHORS);
        assert_eq!(FITS.len(), 5);
        assert_eq!(ANCHORS.len(), 9);
        assert_eq!(option_label("blur_extend"), "blur extend");
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(to_hex([255, 0, 128, 255]), "#ff0080");
        assert_eq!(to_hex([0, 0, 0, 0xb3]), "#000000b3");
        for hex in ["#ff0080", "#000000b3", "#12345678"] {
            assert_eq!(to_hex(hex_bytes(hex).unwrap()), hex);
        }
        assert_eq!(hex_bytes("#FFFFFF"), Some([255; 4]));
        assert_eq!(hex_bytes("white"), None);
    }

    #[test]
    fn values_by_path() {
        let layer = Layer::new(LayerId(3), "a", 9, Content::Text(TextContent::default()));
        let json = serde_json::to_value(&layer).unwrap();
        assert_eq!(
            value_at(&json, "compositing.transform.scale_x"),
            Some(&Value::from(1.0))
        );
        assert_eq!(
            value_at(&json, "content.shadow.color"),
            Some(&Value::from("#000000b3"))
        );
        assert_eq!(value_at(&json, "content.nope"), None);
        assert_eq!(value_at(&json, "seed"), Some(&Value::from(9)));
    }

    #[test]
    fn defaults_keep_the_content_type() {
        let mut layer = Layer::new(
            LayerId(3),
            "bg",
            77,
            Content::Image(ImageContent {
                path: "bg.png".into(),
                fit: Fit::Cover,
                ..ImageContent::default()
            }),
        );
        layer.compositing.opacity = 0.5;
        let d = defaults_for(&layer);
        assert_eq!(d.seed, 1);
        assert_eq!(d.compositing.opacity, 1.0);
        let Content::Image(img) = d.content else {
            panic!("not an image");
        };
        assert_eq!(img.fit, Fit::Contain);
    }

    #[test]
    fn coarse_drags_snap_to_steps_in_range() {
        assert_eq!(coarse_value(13.7, 10.0, None), 10.0);
        assert_eq!(coarse_value(15.0, 10.0, None), 20.0);
        assert_eq!(coarse_value(-26.0, 10.0, None), -30.0);
        // A text size can't reach 0: the range's end wins.
        assert_eq!(coarse_value(3.0, 10.0, Some(&(1.0..=2000.0))), 1.0);
        assert_eq!(coarse_value(2004.0, 10.0, Some(&(1.0..=2000.0))), 2000.0);
    }

    #[test]
    fn seeds_stay_exact_in_the_field() {
        for e in [0, 1, 42, u64::MAX] {
            let s = seed_from(e);
            assert!(s <= MAX_SEED);
            assert_eq!(s as f64 as u64, s);
        }
        assert_ne!(seed_from(1), seed_from(2));
    }
}
