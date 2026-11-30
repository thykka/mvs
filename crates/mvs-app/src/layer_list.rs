//! The layer list (`features/layer-list-inspector.md` → Layer list): rows,
//! the Add… menu, and the pure helpers behind them (row order, insert and
//! move targets, chain moves, the selection after a change, duplicate
//! names, the native-size scale).
//!
//! The panel only reports what the user did as [`ListAction`]s; the app turns
//! them into commands.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use eframe::egui;
use mvs_core::project::{Content, FilterScope, FontRef, Layer, LayerId, Project};
use mvs_render::declarations::running_def;
use mvs_render::filter::user::ShaderStatus;

use crate::families::Families;
use crate::images::ImageCache;
use crate::videos::VideoFiles;

/// The array index shown in list row `row`. The top row is the topmost layer,
/// the last array element.
pub fn row_to_index(len: usize, row: usize) -> usize {
    len - 1 - row
}

/// The list row that shows array index `index`. Its own inverse.
pub fn index_to_row(len: usize, index: usize) -> usize {
    len - 1 - index
}

/// Where a new layer goes: directly above the selected layer, or at the top
/// when there's none.
pub fn insert_index(project: &Project, selected: Option<LayerId>) -> usize {
    selected
        .and_then(|id| project.layer_index(id))
        .map_or(project.layers.len(), |i| i + 1)
}

/// A reorder of one layer, as the list shows it (up is toward the top).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    Top,
    Bottom,
}

/// The array index a layer at `from` moves to, or `None` when it's already
/// there.
pub fn move_target(len: usize, from: usize, step: Move) -> Option<usize> {
    let to = match step {
        Move::Up => (from + 1).min(len - 1),
        Move::Down => from.saturating_sub(1),
        Move::Top => len - 1,
        Move::Bottom => 0,
    };
    (to != from).then_some(to)
}

/// Whether a layer is a `"layer"` filter: it consumes the layer below it.
pub fn is_layer_filter(layer: &Layer) -> bool {
    matches!(&layer.content, Content::Filter(f) if f.scope == FilterScope::Layer)
}

/// The layers a chain move (Shift-drag, Ctrl+Shift+arrows) takes from the
/// layer at array index `index`: it and the contiguous run of `"layer"`
/// filters directly above it (`features/filter-layers.md` → UI). On a
/// filter, that's it and the filters above it in its chain.
pub fn chain_at(layers: &[Layer], index: usize) -> RangeInclusive<usize> {
    let above = layers[index + 1..]
        .iter()
        .take_while(|l| is_layer_filter(l))
        .count();
    index..=index + above
}

/// The array index a chain of `len` layers starts at after a step, or
/// `None` when it can't move that way. Up and down pass one layer.
pub fn chain_move_target(len: usize, chain: &RangeInclusive<usize>, step: Move) -> Option<usize> {
    let (start, end) = (*chain.start(), *chain.end());
    let to = match step {
        Move::Up => (end + 1 < len).then_some(start + 1)?,
        Move::Down => start.checked_sub(1)?,
        Move::Top => len - (end - start + 1),
        Move::Bottom => 0,
    };
    (to != start).then_some(to)
}

/// Where a dragged chain starts when its bottom layer is dropped at array
/// index `to` (where a single layer would land), or `None` for no move.
/// Dropped upward, its top lands there; downward, its bottom.
pub fn chain_drop_start(len: usize, chain: &RangeInclusive<usize>, to: usize) -> Option<usize> {
    let (start, end) = (*chain.start(), *chain.end());
    let count = end - start + 1;
    let to = if to > start {
        to.saturating_sub(count - 1).max(start)
    } else {
        to
    };
    let to = to.min(len - count);
    (to != start).then_some(to)
}

