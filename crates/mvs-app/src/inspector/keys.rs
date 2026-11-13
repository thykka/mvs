//! Keying in the inspector (`features/keyframes.md` → Inspector): the key
//! button with ◀ ▶ on every keyable field, the ease row under a field whose
//! playhead is on a key, and auto-key.
//!
//! The functions at the top compute new key lists; the inspector sends them
//! as [`Edit::Keys`], which the app applies as `Command::SetKeyframes`.

use eframe::egui;
use mvs_core::modulation::keyframes::{self, Ease, Key, KeyValue, key_frame};
use mvs_core::project::Project;
use mvs_core::time::frame_time;
use serde_json::Value;

use super::modulation::curve_preview;
use super::{Edit, Fields, option_label};

/// The beat a key placed on frame `n` gets: the beat at the frame's start,
/// or at its middle if rounding put the start's beat in the frame before.
pub fn beat_of_frame(project: &Project, n: u64) -> f64 {
    let fps = project.output.fps.max(1);
    let beat = project.beat_at(frame_time(n, fps));
    if key_frame(project, beat) == n as i64 {
        beat
    } else {
        project.beat_at((n as f64 + 0.5) / f64::from(fps))
    }
}

/// The key on frame `n`. Keys sharing a frame (after a tempo change) give
/// the later one, which is the one evaluation uses.
pub fn at_frame(keys: &[Key], project: &Project, n: u64) -> Option<usize> {
    keys.iter()
        .rposition(|k| key_frame(project, k.beat) == n as i64)
}

/// Auto-key: `keys` with the key on frame `n` set to `value`, or a new key
/// there. A new key takes the ease of the key before it, so a run of held
/// keys stays held; the first one is linear.
pub fn keyed(keys: &[Key], project: &Project, n: u64, value: KeyValue) -> Vec<Key> {
    let mut keys = keys.to_vec();
    if let Some(i) = at_frame(&keys, project, n) {
        keys[i].value = value;
        return keys;
    }
    let beat = beat_of_frame(project, n);
    let i = keys.partition_point(|k| k.beat < beat);
    let ease = match i {
        0 => Ease::LINEAR,
        i => keys[i - 1].ease,
    };
    keys.insert(i, Key { beat, value, ease });
    keys
}

/// The key button's click: removes the key on frame `n`, or adds one there
/// with `value`. `None` once the last key is gone.
pub fn toggled(keys: &[Key], project: &Project, n: u64, value: KeyValue) -> Option<Vec<Key>> {
    match at_frame(keys, project, n) {
        Some(i) => {
            let mut keys = keys.to_vec();
            keys.remove(i);
            (!keys.is_empty()).then_some(keys)
        }
        None => Some(keyed(keys, project, n, value)),
    }
}

/// The frame of the nearest key before (`forward` off) or after frame `n`,
/// for ◀ ▶. Keys before the project start are reached at frame 0.
pub fn neighbor(keys: &[Key], project: &Project, n: u64, forward: bool) -> Option<u64> {
    let n = n as i64;
    let frames = keys.iter().map(|k| key_frame(project, k.beat));
    let found = if forward {
        frames.filter(|&f| f > n).min()
    } else {
        frames.filter(|&f| f < n).max()
    };
    found.map(|f| f.max(0) as u64).filter(|&f| f as i64 != n)
}

/// `keys` with key `i`'s ease set.
pub fn with_ease(keys: &[Key], i: usize, ease: Ease) -> Vec<Key> {
    let mut keys = keys.to_vec();
    if let Some(k) = keys.get_mut(i) {
        k.ease = ease;
    }
    keys
}

/// A field's JSON value as a key value. Text that isn't a color isn't
/// keyable.
pub fn key_value(v: &Value) -> Option<KeyValue> {
    match v {
        Value::Number(n) => n.as_f64().map(KeyValue::Number),
        Value::Bool(b) => Some(KeyValue::Bool(*b)),
        Value::String(s) if mvs_core::color::parse_hex(s).is_some() => {
            Some(KeyValue::Color(s.clone()))
        }
        _ => None,
    }
}

/// Amber: the key button of a path with keys.
const AMBER: egui::Color32 = egui::Color32::from_rgb(240, 170, 40);
/// The key glyphs' width.
const GLYPH_WIDTH: f32 = 13.0;

#[derive(Clone, Copy, PartialEq)]
enum Glyph {
    Prev,
    Next,
    /// The key button: whether the path has keys, and the playhead is on one.
    Key {
        keyed: bool,
        on: bool,
    },
}

