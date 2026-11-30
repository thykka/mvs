//! The inspector's form layout, shared by the layer inspector and the
//! Project view (`features/project-settings.md`): collapsible sections of
//! grids with a label, a field column of fixed width, and a reset column.
//!
//! Each function takes the caller's state `T`, so a row's field and its
//! last column can both change it.

use eframe::egui;

/// The width of the label column.
pub const LABEL_WIDTH: f32 = 76.0;
/// The width of the reset column.
pub const RESET_WIDTH: f32 = 40.0;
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
    (label, hint): (&str, Option<&str>),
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
