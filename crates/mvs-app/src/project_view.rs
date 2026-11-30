//! The Project view (`features/project-settings.md`): the inspector when the
//! Project row is selected. An info block, then the settings saved with the
//! project, in the inspector's sections ([`crate::form`]).
//!
//! Like the inspector, it only reports what the user did as
//! [`ProjectEdit`]s; the app turns them into commands and gestures.

use std::ops::RangeInclusive;

use eframe::egui;
use mvs_core::project::Project;
use serde_json::Value;

use crate::form;
use crate::inspector::{COARSE_STEPS_PER_PX, coarse_value};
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

/// What the view shows besides the project.
pub struct ProjectInfo<'a> {
    pub project: &'a Project,
    /// The project file's full path; `None` before the first save.
    pub path: Option<String>,
    /// The decoded song's length and sample rate, once loaded.
    pub audio: Option<(f64, u32)>,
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

/// The tempo field, shared with the transport: a drag field in BPM.
pub fn bpm_drag(bpm: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(bpm)
        .range(10.0..=999.0)
        .speed(0.05)
        .max_decimals(3)
        .suffix(" BPM")
}

/// Shows the view and returns what the user did.
pub fn show(ui: &mut egui::Ui, info: &ProjectInfo) -> Vec<ProjectEdit> {
    let mut v = View {
        project: info.project,
        defaults: Project::default(),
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
struct View<'a> {
    project: &'a Project,
    defaults: Project,
    grid: Grid,
    field_width: f32,
    edits: Vec<ProjectEdit>,
}

impl View<'_> {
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

    fn info(&mut self, ui: &mut egui::Ui, info: &ProjectInfo) {
        let text = |v: &mut Self, ui: &mut egui::Ui, label: &str, text: String| {
            v.row(
                ui,
                label,
                |_, ui| {
                    ui.add(egui::Label::new(text).wrap());
                },
                |_, _| {},
            );
        };
        let end = format!(
            "{} ({})",
            time_field::format(info.end, Kind::Duration, &self.grid),
            clock_text(info.end)
        );
        text(self, ui, "Duration", end);
        if let Some((len, rate)) = info.audio {
            text(
                self,
                ui,
                "Audio",
                format!("{} at {rate} Hz", clock_text(len)),
            );
        }
        text(self, ui, "Frames", info.frames.to_string());
        let path = info.path.clone().unwrap_or_else(|| "Not saved yet".into());
        text(self, ui, "File", path);
    }

    fn sections(&mut self, ui: &mut egui::Ui) {
        let o = self.project.output.clone();
        form::section(self, ui, "Output", true, |v, ui| {
            v.size_row(ui, &o);
            v.side_row(ui, "Width", "output.width", o.width);
            v.side_row(ui, "Height", "output.height", o.height);
            v.fps_row(ui, o.fps);
            v.row(
                ui,
                "Linear",
                |v, ui| {
                    let mut on = o.linear_blending;
                    if ui
                        .checkbox(&mut on, "")
                        .on_hover_text("Composite in linear light (on) or classic sRGB (off)")
                        .changed()
                    {
                        v.set("output.linear_blending", on.into());
                    }
                },
                |v, ui| {
                    let default = v.defaults.output.linear_blending;
                    if v.reset(ui, o.linear_blending != default, &default.to_string()) {
                        v.set("output.linear_blending", default.into());
                    }
                },
            );
        });
        let p = self.project.padding.clone();
        form::section(self, ui, "Padding", true, |v, ui| {
            v.seconds_row(ui, "Head", "padding.head", p.head, 0.0..=MAX_PADDING);
            v.seconds_row(ui, "Tail", "padding.tail", p.tail, 0.0..=MAX_PADDING);
        });
        let t = self.project.tempo.clone();
        form::section(self, ui, "Tempo", true, |v, ui| {
            v.row(
                ui,
                "BPM",
                |v, ui| {
                    let mut bpm = t.bpm;
                    let resp = ui
                        .add(bpm_drag(&mut bpm))
                        .on_hover_text("Drag, or double-click to type");
                    v.drag(&resp, "tempo.bpm", (bpm != t.bpm).then(|| bpm.into()));
                },
                |v, ui| {
                    let default = v.defaults.tempo.bpm;
                    if v.reset(ui, t.bpm != default, &format!("{default}")) {
                        v.set("tempo.bpm", default.into());
                    }
                },
            );
            let range = -MAX_PADDING..=MAX_PADDING;
            v.seconds_row(ui, "First beat", "tempo.first_beat", t.first_beat, range);
            v.row(
                ui,
                "Beats/bar",
                |v, ui| {
                    let mut n = t.beats_per_bar;
                    let resp = ui.add(
                        egui::DragValue::new(&mut n)
                            .range(1..=16)
                            .speed(0.2)
                            .clamp_existing_to_range(false),
                    );
                    let path = "tempo.beats_per_bar";
                    v.drag(&resp, path, (n != t.beats_per_bar).then(|| n.into()));
                },
                |v, ui| {
                    let default = v.defaults.tempo.beats_per_bar;
                    if v.reset(ui, t.beats_per_bar != default, &default.to_string()) {
                        v.set("tempo.beats_per_bar", default.into());
                    }
                },
            );
        });
        let a = self.project.analysis.clone();
        form::section(self, ui, "Analysis", true, |v, ui| {
            v.hz_row(ui, "Bass/mid", "analysis.bass_mid_hz", a.bass_mid_hz);
            v.hz_row(ui, "Mid/treble", "analysis.mid_treble_hz", a.mid_treble_hz);
        });
    }

    fn set(&mut self, path: &str, value: Value) {
        self.edits.push(ProjectEdit::Set(path.into(), value));
    }

    /// A drag field's edits: one undo step per drag. `value` is the new
    /// value when it changed.
    fn drag(&mut self, resp: &egui::Response, path: &str, value: Option<Value>) {
        if resp.drag_started() {
            self.edits.push(ProjectEdit::Begin);
        }
        if let Some(value) = value.filter(|_| resp.changed()) {
            self.set(path, value);
        }
        if resp.drag_stopped() {
            self.edits.push(ProjectEdit::End);
        }
    }

    /// The reset button, enabled when the value isn't the default. Returns
    /// whether it was clicked.
    fn reset(&mut self, ui: &mut egui::Ui, differs: bool, default: &str) -> bool {
        ui.add_enabled(differs, egui::Button::new("reset").small())
            .on_hover_text(format!("Back to the default, {default}"))
            .clicked()
    }

    /// Several settings in one undo step.
    fn set_all(&mut self, values: &[(&str, Value)]) {
        self.edits.push(ProjectEdit::Begin);
        for (path, value) in values {
            self.set(path, value.clone());
        }
        self.edits.push(ProjectEdit::End);
    }

    fn size_row(&mut self, ui: &mut egui::Ui, o: &mvs_core::project::Output) {
        self.row(
            ui,
            "Size",
            |v, ui| {
                let current = size_preset(o.width, o.height).unwrap_or("Custom");
                let mut picked = None;
                egui::ComboBox::from_id_salt("output_size")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for &(name, w, h) in SIZE_PRESETS {
                            let label = format!("{name} ({w}×{h})");
                            if ui.selectable_label(name == current, label).clicked() {
                                picked = Some((w, h));
                            }
                        }
                    });
                if let Some((w, h)) = picked.filter(|&s| s != (o.width, o.height)) {
                    v.set_all(&[("output.width", w.into()), ("output.height", h.into())]);
                }
            },
            |v, ui| {
                let d = v.defaults.output.clone();
                let differs = (o.width, o.height) != (d.width, d.height);
                if v.reset(ui, differs, &format!("{}×{}", d.width, d.height)) {
                    v.set_all(&[
                        ("output.width", d.width.into()),
                        ("output.height", d.height.into()),
                    ]);
                }
            },
        );
    }

    /// A width or height: even values only, dragging by 2.
    fn side_row(&mut self, ui: &mut egui::Ui, label: &str, path: &str, side: u32) {
        self.row(
            ui,
            label,
            |v, ui| {
                let mut n = side;
                let resp = ui
                    .add(
                        egui::DragValue::new(&mut n)
                            .range(2..=MAX_SIDE)
                            .speed(2.0)
                            .suffix(" px"),
                    )
                    .on_hover_text("Drag, or double-click to type; odd values round up");
                let n = even_side(n);
                v.drag(&resp, path, (n != side).then(|| n.into()));
            },
            |_, _| {},
        );
    }

    fn fps_row(&mut self, ui: &mut egui::Ui, fps: u32) {
        self.row(
            ui,
            "fps",
            |v, ui| {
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
                    v.set("output.fps", p.into());
                }
                let mut n = fps;
                let resp = ui
                    .add(egui::DragValue::new(&mut n).range(1..=240).speed(0.2))
                    .on_hover_text("Drag, or double-click to type");
                v.drag(&resp, "output.fps", (n != fps).then(|| n.into()));
            },
            |v, ui| {
                let default = v.defaults.output.fps;
                if v.reset(ui, fps != default, &default.to_string()) {
                    v.set("output.fps", default.into());
                }
            },
        );
    }

    /// Seconds to the millisecond: 10 ms per pixel, Shift 1 ms, Ctrl steps
    /// of one beat. Head padding moves the layers along.
    fn seconds_row(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        path: &str,
        secs: f64,
        range: RangeInclusive<f64>,
    ) {
        let beat = self.grid.beat_len;
        self.row(
            ui,
            label,
            |v, ui| {
                let coarse = ui.input(|i| i.modifiers.command);
                let speed = if coarse {
                    beat * COARSE_STEPS_PER_PX
                } else {
                    0.01
                };
                let mut s = secs;
                let resp = ui
                    .add(
                        egui::DragValue::new(&mut s)
                            .range(range.clone())
                            .speed(speed)
                            .fixed_decimals(3)
                            .suffix(" s")
                            .clamp_existing_to_range(false),
                    )
                    .on_hover_text(
                        "Drag (Shift: finer, Ctrl: steps of a beat), or double-click to type",
                    );
                if coarse && resp.dragged() && resp.changed() {
                    s = coarse_value(s, beat, Some(&range));
                }
                v.seconds_edits(Some(&resp), path, (s != secs).then_some(s));
            },
            |v, ui| {
                if v.reset(ui, secs != 0.0, "0 s") {
                    v.seconds_edits(None, path, Some(0.0));
                }
            },
        );
    }

    /// [`View::drag`] for a seconds field, sending head padding as its own
    /// edit. `resp` is `None` for a click.
    fn seconds_edits(&mut self, resp: Option<&egui::Response>, path: &str, secs: Option<f64>) {
        let (started, changed, stopped) = match resp {
            Some(r) => (r.drag_started(), r.changed(), r.drag_stopped()),
            None => (false, true, false),
        };
        if started {
            self.edits.push(ProjectEdit::Begin);
        }
        if let Some(s) = secs.filter(|_| changed) {
            self.edits.push(match path {
                "padding.head" => ProjectEdit::HeadPadding(s),
                _ => ProjectEdit::Set(path.into(), s.into()),
            });
        }
        if stopped {
            self.edits.push(ProjectEdit::End);
        }
    }

    /// A crossover in Hz, dragged on a log scale (about 1 % per pixel).
    fn hz_row(&mut self, ui: &mut egui::Ui, label: &str, path: &str, hz: f64) {
        self.row(
            ui,
            label,
            |v, ui| {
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
                            .clamp_existing_to_range(false),
                    )
                    .on_hover_text("Drag, or double-click to type");
                // Not rounded: a drag of 1 % at 20 Hz would round back.
                let new = log.exp();
                let changed = (new - hz).abs() > 1e-9 * hz;
                v.drag(&resp, path, changed.then(|| new.into()));
            },
            |v, ui| {
                let d = &v.defaults.analysis;
                let default = match path {
                    "analysis.bass_mid_hz" => d.bass_mid_hz,
                    _ => d.mid_treble_hz,
                };
                if v.reset(ui, hz != default, &format!("{default} Hz")) {
                    v.set(path, default.into());
                }
            },
        );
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
}