/// The `MoveLayer`s (id, to index) that move the chain to start at array
/// index `to`, keeping its order. Applied in order, as one `Batch`.
pub fn chain_moves(
    ids: &[LayerId],
    chain: &RangeInclusive<usize>,
    to: usize,
) -> Vec<(LayerId, usize)> {
    let start = *chain.start();
    let moves = chain.clone().map(|i| (ids[i], to + i - start));
    if to > start {
        // Upward, top first, so each lands above the layers still to move.
        moves.rev().collect()
    } else {
        moves.collect()
    }
}

/// The selection after the layers change from `old` to `new` (bottom to
/// top), by a command, undo or redo:
/// - a single layer that appeared (added, duplicated, or its removal undone)
///   becomes the selection;
/// - otherwise the selection stays while its layer exists;
/// - if its layer is gone, the nearest remaining layer below it in `old`
///   takes over, else the nearest above, else nothing.
pub fn selection_after(
    old: &[LayerId],
    new: &[LayerId],
    selected: Option<LayerId>,
) -> Option<LayerId> {
    let mut added = new.iter().filter(|id| !old.contains(id));
    if let (Some(&id), None) = (added.next(), added.next()) {
        return Some(id);
    }
    let selected = selected?;
    if new.contains(&selected) {
        return Some(selected);
    }
    let at = old.iter().position(|&id| id == selected)?;
    let below = old[..at].iter().rev();
    let above = old[at + 1..].iter();
    below.chain(above).find(|id| new.contains(id)).copied()
}

/// The name for a duplicate of a layer named `name`: a space and the first
/// number (from 2) that no layer uses, continuing an existing numeric suffix
/// (`bg` → `bg 2`, then `bg 3`; `bg 2` → `bg 3`).
pub fn duplicate_name<'a>(names: impl IntoIterator<Item = &'a str> + Clone, name: &str) -> String {
    let base = match name.rsplit_once(' ') {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => name,
    };
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|candidate| !names.clone().into_iter().any(|n| n == candidate))
        .unwrap_or_default()
}

/// The transform scale (X and Y) that shows a `contain`-fitted image at its own pixel
/// size in output pixels: 50 % for a 125×125 image on a 250×250 output.
pub fn native_scale(image: [u32; 2], output: [u32; 2]) -> f64 {
    let [iw, ih] = image.map(f64::from);
    let [ow, oh] = output.map(|v| f64::from(v.max(1)));
    (iw / ow).max(ih / oh)
}

/// A new image layer's name: the file stem (`bg` for `img/bg.png`).
pub fn media_layer_name(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match file.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.into(),
        _ => file.into(),
    }
}

/// What the rows' `error` and status come from.
#[derive(Clone, Copy)]
pub struct MediaState<'a> {
    pub images: &'a ImageCache,
    pub videos: &'a VideoFiles,
    pub families: &'a Families,
    /// Each script layer's problem (an unreadable file, an error, a hang).
    pub scripts: &'a BTreeMap<LayerId, String>,
    /// Each user shader file's status, by stored path.
    pub shaders: &'a BTreeMap<String, ShaderStatus>,
}

/// Why a layer's media can't be used, for the row's `error` tooltip.
pub fn layer_error(layer: &Layer, media: MediaState) -> Option<String> {
    let MediaState {
        images,
        videos,
        families,
        scripts,
        shaders,
    } = media;
    if let Some(source) = layer.content.user_shader() {
        let status = shaders.get(source);
        return status.and_then(|s| s.error.clone()).or_else(|| {
            let running = status.is_some_and(|s| s.running.is_some());
            (status.is_some() && !running).then(|| "the shader hasn't compiled yet".into())
        });
    }
    match &layer.content {
        Content::Image(img) => images.error(&img.path),
        Content::Video(v) => videos.error(layer.id, &v.path),
        Content::Text(text) => match &text.font {
            FontRef::Family(name) if families.contains(name) == Some(false) => Some(format!(
                "the font family {name} isn't installed; another font is used"
            )),
            _ => None,
        },
        Content::Script(_) => scripts.get(&layer.id).cloned(),
        Content::Shader(_) => None,
        Content::Filter(f) => mvs_render::filter::find(&f.filter).is_none().then(|| {
            format!(
                "this version of mvs has no filter {:?}; the layer passes its input through",
                f.filter
            )
        }),
    }
}

