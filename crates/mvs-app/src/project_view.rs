//! The Project view (`features/project-settings.md`): the inspector when the
//! Project row is selected. An info block, then the settings saved with the
//! project, in the inspector's sections and fields ([`crate::form`]).
//!
//! Like the inspector, it only reports what the user did as
//! [`ProjectEdit`]s; the app turns them into commands and gestures.
//!
//! Number fields apply a typed value when it's committed (Enter or leaving
//! the field), not on each keystroke: typing `24` would set fps to 2 first,
//! and a width can't be rounded to even while it's half typed.

use std::ops::RangeInclusive;

use eframe::egui;
use mvs_core::project::Project;
use serde_json::Value;

use crate::form::{self, CoarseDrag, Gesture};
use crate::inspector::value_at;
use crate::time_field::{self, Grid, Kind};

/// Something the user did in the Project view.
#[derive(Clone, Debug, PartialEq)]
pub enum ProjectEdit {
    /// A gesture starts (a drag, a preset): the edits until
    /// [`ProjectEdit::End`] are one undo step.
    Begin,
    End,
    /// Sets the project setting at a path (`Command::SetProjectSetting`).
    Set(String, Value),
    /// Sets the head padding, moving the layers with the song
    /// (`Project::head_padding_change`).
    HeadPadding(f64),
}

impl From<Gesture> for ProjectEdit {
    fn from(g: Gesture) -> Self {
        match g {
            Gesture::Begin => ProjectEdit::Begin,
            Gesture::End => ProjectEdit::End,
        }
    }
}

/// The decoded song, as the info block shows it.
#[derive(Clone, Copy, Debug)]
pub struct SongInfo {
    /// Seconds.
    pub len: f64,
    pub sample_rate: u32,
    /// The file's own channel count, before the downmix to stereo.
    pub channels: usize,
}

/// What the view shows besides the project.
pub struct ProjectInfo<'a> {
    pub project: &'a Project,
    /// The project file's full path; `None` before the first save.
    pub path: Option<String>,
    /// `None` until the song is decoded.
    pub song: Option<SongInfo>,
    /// The project end in seconds, and its frame count.
    pub end: f64,
    pub frames: u64,
}

/// Output size presets: label, width, height.
pub const SIZE_PRESETS: &[(&str, u32, u32)] = &[
    ("1080p", 1920, 1080),
    ("1440p", 2560, 1440),
    ("4K", 3840, 2160),
    ("Vertical 1080p", 1080, 1920),
];
pub const FPS_PRESETS: &[u32] = &[24, 25, 30, 50, 60];

/// The largest output side `Project::validate` takes, even.
const MAX_SIDE: u32 = 16384;
/// The longest padding a field drags or types to: an hour.
const MAX_PADDING: f64 = 3600.0;
/// The crossover fields' range, the analysis range (`audio.md`).
const HZ: RangeInclusive<f64> = 20.0..=20_000.0;

/// The setting paths whose change restarts the script layers once the edit
/// ends: their simulated state was built at the old size or frame rate.
pub const RESTART_PATHS: &[&str] = &["output.width", "output.height", "output.fps"];

/// An output side as H.264 4:2:0 needs it: even, rounding up, in range.
pub fn even_side(v: u32) -> u32 {
    (v + v % 2).clamp(2, MAX_SIDE)
}

/// The preset a size matches, if any.
pub fn size_preset(width: u32, height: u32) -> Option<&'static str> {
    SIZE_PRESETS
        .iter()
        .find(|&&(_, w, h)| (w, h) == (width, height))
        .map(|&(name, ..)| name)
}

/// Seconds as `m:ss`, rounding down.
pub fn clock_text(secs: f64) -> String {
    let s = secs.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A channel count as the info block says it.
pub fn channels_text(n: usize) -> String {
    match n {
        1 => "mono".into(),
        2 => "stereo".into(),
        n => format!("{n} channels, mixed to stereo"),
    }
}

/// The output size in a project's JSON.
fn output_size(json: &Value) -> (u32, u32) {
    let side = |key: &str| {
        let n = value_at(json, &format!("output.{key}")).and_then(Value::as_u64);
        n.unwrap_or_default() as u32
    };
    (side("width"), side("height"))
}

/// Shows the view and returns what the user did.
pub fn show(ui: &mut egui::Ui, info: &ProjectInfo) -> Vec<ProjectEdit> {
    let mut v = View {
        json: serde_json::to_value(info.project).unwrap_or_default(),
        defaults: serde_json::to_value(Project::default()).unwrap_or_default(),
        grid: Grid::of(info.project),
        field_width: 0.0,
        edits: Vec::new(),
    };
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            v.field_width = form::field_width(ui);
            ui.indent("project", |ui| {
                ui.strong("Project");
                form::grid(&mut v, ui, "project_info", |v, ui| v.info(ui, info));
            });
            v.sections(ui);
        });
    v.edits
}

