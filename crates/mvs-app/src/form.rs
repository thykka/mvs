//! The inspector's form layout, shared by the layer inspector and the
//! Project view (`features/project-settings.md`): collapsible sections of
//! grids with a label, a field column of fixed width, and a reset column.
//!
//! Each function takes the caller's state `T`, so a row's field and its
//! last column can both change it. The field behavior both share is here
//! too: a drag's gesture, Ctrl-drag steps, the reset button and the BPM
//! field.

use std::ops::RangeInclusive;

use eframe::egui;

/// The width of the label column.
pub const LABEL_WIDTH: f32 = 76.0;
/// The width of the reset column.
pub const RESET_WIDTH: f32 = 40.0;
/// The space between the columns.
pub const COLUMN_GAP: f32 = 8.0;

/// The field column's width for grids indented once in `ui`. A margin below
/// the available width keeps the grids from pushing a resizable panel wider.
pub fn field_width(ui: &egui::Ui) -> f32 {
    let fixed = ui.spacing().indent + LABEL_WIDTH + RESET_WIDTH + 2.0 * COLUMN_GAP + 16.0;
    (ui.available_width() - fixed).max(100.0)
}

/// A collapsible section holding one grid. Whether it's open is kept in
/// egui's memory, by title, for the session.
pub fn section<T>(
    t: &mut T,
    ui: &mut egui::Ui,
    title: &str,
    open: bool,
    add: impl FnOnce(&mut T, &mut egui::Ui),
) {
    ui.add_space(4.0);
    egui::CollapsingHeader::new(egui::RichText::new(title).strong())
        .id_salt(title)
        .default_open(open)
        .show(ui, |ui| grid(t, ui, title, add));
}

/// The label, field and reset columns.
pub fn grid<T>(t: &mut T, ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut T, &mut egui::Ui)) {
    egui::Grid::new(("inspector", name))
        .num_columns(3)
        .spacing([COLUMN_GAP, 4.0])
        .show(ui, |ui| add(t, ui));
}

/// One grid row: the label (with a tooltip when given), the field in a
/// column `field_width` wide, and the last column (reset, clear or nothing).
pub fn row<T>(
    t: &mut T,
    ui: &mut egui::Ui,
    (label, hint): (impl Into<egui::WidgetText>, Option<&str>),
    field_width: f32,
    field: impl FnOnce(&mut T, &mut egui::Ui),
    last: impl FnOnce(&mut T, &mut egui::Ui),
) {
    let height = ui.spacing().interact_size.y;
    let left = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(LABEL_WIDTH, height), left, |ui| {
        ui.set_min_width(LABEL_WIDTH);
        let label = ui.add(egui::Label::new(label).truncate());
        if let Some(hint) = hint {
            label.on_hover_text(hint);
        }
    });
    ui.vertical(|ui| {
        ui.set_width(field_width);
        ui.horizontal(|ui| field(t, ui));
    });
    last(t, ui);
    ui.end_row();
}

/// Where a drag's undo step starts and ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Begin,
    End,
}

/// A drag field's edits, one undo step per drag: `mark(Begin)` when its
/// drag starts, `set` when its value changed (a drag step, or a typed
/// value), `mark(End)` when the drag stops.
pub fn drag_edits<T>(
    t: &mut T,
    resp: &egui::Response,
    mark: impl Fn(&mut T, Gesture),
    set: impl FnOnce(&mut T),
) {
    if resp.drag_started() {
        mark(t, Gesture::Begin);
    }
    if resp.changed() {
        set(t);
    }
    if resp.drag_stopped() {
        mark(t, Gesture::End);
    }
}

/// A Ctrl-drag moves this many coarse steps per pixel.
pub const COARSE_STEPS_PER_PX: f64 = 0.25;

/// A number field's Ctrl-drag, in steps of a size in the field's units:
/// faster, and snapped to the steps.
#[derive(Clone, Copy, Debug)]
pub struct CoarseDrag {
    /// The step, while Ctrl is held and the field has one.
    step: Option<f64>,
}

impl CoarseDrag {
    pub fn new(ui: &egui::Ui, step: Option<f64>) -> Self {
        Self {
            step: step.filter(|_| ui.input(|i| i.modifiers.command)),
        }
    }

    /// The drag speed: `normal`, or the steps' speed while Ctrl is held.
    pub fn speed(&self, normal: f64) -> f64 {
        self.step.map_or(normal, |step| step * COARSE_STEPS_PER_PX)
    }

    /// The dragged value, snapped to the steps while Ctrl is held
    /// ([`coarse_value`]).
    pub fn snap(&self, resp: &egui::Response, v: f64, range: Option<&RangeInclusive<f64>>) -> f64 {
        match self.step.filter(|_| resp.dragged() && resp.changed()) {
            Some(step) => coarse_value(v, step, range),
            None => v,
        }
    }
}

/// A Ctrl-dragged value: the nearest multiple of `step`, kept in `range`.
pub fn coarse_value(v: f64, step: f64, range: Option<&RangeInclusive<f64>>) -> f64 {
    let snapped = (v / step).round() * step;
    match range {
        Some(r) => snapped.clamp(*r.start(), *r.end()),
        None => snapped,
    }
}

/// The reset button: enabled when there's something to reset. Returns
/// whether it was clicked.
pub fn reset_button(ui: &mut egui::Ui, enabled: bool, tip: impl Into<egui::WidgetText>) -> bool {
    ui.add_enabled(enabled, egui::Button::new("reset").small())
        .on_hover_text(tip)
        .clicked()
}

/// The tempo field, in the transport and the Project view.
pub fn bpm_drag(bpm: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(bpm)
        .range(10.0..=999.0)
        .speed(0.05)
        .max_decimals(3)
        .suffix(" BPM")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coarse_drags_snap_to_steps_in_range() {
        assert_eq!(coarse_value(13.7, 10.0, None), 10.0);
        assert_eq!(coarse_value(15.0, 10.0, None), 20.0);
        assert_eq!(coarse_value(-26.0, 10.0, None), -30.0);
        // A text size can't reach 0: the range's end wins.
        assert_eq!(coarse_value(3.0, 10.0, Some(&(1.0..=2000.0))), 1.0);
        assert_eq!(coarse_value(2004.0, 10.0, Some(&(1.0..=2000.0))), 2000.0);
    }
}