/// The row's type label: the content type, or a filter's or user
/// shader's name in lower case, such as `blur`.
fn type_label(content: &Content, shaders: &BTreeMap<String, ShaderStatus>) -> String {
    let kind = match content {
        Content::Image(_) => "image",
        Content::Text(_) => "text",
        Content::Script(_) => "script",
        Content::Video(_) => "video",
        Content::Shader(_) => "shader",
        Content::Filter(_) => "filter",
    };
    running_def(content, |path| {
        shaders.get(path).and_then(|s| s.running.as_ref())
    })
    .map_or_else(|| kind.into(), |d| d.name.to_lowercase())
}

/// A small ↳, painted: egui's built-in fonts lack the glyph.
fn chain_marker(ui: &mut egui::Ui) -> egui::Response {
    let size = egui::vec2(10.0, ui.spacing().interact_size.y);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    let stroke = egui::Stroke::new(1.2, ui.visuals().weak_text_color());
    let c = rect.center();
    let (left, top) = (rect.left() + 1.5, c.y - 5.0);
    let corner = egui::pos2(left, c.y + 2.0);
    let tip = egui::pos2(rect.right() - 1.0, corner.y);
    let painter = ui.painter();
    painter.line_segment([egui::pos2(left, top), corner], stroke);
    painter.line_segment([corner, tip], stroke);
    painter.line_segment([tip, tip + egui::vec2(-3.0, -3.0)], stroke);
    painter.line_segment([tip, tip + egui::vec2(-3.0, 3.0)], stroke);
    resp
}