/// One frame of the view.
struct View {
    /// The project's settings and their defaults, read by path.
    json: Value,
    defaults: Value,
    grid: Grid,
    field_width: f32,
    edits: Vec<ProjectEdit>,
}

impl View {
    fn get(&self, path: &str) -> &Value {
        value_at(&self.json, path).unwrap_or(&Value::Null)
    }

    fn default(&self, path: &str) -> &Value {
        value_at(&self.defaults, path).unwrap_or(&Value::Null)
    }

    fn row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        field: impl FnOnce(&mut Self, &mut egui::Ui),
        last: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        let width = self.field_width;
        form::row(self, ui, (label, None), width, field, last);
    }

    /// A row whose last column resets `path` to its default.
    fn row_reset(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        path: &str,
        field: impl FnOnce(&mut Self, &mut egui::Ui),
    ) {
        self.row(ui, label, field, |v, ui| {
            let default = v.default(path).clone();
            let tip = format!("Back to the default, {default}");
            if form::reset_button(ui, *v.get(path) != default, tip) {
                v.set(path, default);
            }
        });
    }

    fn info(&mut self, ui: &mut egui::Ui, info: &ProjectInfo) {
        let text = |v: &mut Self, ui: &mut egui::Ui, label: &str, text: String| {
            let field = |_: &mut Self, ui: &mut egui::Ui| {
                ui.add(egui::Label::new(text).wrap());
            };
            v.row(ui, label, field, |_, _| {});
        };
        let end = format!(
            "{} bars ({})",
            time_field::format(info.end, Kind::Duration, &self.grid),
            clock_text(info.end)
        );
        text(self, ui, "Duration", end);
        if let Some(s) = info.song {
            let song = format!(
                "{}, {} Hz, {}",
                clock_text(s.len),
                s.sample_rate,
                channels_text(s.channels)
            );
            text(self, ui, "Audio", song);
        }
        text(self, ui, "Frames", info.frames.to_string());
        let path = info.path.clone().unwrap_or_else(|| "Not saved yet".into());
        text(self, ui, "File", path);
    }

    fn sections(&mut self, ui: &mut egui::Ui) {
        form::section(self, ui, "Output", true, |v, ui| {
            v.size_row(ui);
            v.side_row(ui, "Width", "output.width");
            v.side_row(ui, "Height", "output.height");
            v.fps_row(ui);
            let path = "output.linear_blending";
            v.row_reset(ui, "Linear", path, |v, ui| {
                let mut on = v.get(path).as_bool().unwrap_or_default();
                if ui
                    .checkbox(&mut on, "")
                    .on_hover_text("Composite in linear light (on) or classic sRGB (off)")
                    .changed()
                {
                    v.set(path, on.into());
                }
            });
        });
        form::section(self, ui, "Padding", true, |v, ui| {
            let range = 0.0..=MAX_PADDING;
            v.seconds_row(ui, "Head", "padding.head", range.clone(), |s| {
                ProjectEdit::HeadPadding(s)
            });
            v.seconds_row(ui, "Tail", "padding.tail", range, |s| {
                ProjectEdit::Set("padding.tail".into(), s.into())
            });
        });
        form::section(self, ui, "Tempo", true, |v, ui| {
            let path = "tempo.bpm";
            v.row_reset(ui, "BPM", path, |v, ui| {
                let bpm = v.get(path).as_f64().unwrap_or_default();
                let mut new = bpm;
                let resp = ui
                    .add(form::bpm_drag(&mut new).update_while_editing(false))
                    .on_hover_text("Drag, or double-click to type");
                v.drag(&resp, path, (new != bpm).then(|| new.into()));
            });
            let range = -MAX_PADDING..=MAX_PADDING;
            v.seconds_row(ui, "First beat", "tempo.first_beat", range, |s| {
                ProjectEdit::Set("tempo.first_beat".into(), s.into())
            });
            let path = "tempo.beats_per_bar";
            v.row_reset(ui, "Beats/bar", path, |v, ui| {
                let n = v.get(path).as_u64().unwrap_or(1);
                let mut new = n;
                let resp = ui.add(
                    egui::DragValue::new(&mut new)
                        .range(1..=16)
                        .speed(0.2)
                        .update_while_editing(false)
                        .clamp_existing_to_range(false),
                );
                v.drag(&resp, path, (new != n).then(|| new.into()));
            });
        });
        form::section(self, ui, "Analysis", true, |v, ui| {
            v.hz_row(ui, "Bass/mid", "analysis.bass_mid_hz");
            v.hz_row(ui, "Mid/treble", "analysis.mid_treble_hz");
        });
    }

    fn set(&mut self, path: &str, value: Value) {
        self.edits.push(ProjectEdit::Set(path.into(), value));
    }

    /// A drag field's edits ([`form::drag_edits`]): `edit` when the value
    /// changed, if it gives one.
    fn drag_with(&mut self, resp: &egui::Response, edit: Option<ProjectEdit>) {
        let mark = |v: &mut Self, g: Gesture| v.edits.push(g.into());
        form::drag_edits(self, resp, mark, |v| v.edits.extend(edit));
    }

    /// [`View::drag_with`] setting `path`.
    fn drag(&mut self, resp: &egui::Response, path: &str, value: Option<Value>) {
        self.drag_with(resp, value.map(|v| ProjectEdit::Set(path.into(), v)));
    }

    /// The output size, in one undo step.
    fn set_size(&mut self, (w, h): (u32, u32)) {
        self.edits.push(ProjectEdit::Begin);
        self.set("output.width", w.into());
        self.set("output.height", h.into());
        self.edits.push(ProjectEdit::End);
    }

    fn size_row(&mut self, ui: &mut egui::Ui) {
        self.row(
            ui,
            "Size",
            |v, ui| {
                let (w, h) = output_size(&v.json);
                let current = size_preset(w, h).unwrap_or("Custom");
                let mut picked = None;
                egui::ComboBox::from_id_salt("output_size")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for &(name, pw, ph) in SIZE_PRESETS {
                            let label = format!("{name} ({pw}×{ph})");
                            if ui.selectable_label(name == current, label).clicked() {
                                picked = Some((pw, ph));
                            }
                        }
                    });
                if let Some(size) = picked.filter(|&s| s != (w, h)) {
                    v.set_size(size);
                }
            },
            |v, ui| {
                let (size, default) = (output_size(&v.json), output_size(&v.defaults));
                let tip = format!("Back to the default, {}×{}", default.0, default.1);
                if form::reset_button(ui, size != default, tip) {
                    v.set_size(default);
                }
            },
        );
    }

    /// A width or height: even values only, dragging by 2 and rounding odd
    /// typed values up. The Size row resets both.
    fn side_row(&mut self, ui: &mut egui::Ui, label: &str, path: &str) {
        self.row(
            ui,
            label,
            |v, ui| {
                let side = v.get(path).as_u64().unwrap_or_default() as u32;
                let mut n = side;
                let resp = ui
                    .add(
                        egui::DragValue::new(&mut n)
                            .range(2..=MAX_SIDE)
                            .speed(2.0)
                            .suffix(" px")
                            .update_while_editing(false),
                    )
                    .on_hover_text("Drag, or double-click to type; odd values round up");
                let n = even_side(n);
                v.drag(&resp, path, (n != side).then(|| n.into()));
            },
            |_, _| {},
        );
    }

    fn fps_row(&mut self, ui: &mut egui::Ui) {
        let path = "output.fps";
        self.row_reset(ui, "fps", path, |v, ui| {
            let fps = v.get(path).as_u64().unwrap_or_default() as u32;
            let current = if FPS_PRESETS.contains(&fps) {
                fps.to_string()
            } else {
                "Custom".into()
            };
            let mut picked = None;
            egui::ComboBox::from_id_salt("output_fps")
                .selected_text(current)
                .width(56.0)
                .show_ui(ui, |ui| {
                    for &p in FPS_PRESETS {
                        if ui.selectable_label(p == fps, p.to_string()).clicked() {
                            picked = Some(p);
                        }
                    }
                });
            if let Some(p) = picked.filter(|&p| p != fps) {
                v.set(path, p.into());
            }
            let mut n = fps;
            let resp = ui
                .add(
                    egui::DragValue::new(&mut n)
                        .range(1..=240)
                        .speed(0.2)
                        .update_while_editing(false),
                )
                .on_hover_text("Drag, or double-click to type");
            v.drag(&resp, path, (n != fps).then(|| n.into()));
        });
    }

    /// Seconds to the millisecond: 10 ms per pixel, Shift 1 ms, Ctrl steps
    /// of one beat. `edit` is what a new value sends: head padding moves
    /// the layers along.
    fn seconds_row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        path: &str,
        range: RangeInclusive<f64>,
        edit: impl Fn(f64) -> ProjectEdit,
    ) {
        let beat = self.grid.beat_len;
        let secs = self.get(path).as_f64().unwrap_or_default();
        self.row(
            ui,
            label,
            |v, ui| {
                let coarse = CoarseDrag::new(ui, Some(beat));
                let mut s = secs;
                let resp = ui
                    .add(
                        egui::DragValue::new(&mut s)
                            .range(range.clone())
                            .speed(coarse.speed(0.01))
                            .fixed_decimals(3)
                            .suffix(" s")
                            .update_while_editing(false)
                            .clamp_existing_to_range(false),
                    )
                    .on_hover_text(
                        "Drag (Shift: finer, Ctrl: steps of a beat), or double-click to type",
                    );
                let s = coarse.snap(&resp, s, Some(&range));
                v.drag_with(&resp, (s != secs).then(|| edit(s)));
            },
            |v, ui| {
                let default = v.default(path).as_f64().unwrap_or_default();
                let tip = format!("Back to the default, {default} s");
                if form::reset_button(ui, secs != default, tip) {
                    v.edits.push(edit(default));
                }
            },
        );
    }

    /// A crossover in Hz, dragged on a log scale (about 1 % per pixel).
    fn hz_row(&mut self, ui: &mut egui::Ui, label: &str, path: &str) {
        self.row_reset(ui, label, path, |v, ui| {
            let hz = v.get(path).as_f64().unwrap_or(1.0);
            let mut log = hz.ln();
            let range = HZ.start().ln()..=HZ.end().ln();
            let resp = ui
                .add(
                    egui::DragValue::new(&mut log)
                        .range(range)
                        .speed(0.01)
                        .custom_formatter(|x, _| format!("{:.0} Hz", x.exp()))
                        .custom_parser(|s| {
                            let s = s.trim().trim_end_matches("Hz").trim();
                            s.parse::<f64>().ok().filter(|v| *v > 0.0).map(f64::ln)
                        })
                        .update_while_editing(false)
                        .clamp_existing_to_range(false),
                )
                .on_hover_text("Drag, or double-click to type");
            // Not rounded: a drag of 1 % at 20 Hz would round back.
            let new = log.exp();
            let changed = (new - hz).abs() > 1e-9 * hz;
            v.drag(&resp, path, changed.then(|| new.into()));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_are_even_rounding_up() {
        assert_eq!(even_side(1080), 1080);
        assert_eq!(even_side(1081), 1082);
        assert_eq!(even_side(1), 2);
        assert_eq!(even_side(0), 2);
        assert_eq!(even_side(16383), 16384);
        assert_eq!(even_side(20000), 16384);
    }

    #[test]
    fn presets_match_exact_sizes() {
        assert_eq!(size_preset(1920, 1080), Some("1080p"));
        assert_eq!(size_preset(1080, 1920), Some("Vertical 1080p"));
        assert_eq!(size_preset(1920, 1082), None);
        let default = Project::default().output;
        assert!(size_preset(default.width, default.height).is_some());
        assert!(FPS_PRESETS.contains(&default.fps));
    }

    #[test]
    fn clock_text_is_minutes_and_seconds() {
        assert_eq!(clock_text(0.0), "0:00");
        assert_eq!(clock_text(65.9), "1:05");
        assert_eq!(clock_text(3600.0), "60:00");
        assert_eq!(clock_text(-1.0), "0:00");
    }

    #[test]
    fn channel_counts_read_plainly() {
        assert_eq!(channels_text(1), "mono");
        assert_eq!(channels_text(2), "stereo");
        assert_eq!(channels_text(6), "6 channels, mixed to stereo");
    }

    /// Every path the view reads and resets has a default.
    #[test]
    fn setting_paths_have_defaults() {
        let defaults = serde_json::to_value(Project::default()).unwrap();
        assert_eq!(output_size(&defaults), (1920, 1080));
        for path in [
            "output.fps",
            "output.linear_blending",
            "padding.head",
            "padding.tail",
            "tempo.bpm",
            "tempo.first_beat",
            "tempo.beats_per_bar",
            "analysis.bass_mid_hz",
            "analysis.mid_treble_hz",
        ] {
            assert!(value_at(&defaults, path).is_some(), "{path}");
        }
    }
}