/// A small painted button: a diamond for the key, triangles for ◀ ▶.
fn glyph_button(ui: &mut egui::Ui, glyph: Glyph, enabled: bool) -> egui::Response {
    let size = egui::vec2(GLYPH_WIDTH, ui.spacing().interact_size.y);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let visuals = ui.visuals();
    let c = rect.center();
    let r = 4.5;
    let weak = if enabled {
        visuals.widgets.inactive.fg_stroke.color
    } else {
        visuals.weak_text_color().gamma_multiply(0.5)
    };
    let painter = ui.painter_at(rect);
    let hovered = resp.hovered() && enabled;
    match glyph {
        Glyph::Key { keyed, on } => {
            let color = if keyed { AMBER } else { weak };
            let points = vec![
                c + egui::vec2(0.0, -r),
                c + egui::vec2(r, 0.0),
                c + egui::vec2(0.0, r),
                c + egui::vec2(-r, 0.0),
            ];
            let fill = if on {
                color
            } else if hovered {
                color.gamma_multiply(0.35)
            } else {
                egui::Color32::TRANSPARENT
            };
            painter.add(egui::Shape::convex_polygon(
                points,
                fill,
                egui::Stroke::new(1.3, color),
            ));
        }
        Glyph::Prev | Glyph::Next => {
            let s = if glyph == Glyph::Next { 1.0 } else { -1.0 };
            let (w, h) = (3.5, 4.0);
            let points = vec![
                c + egui::vec2(s * w, 0.0),
                c + egui::vec2(-s * w, -h),
                c + egui::vec2(-s * w, h),
            ];
            let color = if hovered {
                visuals.widgets.hovered.fg_stroke.color
            } else {
                weak
            };
            painter.add(egui::Shape::convex_polygon(
                points,
                color,
                egui::Stroke::NONE,
            ));
        }
    }
    resp
}