/// The Project settings row below the layers, selected while no layer is.
/// Returns whether it was clicked.
fn project_row(ui: &mut egui::Ui, is_selected: bool) -> bool {
    let height = ui.spacing().interact_size.y + 4.0;
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    if is_selected {
        ui.painter().rect_filled(
            rect,
            2.0,
            ui.visuals().selection.bg_fill.gamma_multiply(0.5),
        );
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let builder = egui::UiBuilder::new()
        .max_rect(rect.shrink2(egui::vec2(4.0, 0.0)))
        .layout(egui::Layout::left_to_right(egui::Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.add(
            egui::Label::new(egui::RichText::new("Project settings").strong())
                .selectable(false)
                .truncate(),
        );
    });
    resp.on_hover_text("Project settings: output, padding, tempo, analysis")
        .clicked()
}

/// Something the user did in the list.
#[derive(Clone, Debug, PartialEq)]
pub enum ListAction {
    AddImage,
    AddVideo,
    AddText,
    AddScript,
    /// A built-in filter, by id.
    AddFilter(String),
    /// A filter from a user shader file (a file dialog).
    AddFilterFile,
    /// A shader layer (a file dialog).
    AddShader,
    Select(LayerId),
    /// The Project row: shows the Project view (`features/project-settings.md`).
    SelectProject,
    SetEnabled(LayerId, bool),
    Rename(LayerId, String),
    Remove(LayerId),
    Duplicate(LayerId),
    /// To this array index.
    MoveTo(LayerId, usize),
    /// Moves the layer's chain ([`chain_at`]) to start at this array index.
    MoveChain(LayerId, usize),
}

/// What a row shows on its right, besides its buttons.
struct RowTags {
    /// Why the layer's media can't be used.
    error: Option<String>,
    /// A video's proxy progress.
    status: Option<String>,
    /// The type label ([`type_label`]).
    label: String,
}

/// The list's own UI state.
#[derive(Default)]
pub struct LayerList {
    /// The row being renamed, with the name typed so far.
    renaming: Option<(LayerId, String)>,
    /// Focus the rename field on its first frame.
    focus_rename: bool,
    /// The row being dragged.
    dragging: Option<LayerId>,
    /// The selection last shown, and when it changed (egui time).
    selection_seen: (Option<LayerId>, f64),
    /// Whether the selected row's buttons take clicks. They appear under
    /// the pointer when a click selects the row, so the second click of a
    /// double-click (to rename) mustn't land on them.
    buttons_armed: bool,
}

/// How long after the selection changes its row's buttons ignore clicks:
/// longer than a double-click.
const ARM_DELAY: f64 = 0.5;

impl LayerList {
    /// Shows the Add… menu and the rows. Returns what the user did.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        selected: Option<LayerId>,
        media: MediaState,
    ) -> Vec<ListAction> {
        let mut actions = Vec::new();
        let now = ui.input(|i| i.time);
        if self.selection_seen.0 != selected {
            self.selection_seen = (selected, now);
        }
        self.buttons_armed = now - self.selection_seen.1 > ARM_DELAY;
        if let Some((id, _)) = &self.renaming
            && project.layer(*id).is_none()
        {
            self.renaming = None;
        }
        ui.menu_button("Add…", |ui| {
            // Media first, then generated content.
            if ui
                .button("Image…")
                .on_hover_text("Add a PNG or JPEG above the selected layer")
                .clicked()
            {
                actions.push(ListAction::AddImage);
            }
            if ui
                .button("Video…")
                .on_hover_text("Add a video clip at the playhead, above the selected layer")
                .clicked()
            {
                actions.push(ListAction::AddVideo);
            }
            ui.separator();
            if ui
                .button("Text")
                .on_hover_text("Add a text layer above the selected layer")
                .clicked()
            {
                actions.push(ListAction::AddText);
            }
            if ui
                .button("Script…")
                .on_hover_text("Add a Lua script layer above the selected layer")
                .clicked()
            {
                actions.push(ListAction::AddScript);
            }
            ui.menu_button("Filter", |ui| {
                for def in mvs_render::filter::builtins() {
                    if ui
                        .button(&def.name)
                        .on_hover_text(
                            "Filter the selected layer, or everything below when \
                             nothing is selected",
                        )
                        .clicked()
                    {
                        actions.push(ListAction::AddFilter(def.id.clone()));
                        ui.close();
                    }
                }
                ui.separator();
                if ui
                    .button("From file…")
                    .on_hover_text(
                        "A filter from a .wgsl shader file, over the selected layer or \
                         everything below",
                    )
                    .clicked()
                {
                    actions.push(ListAction::AddFilterFile);
                    ui.close();
                }
            });
            if ui
                .button("Shader…")
                .on_hover_text("A layer drawn by a .wgsl shader file, above the selected layer")
                .clicked()
            {
                actions.push(ListAction::AddShader);
            }
        })
        .response
        .on_hover_text("Add a layer above the selected layer");
        ui.separator();
        let len = project.layers.len();
        let mut row_rects = Vec::with_capacity(len);
        egui::ScrollArea::both()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for row in 0..len {
                    let layer = &project.layers[row_to_index(len, row)];
                    let error = layer_error(layer, media);
                    let status = match &layer.content {
                        Content::Video(v) => media
                            .videos
                            .proxy_progress(&v.path)
                            .map(|p| format!("proxy {:.0}%", p * 100.0)),
                        _ => None,
                    };
                    let selected = selected == Some(layer.id);
                    let tags = RowTags {
                        error,
                        status,
                        label: type_label(&layer.content, media.shaders),
                    };
                    let rect = self.row(ui, layer, selected, tags, &mut actions);
                    row_rects.push(rect);
                }
                // Below the layers: everything is built on it.
                if project_row(ui, selected.is_none()) {
                    actions.push(ListAction::SelectProject);
                }
                self.drop_marker(ui, project, &row_rects, &mut actions);
            });
        actions
    }

    fn row(
        &mut self,
        ui: &mut egui::Ui,
        layer: &Layer,
        is_selected: bool,
        tags: RowTags,
        actions: &mut Vec<ListAction>,
    ) -> egui::Rect {
        let RowTags {
            error,
            status,
            label,
        } = tags;
        let id = layer.id;
        let height = ui.spacing().interact_size.y + 4.0;
        // The row's background first, so the widgets on it take their own
        // clicks; it gets the rest, and the drags.
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::click_and_drag(),
        );
        if is_selected {
            ui.painter().rect_filled(
                rect,
                2.0,
                ui.visuals().selection.bg_fill.gamma_multiply(0.5),
            );
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(rect, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        if resp.clicked() || resp.drag_started() {
            actions.push(ListAction::Select(id));
        }
        if resp.double_clicked() {
            self.renaming = Some((id, layer.name.clone()));
            self.focus_rename = true;
        }
        if resp.drag_started() {
            self.dragging = Some(id);
        }
        let builder = egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(4.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center));
        ui.scope_builder(builder, |ui| {
            if !layer.enabled {
                ui.multiply_opacity(0.45);
            }
            let toggle = if layer.enabled { "hide" } else { "show" };
            let hint = if layer.enabled {
                "Hide this layer"
            } else {
                "Show this layer"
            };
            if ui.small_button(toggle).on_hover_text(hint).clicked() {
                actions.push(ListAction::SetEnabled(id, !layer.enabled));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if is_selected {
                    if ui
                        .small_button("remove")
                        .on_hover_text("Remove this layer (Delete)")
                        .clicked()
                        && self.buttons_armed
                    {
                        actions.push(ListAction::Remove(id));
                    }
                    if ui
                        .small_button("duplicate")
                        .on_hover_text("Duplicate this layer (Ctrl+D)")
                        .clicked()
                        && self.buttons_armed
                    {
                        actions.push(ListAction::Duplicate(id));
                    }
                }
                if let Some(error) = error {
                    ui.colored_label(ui.visuals().error_fg_color, "error")
                        .on_hover_text(error);
                }
                if let Some(status) = status {
                    ui.label(
                        egui::RichText::new(status)
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    )
                    .on_hover_text("Making the proxy the preview scrubs with");
                }
                // Not selectable, so a drag that starts on it moves the row.
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(label)
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    )
                    .selectable(false),
                );
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if is_layer_filter(layer) {
                        chain_marker(ui).on_hover_text("Filters the layer below");
                    }
                    self.name(ui, layer, actions);
                });
            });
        });
        rect
    }

    /// The name, or the rename field. A rename is committed on Enter or focus
    /// loss, and Esc cancels it.
    fn name(&mut self, ui: &mut egui::Ui, layer: &Layer, actions: &mut Vec<ListAction>) {
        let id = layer.id;
        match &mut self.renaming {
            Some((renaming, text)) if *renaming == id => {
                let resp =
                    ui.add(egui::TextEdit::singleline(text).desired_width(ui.available_width()));
                if self.focus_rename {
                    resp.request_focus();
                    self.focus_rename = false;
                } else if resp.lost_focus() {
                    if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        actions.push(ListAction::Rename(id, text.clone()));
                    }
                    self.renaming = None;
                }
            }
            _ => {
                ui.add(egui::Label::new(&layer.name).truncate().selectable(false));
            }
        }
    }

    /// While a row is dragged: the insertion line, and the move on release.
    fn drop_marker(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        row_rects: &[egui::Rect],
        actions: &mut Vec<ListAction>,
    ) {
        let Some(id) = self.dragging else {
            return;
        };
        let (Some(from), Some(pointer)) = (
            project.layer_index(id),
            ui.input(|i| i.pointer.interact_pos()),
        ) else {
            self.dragging = None;
            return;
        };
        let len = project.layers.len();
        // The row the pointer is over, clamped to the list.
        let row = row_rects
            .iter()
            .position(|r| pointer.y < r.bottom())
            .unwrap_or(len - 1);
        let to = row_to_index(len, row);
        // Shift-drag moves the layer with its chain.
        let chain = ui
            .input(|i| i.modifiers.shift)
            .then(|| chain_at(&project.layers, from))
            .filter(|c| c.start() != c.end());
        let moves = match &chain {
            Some(c) => chain_drop_start(len, c, to).is_some(),
            None => to != from,
        };
        if moves {
            let r = row_rects[row];
            // Moving up lands above the hovered row; moving down, below it.
            let y = if to > from { r.top() } else { r.bottom() };
            ui.painter().hline(
                r.x_range(),
                y,
                egui::Stroke::new(2.0, ui.visuals().selection.stroke.color),
            );
            if let Some(c) = &chain {
                // Mark the rows that move along.
                for index in c.clone() {
                    let r = row_rects[index_to_row(len, index)];
                    ui.painter().rect_stroke(
                        r.shrink(1.0),
                        2.0,
                        egui::Stroke::new(1.0, ui.visuals().selection.stroke.color),
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }
        if ui.input(|i| i.pointer.any_released()) {
            match &chain {
                Some(c) => {
                    if let Some(start) = chain_drop_start(len, c, to) {
                        actions.push(ListAction::MoveChain(id, start));
                    }
                }
                None if to != from => actions.push(ListAction::MoveTo(id, to)),
                None => {}
            }
            self.dragging = None;
        }
    }

    /// Whether a rename field is open, so the app's shortcuts stay off.
    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mvs_core::project::ImageContent;

    fn ids(v: &[u64]) -> Vec<LayerId> {
        v.iter().map(|&i| LayerId(i)).collect()
    }

    #[test]
    fn rows_count_from_the_top() {
        // Three layers: row 0 is the last array element.
        assert_eq!(row_to_index(3, 0), 2);
        assert_eq!(row_to_index(3, 2), 0);
        for i in 0..3 {
            assert_eq!(row_to_index(3, index_to_row(3, i)), i);
        }
    }

    #[test]
    fn new_layers_go_above_the_selection_or_on_top() {
        let mut p = Project::default();
        for _ in 0..3 {
            let id = p.alloc_layer_id();
            p.layers.push(Layer::new(
                id,
                "x",
                1,
                Content::Image(ImageContent::default()),
            ));
        }
        assert_eq!(insert_index(&p, None), 3);
        assert_eq!(insert_index(&p, Some(LayerId(1))), 1);
        assert_eq!(insert_index(&p, Some(LayerId(3))), 3);
        assert_eq!(insert_index(&p, Some(LayerId(99))), 3, "stale selection");
    }

    #[test]
    fn move_targets() {
        assert_eq!(move_target(4, 1, Move::Up), Some(2));
        assert_eq!(move_target(4, 3, Move::Up), None);
        assert_eq!(move_target(4, 1, Move::Down), Some(0));
        assert_eq!(move_target(4, 0, Move::Down), None);
        assert_eq!(move_target(4, 1, Move::Top), Some(3));
        assert_eq!(move_target(4, 3, Move::Top), None);
        assert_eq!(move_target(4, 2, Move::Bottom), Some(0));
        assert_eq!(move_target(1, 0, Move::Top), None);
    }

    fn layer(content: Content) -> Layer {
        Layer::new(LayerId(0), "x", 1, content)
    }

    /// A user shader's row: its name once a version runs, and `error` for
    /// one that hasn't compiled or whose save doesn't.
    #[test]
    fn user_shader_rows() {
        use std::sync::Arc;
        let content = Content::Shader(mvs_core::project::ShaderContent {
            source: "fx/plasma.wgsl".into(),
            ..Default::default()
        });
        let mut shaders = BTreeMap::new();
        assert_eq!(type_label(&content, &shaders), "shader");
        let def = mvs_render::filter::user::load(
            "/* mvs-filter\nname = \"Plasma\"\n*/\nfn pixel(uv: vec2f) -> vec4f { return vec4f(1.0); }\n",
            "plasma",
        )
        .unwrap();
        let running = ShaderStatus {
            running: Some(Arc::new(def)),
            error: None,
        };
        shaders.insert("fx/plasma.wgsl".to_string(), running.clone());
        assert_eq!(type_label(&content, &shaders), "plasma");
        let (images, videos, families, scripts) = (
            ImageCache::default(),
            VideoFiles::new(None),
            Families::default(),
            BTreeMap::new(),
        );
        let error = |shaders: &BTreeMap<String, ShaderStatus>| {
            let media = MediaState {
                images: &images,
                videos: &videos,
                families: &families,
                scripts: &scripts,
                shaders,
            };
            layer_error(&layer(content.clone()), media)
        };
        assert_eq!(error(&shaders), None);
        let failing = ShaderStatus {
            error: Some("line 3: oops".into()),
            ..running
        };
        shaders.insert("fx/plasma.wgsl".into(), failing);
        assert_eq!(error(&shaders).as_deref(), Some("line 3: oops"));
        shaders.insert("fx/plasma.wgsl".into(), ShaderStatus::default());
        assert!(error(&shaders).unwrap().contains("hasn't compiled"));
        assert_eq!(error(&BTreeMap::new()), None, "not drawn yet");
    }

    fn filter(scope: FilterScope) -> Content {
        Content::Filter(mvs_core::project::FilterContent {
            filter: "blur".into(),
            scope,
            ..Default::default()
        })
    }

    /// Bottom to top: image, two `"layer"` filters, a `"below"` filter, a
    /// `"layer"` filter, an image.
    fn stack() -> Vec<Layer> {
        let image = || Content::Image(ImageContent::default());
        [
            image(),
            filter(FilterScope::Layer),
            filter(FilterScope::Layer),
            filter(FilterScope::Below),
            filter(FilterScope::Layer),
            image(),
        ]
        .into_iter()
        .map(layer)
        .collect()
    }

    #[test]
    fn chains_take_the_layer_filters_directly_above() {
        let s = stack();
        assert_eq!(chain_at(&s, 0), 0..=2);
        // On a filter: it and the filters above it in the chain.
        assert_eq!(chain_at(&s, 1), 1..=2);
        assert_eq!(chain_at(&s, 2), 2..=2);
        // A "below" filter with a "layer" filter above it.
        assert_eq!(chain_at(&s, 3), 3..=4);
        assert_eq!(chain_at(&s, 5), 5..=5);
    }

    /// Applies `MoveLayer`s as the command does.
    fn apply(ids: &mut Vec<LayerId>, moves: &[(LayerId, usize)]) {
        for &(id, to) in moves {
            let from = ids.iter().position(|&i| i == id).unwrap();
            let l = ids.remove(from);
            ids.insert(to, l);
        }
    }

    #[test]
    fn chain_moves_keep_the_chain_together_and_in_order() {
        let ids = ids(&[1, 2, 3, 4, 5, 6]);
        let chain = 1..=3;
        let moved = |to| {
            let mut v = ids.clone();
            apply(&mut v, &chain_moves(&ids, &chain, to));
            v.into_iter().map(|i| i.0).collect::<Vec<_>>()
        };
        assert_eq!(moved(0), [2, 3, 4, 1, 5, 6]);
        assert_eq!(moved(2), [1, 5, 2, 3, 4, 6]);
        assert_eq!(moved(3), [1, 5, 6, 2, 3, 4]);
        assert_eq!(moved(1), [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn chain_move_targets() {
        let chain = 1..=3;
        assert_eq!(chain_move_target(6, &chain, Move::Up), Some(2));
        assert_eq!(chain_move_target(6, &chain, Move::Down), Some(0));
        assert_eq!(chain_move_target(6, &chain, Move::Top), Some(3));
        assert_eq!(chain_move_target(6, &chain, Move::Bottom), Some(0));
        assert_eq!(chain_move_target(4, &chain, Move::Up), None);
        assert_eq!(chain_move_target(4, &chain, Move::Top), None);
        assert_eq!(chain_move_target(6, &(0..=1), Move::Down), None);
        assert_eq!(chain_move_target(6, &(0..=1), Move::Bottom), None);
    }

    #[test]
    fn chain_drops() {
        let chain = 1..=3;
        // Dropped on the top row: the chain's top lands there.
        assert_eq!(chain_drop_start(6, &chain, 5), Some(3));
        assert_eq!(chain_drop_start(6, &chain, 4), Some(2));
        // Dropped on its own rows: no move.
        assert_eq!(chain_drop_start(6, &chain, 2), None);
        assert_eq!(chain_drop_start(6, &chain, 3), None);
        // Downward: its bottom lands there.
        assert_eq!(chain_drop_start(6, &chain, 0), Some(0));
    }

    #[test]
    fn selection_after_remove_prefers_the_layer_below() {
        let old = ids(&[1, 2, 3]);
        let sel = Some(LayerId(2));
        assert_eq!(selection_after(&old, &ids(&[1, 3]), sel), Some(LayerId(1)));
        // Nothing below: the one above.
        let sel = Some(LayerId(1));
        assert_eq!(selection_after(&old, &ids(&[2, 3]), sel), Some(LayerId(2)));
        assert_eq!(selection_after(&ids(&[1]), &[], sel), None);
        // Removing another layer keeps the selection.
        assert_eq!(selection_after(&old, &ids(&[1, 2]), sel), sel);
    }

    #[test]
    fn selection_after_undo() {
        // Undo of an add removes the selected layer: it moves as for Remove.
        let sel = Some(LayerId(4));
        assert_eq!(
            selection_after(&ids(&[1, 4, 2]), &ids(&[1, 2]), sel),
            Some(LayerId(1))
        );
        // Undoing the removal of the selected layer selects it again.
        assert_eq!(
            selection_after(&ids(&[1, 3]), &ids(&[1, 2, 3]), Some(LayerId(1))),
            Some(LayerId(2))
        );
        // A move or a parameter change keeps it.
        assert_eq!(
            selection_after(&ids(&[1, 2]), &ids(&[2, 1]), Some(LayerId(1))),
            Some(LayerId(1))
        );
        // The last layer gone, then back.
        assert_eq!(selection_after(&ids(&[5]), &[], Some(LayerId(5))), None);
        assert_eq!(selection_after(&[], &ids(&[5]), None), Some(LayerId(5)));
    }

    #[test]
    fn duplicate_names_take_the_first_free_number() {
        assert_eq!(duplicate_name(["bg"], "bg"), "bg 2");
        assert_eq!(duplicate_name(["bg", "bg 2"], "bg"), "bg 3");
        assert_eq!(duplicate_name(["bg", "bg 2"], "bg 2"), "bg 3");
        assert_eq!(duplicate_name(["bg", "bg 3"], "bg"), "bg 2");
        // Not a numeric suffix: kept whole.
        assert_eq!(duplicate_name(["Take 2b"], "Take 2b"), "Take 2b 2");
        assert_eq!(duplicate_name(["a "], "a "), "a  2");
        assert_eq!(duplicate_name([""], ""), " 2");
    }

    #[test]
    fn native_scale_shows_output_pixels() {
        assert_eq!(native_scale([125, 125], [250, 250]), 0.5);
        assert_eq!(native_scale([125, 125], [500, 500]), 0.25);
        // The side that limits the contain fit decides.
        assert_eq!(native_scale([960, 270], [1920, 1080]), 0.5);
        assert_eq!(native_scale([3840, 1080], [1920, 1080]), 2.0);
    }

    #[test]
    fn image_names_are_file_stems() {
        assert_eq!(media_layer_name("img/bg.png"), "bg");
        assert_eq!(media_layer_name(r"C:\pics\cover.art.jpg"), "cover.art");
        assert_eq!(media_layer_name("noext"), "noext");
        assert_eq!(media_layer_name(".png"), ".png");
    }
}
