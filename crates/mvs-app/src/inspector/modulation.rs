//! The modulation editor (`features/modulation.md` → UI): the **mod** button
//! on every modulatable number field, and the inline editor it opens under
//! the field: source, chain stages (collapsed while neutral), easing with a
//! curve preview, polarity, amount and a live meter.

use eframe::egui;
use mvs_core::modulation::easing::Easing;
use mvs_core::modulation::keyframes::{Ease, amount_at, amount_path};
use mvs_core::modulation::params::Param;
use mvs_core::modulation::rate::{Clock, rate_path};
use mvs_core::modulation::{
    AudioFeature, Lfo, MAX_SEED, MAX_WINDOW, MIN_RATE, Modulator, Random, Shape, Source,
    default_seed,
};
use mvs_core::time::frame_time;

use super::{Edit, Fields, Unit, option_label};

const SECONDS: Unit = Unit {
    factor: 1.0,
    suffix: " s",
    decimals: 3,
    speed: 0.005,
    coarse: None,
};
const BEATS: Unit = Unit {
    factor: 1.0,
    suffix: " beats",
    decimals: 3,
    speed: 0.01,
    coarse: None,
};
const HERTZ: Unit = Unit {
    factor: 1.0,
    suffix: " Hz",
    decimals: 0,
    speed: 1.0,
    coarse: None,
};
const PLAIN: Unit = Unit {
    factor: 1.0,
    suffix: "",
    decimals: 3,
    speed: 0.005,
    coarse: None,
};
const FRACTION: Unit = Unit {
    factor: 100.0,
    suffix: " %",
    decimals: 1,
    speed: 0.5,
    coarse: None,
};

/// The rate field's maximum, in bars. The core has none.
const MAX_RATE_BARS: f64 = 128.0;

/// The source picker's entries.
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Rms,
    Bass,
    Mid,
    Treble,
    Band,
    Lfo,
    Random,
}

impl Pick {
    const ALL: [Pick; 7] = [
        Pick::Bass,
        Pick::Mid,
        Pick::Treble,
        Pick::Rms,
        Pick::Band,
        Pick::Lfo,
        Pick::Random,
    ];

    fn of(source: &Source) -> Self {
        match source {
            Source::Audio(AudioFeature::Rms) => Pick::Rms,
            Source::Audio(AudioFeature::Bass) => Pick::Bass,
            Source::Audio(AudioFeature::Mid) => Pick::Mid,
            Source::Audio(AudioFeature::Treble) => Pick::Treble,
            Source::Audio(AudioFeature::Band { .. }) => Pick::Band,
            Source::Lfo(_) => Pick::Lfo,
            Source::Random(_) => Pick::Random,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Pick::Rms => "audio: level (RMS)",
            Pick::Bass => "audio: bass",
            Pick::Mid => "audio: mid",
            Pick::Treble => "audio: treble",
            Pick::Band => "audio: band",
            Pick::Lfo => "tempo LFO",
            Pick::Random => "random",
        }
    }

    /// A fresh source of this kind; `seed` for random.
    fn source(self, seed: u64) -> Source {
        match self {
            Pick::Rms => Source::Audio(AudioFeature::Rms),
            Pick::Bass => Source::Audio(AudioFeature::Bass),
            Pick::Mid => Source::Audio(AudioFeature::Mid),
            Pick::Treble => Source::Audio(AudioFeature::Treble),
            Pick::Band => Source::Audio(AudioFeature::Band {
                lo_hz: 40.0,
                hi_hz: 120.0,
            }),
            Pick::Lfo => Source::Lfo(Lfo::default()),
            Pick::Random => Source::Random(Random {
                seed,
                ..Random::default()
            }),
        }
    }
}

fn shape_name(s: Shape) -> &'static str {
    match s {
        Shape::Sine => "sine",
        Shape::Triangle => "triangle",
        Shape::Saw => "saw",
        Shape::ReverseSaw => "reverse saw",
        Shape::Square => "square",
        Shape::Pulse => "pulse",
    }
}