impl Fields<'_> {
    /// The keys of `path`, if it has any.
    pub(super) fn keys(&self, path: &str) -> Option<&[Key]> {
        self.layer.keyframes.get(path).map(Vec::as_slice)
    }

    /// The index of the key under the playhead.
    fn key_here(&self, path: &str) -> Option<usize> {
        at_frame(self.keys(path)?, self.project, self.time.frame)
    }

    /// Auto-key: sets the key under the playhead to `value`, or adds one.
    /// `false` when `path` has no keys, so the edit goes to the stored value.
    pub(super) fn auto_key(&mut self, path: &str, value: &Value) -> bool {
        let Some(keys) = self.keys(path) else {
            return false;
        };
        let Some(value) = key_value(value) else {
            return false;
        };
        let new = keyed(keys, self.project, self.time.frame, value);
        self.edits.push(Edit::Keys(path.into(), Some(new)));
        true
    }

    /// The key button with ◀ ▶ when `path` is keyable, laid out for a
    /// right-to-left layout: ▶, then the key, then ◀. `shown` is the value a
    /// new key gets.
    pub(super) fn key_buttons(&mut self, ui: &mut egui::Ui, path: &str, shown: &Value) {
        if keyframes::kind(self.layer, path).is_none() {
            return;
        }
        let n = self.time.frame;
        let keys = self.keys(path).unwrap_or_default().to_vec();
        let keyed = !keys.is_empty();
        let on = at_frame(&keys, self.project, n).is_some();
        ui.spacing_mut().item_spacing.x = 1.0;
        let next = neighbor(&keys, self.project, n, true);
        let prev = neighbor(&keys, self.project, n, false);
        if keyed {
            let resp = glyph_button(ui, Glyph::Next, next.is_some());
            if let Some(f) = next.filter(|_| resp.clicked()) {
                self.edits.push(Edit::Seek(f));
            }
            resp.on_hover_text("The next key");
        }
        let tip = match (keyed, on) {
            (_, true) => "On a key: click to remove it",
            (true, false) => {
                "Keyed: click to add a key at the playhead. Editing the value adds one too"
            }
            (false, false) => "Animate: add a key at the playhead with this value",
        };
        let resp = glyph_button(ui, Glyph::Key { keyed, on }, true).on_hover_text(tip);
        if resp.clicked()
            && let Some(value) = key_value(shown)
        {
            let new = toggled(&keys, self.project, n, value);
            self.edits.push(Edit::Keys(path.into(), new));
        }
        if keyed {
            let resp = glyph_button(ui, Glyph::Prev, prev.is_some());
            if let Some(f) = prev.filter(|_| resp.clicked()) {
                self.edits.push(Edit::Seek(f));
            }
            resp.on_hover_text("The previous key");
        }
    }

    /// The ease row under a field while the playhead is on one of its keys:
    /// the ease of the segment to the next key. Not for bools, which hold.
    pub(super) fn ease_row(&mut self, ui: &mut egui::Ui, path: &str) {
        let Some(i) = self.key_here(path) else {
            return;
        };
        let keys = self.keys(path).unwrap_or_default().to_vec();
        if matches!(keys[i].value, KeyValue::Bool(_)) {
            return;
        }
        let current = keys[i].ease;
        let last = i + 1 == keys.len();
        self.row(ui, "  ease", None, |f, ui| {
            let mut picked = None;
            let combo = egui::ComboBox::from_id_salt(f.id(&format!("{path}#ease")))
                .selected_text(option_label(&current.to_string()))
                .height(300.0)
                .show_ui(ui, |ui| {
                    for e in Ease::all() {
                        let resp = ui.selectable_label(e == current, option_label(&e.to_string()));
                        if resp.clicked() {
                            picked = Some(e);
                        }
                    }
                });
            combo.response.on_hover_text(if last {
                "The last key: its ease applies once a key follows it"
            } else {
                "How the value moves from this key to the next one"
            });
            curve_preview(ui, current);
            if let Some(e) = picked.filter(|e| *e != current) {
                f.edits
                    .push(Edit::Keys(path.into(), Some(with_ease(&keys, i, e))));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 120 BPM at 30 fps: a beat is 15 frames.
    fn project() -> Project {
        let mut p = Project::default();
        p.output.fps = 30;
        p.tempo.bpm = 120.0;
        p.tempo.first_beat = 0.0;
        p
    }

    fn key(beat: f64, v: f64) -> Key {
        Key {
            beat,
            value: KeyValue::Number(v),
            ease: Ease::LINEAR,
        }
    }

    #[test]
    fn a_key_placed_on_a_frame_takes_effect_on_it() {
        let p = project();
        for n in [0, 1, 7, 14, 15, 299, 1001] {
            assert_eq!(key_frame(&p, beat_of_frame(&p, n)), n as i64, "frame {n}");
        }
        assert_eq!(beat_of_frame(&p, 15), 1.0);
    }

    #[test]
    fn auto_key_updates_the_key_on_the_frame_or_inserts_in_order() {
        let p = project();
        let keys = vec![key(0.0, 1.0), key(2.0, 3.0)];
        // Frame 30 is beat 2: updated in place.
        let k = keyed(&keys, &p, 30, KeyValue::Number(9.0));
        assert_eq!(k.len(), 2);
        assert_eq!(k[1].value, KeyValue::Number(9.0));
        // Frame 15 is beat 1: inserted between.
        let k = keyed(&keys, &p, 15, KeyValue::Number(5.0));
        assert_eq!(
            k.iter().map(|k| k.beat).collect::<Vec<_>>(),
            [0.0, 1.0, 2.0]
        );
        // After the last, and before the first (the project may start
        // before beat 0).
        let k = keyed(&keys, &p, 45, KeyValue::Number(5.0));
        assert_eq!(k[2].beat, 3.0);
    }

    #[test]
    fn a_new_key_takes_the_ease_before_it() {
        let p = project();
        let mut keys = vec![key(0.0, 1.0), key(2.0, 3.0)];
        keys[0].ease = Ease::Hold;
        assert_eq!(
            keyed(&keys, &p, 15, KeyValue::Number(2.0))[1].ease,
            Ease::Hold
        );
        let cubic = Ease::try_from("cubic_in_out".to_owned()).unwrap();
        keys[1].ease = cubic;
        let k = keyed(&keys, &p, 60, KeyValue::Number(2.0));
        assert_eq!(k[2].ease, cubic);
        assert_eq!(
            keyed(&[], &p, 60, KeyValue::Number(2.0))[0].ease,
            Ease::LINEAR
        );
    }

    #[test]
    fn the_key_button_adds_and_removes() {
        let p = project();
        let one = toggled(&[], &p, 15, KeyValue::Number(1.0)).unwrap();
        assert_eq!(one, vec![key(1.0, 1.0)]);
        let two = toggled(&one, &p, 30, KeyValue::Number(4.0)).unwrap();
        assert_eq!(two.len(), 2);
        assert_eq!(
            toggled(&two, &p, 30, KeyValue::Number(0.0)),
            Some(one.clone())
        );
        // Removing the last key removes the path.
        assert_eq!(toggled(&one, &p, 15, KeyValue::Number(0.0)), None);
    }

    #[test]
    fn neighbors_skip_the_playhead_and_clamp_to_the_start() {
        let p = project();
        let keys = vec![key(-1.0, 0.0), key(1.0, 0.0), key(4.0, 0.0)];
        assert_eq!(neighbor(&keys, &p, 15, true), Some(60));
        assert_eq!(neighbor(&keys, &p, 15, false), Some(0));
        assert_eq!(neighbor(&keys, &p, 20, false), Some(15));
        assert_eq!(neighbor(&keys, &p, 60, true), None);
        // The key before the start is reached at frame 0, which is no move
        // from frame 0.
        assert_eq!(neighbor(&keys, &p, 0, false), None);
    }

    #[test]
    fn eases_and_values() {
        let keys = vec![key(0.0, 1.0), key(2.0, 3.0)];
        let k = with_ease(&keys, 1, Ease::Hold);
        assert_eq!(k[1].ease, Ease::Hold);
        assert_eq!(k[0].ease, Ease::LINEAR);
        assert_eq!(key_value(&Value::from(0.5)), Some(KeyValue::Number(0.5)));
        assert_eq!(key_value(&Value::from(true)), Some(KeyValue::Bool(true)));
        assert_eq!(
            key_value(&Value::from("#ff0080")),
            Some(KeyValue::Color("#ff0080".into()))
        );
        assert_eq!(key_value(&Value::from("hello")), None);
        assert_eq!(key_value(&Value::Null), None);
    }
}
