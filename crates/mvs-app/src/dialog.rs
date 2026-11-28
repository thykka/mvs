//! The shared dialog look (`DESIGN.md` → MVP UI → Dialogs): an
//! `egui::Modal` whose first row is a title bar with a close button,
//! painted as an X rather than a glyph, and a separator below.

use eframe::egui;

/// How a dialog may be closed besides its close button.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Escape {
    Closes,
    /// For a dialog where closing does something costly, such as cancelling
    /// an export.
    Ignored,
}

/// Shows a dialog `width` points wide, titled `title`, around
/// `add_contents`. Returns the contents' value and whether the close button
/// (or Escape, per `escape`) asked to close it. A click on the backdrop
/// never does.
pub fn show<R>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    width: f32,
    escape: Escape,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> (R, bool) {
    let response = egui::Modal::new(egui::Id::unique(id)).show(ctx, |ui| {
        // Fixed, so the right-aligned close button can't stretch the dialog.
        ui.set_width(width);
        let close = ui
            .horizontal(|ui| {
                ui.heading(title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close_button(ui).clicked()
                })
                .inner
            })
            .inner;
        ui.separator();
        (add_contents(ui), close)
    });
    let escaped = escape == Escape::Closes
        && response.is_top_modal
        && !response.any_popup_open
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let (inner, close) = response.inner;
    (inner, close || escaped)
}

/// An X button, painted like egui's window close button.
fn close_button(ui: &mut egui::Ui) -> egui::Response {
    let size = egui::Vec2::splat(ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.style().interact(&response);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
    }
    let r = rect.shrink(rect.width() * 0.3);
    let stroke = egui::Stroke::new(visuals.fg_stroke.width.max(1.5), visuals.fg_stroke.color);
    ui.painter()
        .line_segment([r.left_top(), r.right_bottom()], stroke);
    ui.painter()
        .line_segment([r.right_top(), r.left_bottom()], stroke);
    response.on_hover_text("Close")
}