impl Fields<'_> {
    /// The **mod** button, highlighted while the parameter is modulated.
    /// Toggles the editor.
    pub(super) fn mod_button(&mut self, ui: &mut egui::Ui, path: &str) {
        let key = (self.salt, path.to_owned());
        let on = self.layer.modulation.contains_key(path);
        let open = self.state.mod_open.contains(&key);
        let tip = if on {
            "Modulated: click to show or hide its settings"
        } else {
            "Modulate this parameter with the audio, the tempo or randomness"
        };
        let resp = ui
            .add(egui::Button::new("mod").small().selected(on || open))
            .on_hover_text(tip);
        if resp.clicked() {
            if open {
                self.state.mod_open.remove(&key);
            } else {
                self.state.mod_open.insert(key);
            }
        }
    }

    /// The editor's rows under the field, when it's open.
    pub(super) fn mod_editor(&mut self, ui: &mut egui::Ui, path: &str, param: &Param, unit: Unit) {
        if !self.state.mod_open.contains(&(self.salt, path.to_owned())) {
            return;
        }
        let current = self.layer.modulation.get(path).cloned();
        self.source_row(ui, path, param, current.as_ref());
        let Some(m) = current else {
            return;
        };
        self.source_rows(ui, path, &m);
        self.chain_rows(ui, path, &m);
        self.row(ui, "  bipolar", None, |f, ui| {
            let mut on = m.bipolar;
            if ui
                .checkbox(&mut on, "")
                .on_hover_text("Swing around the base value instead of pushing one way")
                .changed()
            {
                f.modulate(path, &m, |m| m.bipolar = on);
            }
        });
        let amount_range = param.range().map(|r| {
            let span = r.end() - r.start();
            -span..=span
        });
        self.amount_row(ui, path, &m, unit, amount_range);
        self.row(ui, "  now", None, |f, ui| f.meter(ui, path, unit));
    }

    /// The amount, with its key button: while it's keyed, the field shows
    /// the keyed amount at the playhead and edits key it.
    fn amount_row(
        &mut self,
        ui: &mut egui::Ui,
        path: &str,
        m: &Modulator,
        unit: Unit,
        range: Option<std::ops::RangeInclusive<f64>>,
    ) {
        let key_path = amount_path(path);
        let (project, n) = (self.project, self.time.frame);
        let shown = amount_at(self.layer, path, m.amount, project, n);
        self.row(ui, "  amount", None, |f, ui| {
            if f.keys(&key_path).is_some() {
                let (resp, v) = number_drag(ui, shown, unit, range);
                if resp.drag_started() {
                    f.edits.push(Edit::Begin);
                }
                if resp.changed() && v.is_finite() && v != shown {
                    f.auto_key(&key_path, &v.into());
                }
                if resp.drag_stopped() {
                    f.edits.push(Edit::End);
                }
            } else {
                f.mod_number(ui, path, m, m.amount, unit, range, |m, v| m.amount = v);
            }
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| f.key_buttons(ui, &key_path, &shown.into()));
        });
        self.ease_row(ui, &key_path);
    }

    /// The source picker, with **remove** once there's a modulator.
    fn source_row(&mut self, ui: &mut egui::Ui, path: &str, param: &Param, m: Option<&Modulator>) {
        let current = m.map(|m| Pick::of(&m.source));
        let seed = default_seed(self.layer.seed, path);
        self.row(ui, "  source", None, |f, ui| {
            let mut picked = None;
            egui::ComboBox::from_id_salt(f.id(&format!("{path}#source")))
                .selected_text(current.map_or("none", Pick::label))
                .show_ui(ui, |ui| {
                    for pick in Pick::ALL {
                        if ui
                            .selectable_label(current == Some(pick), pick.label())
                            .clicked()
                        {
                            picked = Some(pick);
                        }
                    }
                });
            if let Some(pick) = picked.filter(|p| Some(*p) != current) {
                let new = match m {
                    // Keeps the chain and polarity; only the source changes.
                    Some(m) => Modulator {
                        source: pick.source(seed),
                        ..m.clone()
                    },
                    None => Modulator::new(pick.source(seed), param.default_amount),
                };
                f.edits
                    .push(Edit::Modulate(path.into(), Some(Box::new(new))));
            }
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                if m.is_some()
                    && ui
                        .small_button("remove")
                        .on_hover_text("Stop modulating this parameter")
                        .clicked()
                {
                    f.edits.push(Edit::Modulate(path.into(), None));
                }
            });
        });
    }

    /// The source's own settings.
    fn source_rows(&mut self, ui: &mut egui::Ui, path: &str, m: &Modulator) {
        match &m.source {
            Source::Audio(AudioFeature::Band { lo_hz, hi_hz }) => {
                let (lo, hi) = (*lo_hz, *hi_hz);
                self.row(ui, "  band", None, |f, ui| {
                    f.mod_number(ui, path, m, lo, HERTZ, Some(0.0..=hi - 1.0), |m, v| {
                        if let Source::Audio(AudioFeature::Band { lo_hz, .. }) = &mut m.source {
                            *lo_hz = v;
                        }
                    });
                    ui.label("to");
                    f.mod_number(ui, path, m, hi, HERTZ, Some(lo + 1.0..=24000.0), |m, v| {
                        if let Source::Audio(AudioFeature::Band { hi_hz, .. }) = &mut m.source {
                            *hi_hz = v;
                        }
                    });
                });
            }
            Source::Audio(_) => {}
            Source::Lfo(lfo) => self.lfo_rows(ui, path, m, lfo),
            Source::Random(r) => {
                self.rate_row(ui, path, m);
                self.row(ui, "  seed", None, |f, ui| {
                    let mut seed = r.seed;
                    let resp = ui.add(
                        egui::DragValue::new(&mut seed)
                            .range(0..=MAX_SEED)
                            .speed(1.0),
                    );
                    f.mod_drag_edits(&resp, path, m, |m| {
                        if let Source::Random(r) = &mut m.source {
                            r.seed = seed;
                        }
                    });
                    if ui
                        .small_button("Randomize")
                        .on_hover_text("A new random pattern")
                        .clicked()
                    {
                        f.modulate(path, m, |m| {
                            if let Source::Random(r) = &mut m.source {
                                r.seed = super::new_seed() & MAX_SEED;
                            }
                        });
                    }
                });
                self.row(ui, "  smooth", None, |f, ui| {
                    let mut on = r.smooth;
                    if ui
                        .checkbox(&mut on, "")
                        .on_hover_text("Glide between steps instead of jumping")
                        .changed()
                    {
                        f.modulate(path, m, |m| {
                            if let Source::Random(r) = &mut m.source {
                                r.smooth = on;
                            }
                        });
                    }
                });
            }
        }
    }

    fn lfo_rows(&mut self, ui: &mut egui::Ui, path: &str, m: &Modulator, lfo: &Lfo) {
        let set_lfo = |f: fn(&mut Lfo, f64)| {
            move |m: &mut Modulator, v: f64| {
                if let Source::Lfo(l) = &mut m.source {
                    f(l, v);
                }
            }
        };
        self.row(ui, "  shape", None, |f, ui| {
            let mut picked = None;
            egui::ComboBox::from_id_salt(f.id(&format!("{path}#shape")))
                .selected_text(shape_name(lfo.shape))
                .show_ui(ui, |ui| {
                    for s in Shape::ALL {
                        if ui.selectable_label(s == lfo.shape, shape_name(s)).clicked() {
                            picked = Some(s);
                        }
                    }
                });
            if let Some(s) = picked {
                f.modulate(path, m, |m| {
                    if let Source::Lfo(l) = &mut m.source {
                        l.shape = s;
                    }
                });
            }
        });
        self.rate_row(ui, path, m);
        self.row(ui, "  phase", None, |f, ui| {
            f.mod_number(
                ui,
                path,
                m,
                lfo.phase,
                FRACTION,
                Some(0.0..=1.0),
                set_lfo(|l, v| l.phase = v),
            );
        });
        match lfo.shape {
            Shape::Square => self.row(ui, "  width", None, |f, ui| {
                f.mod_number(
                    ui,
                    path,
                    m,
                    lfo.width,
                    FRACTION,
                    Some(0.0..=1.0),
                    set_lfo(|l, v| l.width = v),
                );
            }),
            Shape::Pulse => self.row(ui, "  decay", None, |f, ui| {
                f.mod_number(
                    ui,
                    path,
                    m,
                    lfo.decay,
                    PLAIN,
                    Some(0.0..=100.0),
                    set_lfo(|l, v| l.decay = v),
                );
            }),
            _ => {}
        }
    }

    /// An LFO's or random source's rate in beats, with presets and its key
    /// button: while it's keyed, the field shows the keyed rate at the
    /// playhead, and edits and presets key it.
    fn rate_row(&mut self, ui: &mut egui::Ui, path: &str, m: &Modulator) {
        let set = |m: &mut Modulator, v: f64| match &mut m.source {
            Source::Lfo(l) => l.rate = v,
            Source::Random(r) => r.rate = v,
            Source::Audio(_) => {}
        };
        let key_path = rate_path(path);
        let (project, n) = (self.project, self.time.frame);
        let beat = project.beat_at(frame_time(n, project.output.fps.max(1)));
        let rate = Clock::of(self.layer, path, m, project).rate(beat);
        let bar = f64::from(self.time.grid.beats_per_bar);
        let range = Some(MIN_RATE..=MAX_RATE_BARS * bar);
        // A drag changes the rate by a share of itself, so 1/64 beat and
        // 128 bars are both in reach.
        let unit = Unit {
            speed: (rate * 0.01).max(BEATS.speed),
            ..BEATS
        };
        self.row(ui, "  rate", None, |f, ui| {
            let keyed = f.keys(&key_path).is_some();
            if keyed {
                let (resp, v) = number_drag(ui, rate, unit, range);
                if resp.drag_started() {
                    f.edits.push(Edit::Begin);
                }
                if resp.changed() && v.is_finite() && v != rate {
                    f.auto_key(&key_path, &v.into());
                }
                if resp.drag_stopped() {
                    f.edits.push(Edit::End);
                }
            } else {
                f.mod_number(ui, path, m, rate, unit, range, set);
            }
            let id = f.id(&format!("{path}#rate"));
            let mut picked = None;
            egui::ComboBox::from_id_salt(id)
                .selected_text("presets")
                .width(70.0)
                .show_ui(ui, |ui| {
                    let presets = [
                        ("1/16 bar", bar / 16.0),
                        ("1/8 bar", bar / 8.0),
                        ("1/4 bar", bar / 4.0),
                        ("1/2 bar", bar / 2.0),
                        ("1 bar", bar),
                        ("2 bars", 2.0 * bar),
                        ("4 bars", 4.0 * bar),
                        ("8 bars", 8.0 * bar),
                        ("16 bars", 16.0 * bar),
                        ("32 bars", 32.0 * bar),
                    ];
                    for (name, beats) in presets {
                        if ui.selectable_label(rate == beats, name).clicked() {
                            picked = Some(beats);
                        }
                    }
                });
            if let Some(beats) = picked {
                if keyed {
                    f.auto_key(&key_path, &beats.into());
                } else {
                    f.modulate(path, m, |m| set(m, beats));
                }
            }
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| f.key_buttons(ui, &key_path, &rate.into()));
        });
        self.ease_row(ui, &key_path);
    }

    /// Slew, average and the curve: one **chain** row while they're all
    /// neutral, until opened.
    fn chain_rows(&mut self, ui: &mut egui::Ui, path: &str, m: &Modulator) {
        let key = (self.salt, path.to_owned());
        let neutral = m.slew.is_neutral() && m.average.is_neutral() && m.curve.is_neutral();
        if neutral && !self.state.chain_open.contains(&key) {
            self.row(ui, "  chain", None, |f, ui| {
                if ui
                    .small_button("shape…")
                    .on_hover_text("Slew, average, input range, easing and invert: all off")
                    .clicked()
                {
                    f.state.chain_open.insert(key.clone());
                }
            });
            return;
        }
        let window = Some(0.0..=MAX_WINDOW);
        let slew = Some(0.0..=10.0);
        self.row(ui, "  slew", None, |f, ui| {
            f.mod_number(ui, path, m, m.slew.attack, SECONDS, slew.clone(), |m, v| {
                m.slew.attack = v
            })
            .on_hover_text("Attack: how long a rise takes (one time constant); 0 is instant");
            f.mod_number(ui, path, m, m.slew.release, SECONDS, slew, |m, v| {
                m.slew.release = v
            })
            .on_hover_text("Release: how long a fall takes (one time constant); 0 is instant");
        });
        self.row(ui, "  average", None, |f, ui| {
            f.mod_number(ui, path, m, m.average.window, SECONDS, window, |m, v| {
                m.average.window = v
            })
            .on_hover_text("The mean over this many seconds; 0 is off");
        });
        self.row(ui, "  in range", None, |f, ui| {
            f.mod_number(ui, path, m, m.curve.in_min, PLAIN, None, |m, v| {
                m.curve.in_min = v
            })
            .on_hover_text("The signal level that maps to 0; below it is clamped");
            ui.label("to");
            f.mod_number(ui, path, m, m.curve.in_max, PLAIN, None, |m, v| {
                m.curve.in_max = v
            })
            .on_hover_text("The signal level that maps to 1; above it is clamped");
        });
        self.row(ui, "  easing", None, |f, ui| {
            let mut picked = None;
            let current = m.curve.easing;
            egui::ComboBox::from_id_salt(f.id(&format!("{path}#easing")))
                .selected_text(option_label(&current.to_string()))
                .height(300.0)
                .show_ui(ui, |ui| {
                    for e in Easing::all() {
                        let resp = ui.selectable_label(e == current, option_label(&e.to_string()));
                        if resp.clicked() {
                            picked = Some(e);
                        }
                    }
                });
            curve_preview(ui, Ease::Eased(current));
            if let Some(e) = picked {
                f.modulate(path, m, |m| m.curve.easing = e);
            }
        });
        self.row(ui, "  invert", None, |f, ui| {
            let mut on = m.curve.invert;
            if ui.checkbox(&mut on, "").changed() {
                f.modulate(path, m, |m| m.curve.invert = on);
            }
        });
    }

    /// The shaped signal as a bar, and the effective value.
    fn meter(&mut self, ui: &mut egui::Ui, path: &str, unit: Unit) {
        let Some(r) = self.readings.get(path) else {
            ui.weak("—");
            return;
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(80.0, 8.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        painter.rect_filled(rect, 2.0, visuals.extreme_bg_color);
        let mut fill = rect;
        fill.set_width(rect.width() * r.shaped.clamp(0.0, 1.0) as f32);
        painter.rect_filled(fill, 2.0, visuals.selection.bg_fill);
        ui.monospace(format!(
            "{:.*}{}",
            unit.decimals,
            r.value * unit.factor,
            unit.suffix
        ))
        .on_hover_text("The shaped signal (bar) and the effective value at the frame on screen");
    }

    /// A drag field for one of the modulator's numbers, shown in `unit`.
    #[allow(clippy::too_many_arguments)]
    fn mod_number(
        &mut self,
        ui: &mut egui::Ui,
        path: &str,
        m: &Modulator,
        value: f64,
        unit: Unit,
        range: Option<std::ops::RangeInclusive<f64>>,
        set: impl FnOnce(&mut Modulator, f64),
    ) -> egui::Response {
        let (resp, v) = number_drag(ui, value, unit, range);
        self.mod_drag_edits(&resp, path, m, |m| {
            if v.is_finite() {
                set(m, v);
            }
        });
        resp
    }

    /// A drag field's modulator edits: one undo step per drag.
    fn mod_drag_edits(
        &mut self,
        resp: &egui::Response,
        path: &str,
        m: &Modulator,
        change: impl FnOnce(&mut Modulator),
    ) {
        if resp.drag_started() {
            self.edits.push(Edit::Begin);
        }
        if resp.changed() {
            self.modulate(path, m, change);
        }
        if resp.drag_stopped() {
            self.edits.push(Edit::End);
        }
    }

    /// Sets the modulator to `m` with `change` applied, when that's a valid
    /// change (an input range of zero width isn't).
    fn modulate(&mut self, path: &str, m: &Modulator, change: impl FnOnce(&mut Modulator)) {
        let mut new = m.clone();
        change(&mut new);
        if new != *m && new.validate().is_ok() {
            self.edits
                .push(Edit::Modulate(path.into(), Some(Box::new(new))));
        }
    }
}

/// A drag field for a number shown in `unit`: its response and the value
/// after this frame's drag or typing, in stored units.
fn number_drag(
    ui: &mut egui::Ui,
    value: f64,
    unit: Unit,
    range: Option<std::ops::RangeInclusive<f64>>,
) -> (egui::Response, f64) {
    let mut shown = value * unit.factor;
    let mut drag = egui::DragValue::new(&mut shown)
        .speed(unit.speed)
        .max_decimals(unit.decimals)
        .suffix(unit.suffix)
        .clamp_existing_to_range(false);
    if let Some(r) = range {
        drag = drag.range(r.start() * unit.factor..=r.end() * unit.factor);
    }
    let resp = ui.add(drag);
    (resp, shown / unit.factor)
}

/// A small plot of the ease over 0…1, with room for overshoot; a step for
/// hold.
pub(super) fn curve_preview(ui: &mut egui::Ui, ease: Ease) {
    let size = egui::vec2(36.0, ui.spacing().interact_size.y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 2.0, visuals.extreme_bg_color);
    let (lo, hi) = (-0.25, 1.25);
    let to_screen = |t: f64, y: f64| {
        let x = rect.left() + rect.width() * t as f32;
        let y = rect.bottom() - rect.height() * ((y - lo) / (hi - lo)) as f32;
        egui::pos2(x, y.clamp(rect.top(), rect.bottom()))
    };
    let points: Vec<egui::Pos2> = (0..=32)
        .map(|i| {
            let t = f64::from(i) / 32.0;
            let y = match ease {
                Ease::Hold => f64::from(u8::from(i == 32)),
                Ease::Eased(e) => e.apply(t),
            };
            to_screen(t, y)
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.5, visuals.text_color()),
    ));
}
