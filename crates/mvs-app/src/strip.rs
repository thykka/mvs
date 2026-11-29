//! The timeline strip (`features/timeline-strip.md`): the waveform across
//! project time with the beat/bar grid and the playhead, and below it a row
//! per layer with its in/out bar. It replaces the app shell's scrub bar.
//!
//! - The wheel zooms around the pointer (Ctrl+wheel and pinch too); Shift+
//!   wheel or a horizontal wheel pans, and so does a middle-button drag
//!   anywhere or a drag on an empty part of the layer rows.
//! - On the waveform: press to seek, drag to scrub; Shift-drag fine-tunes
//!   from the playhead. The app decides what each move plays.
//! - On a layer row: click a bar to select it; drag its in or out edge to
//!   set the timing, snapped to frames, or to beats with Ctrl. A video
//!   clip's in edge trims it, keeping its picture in place
//!   (`features/video-layer.md` → Timeline). Drag the bar's body to move
//!   the layer with its keys, snapped the same way; Shift moves it without
//!   them.
//! - A layer with keys gets an expander at the row's left end. Collapsed,
//!   the row shows a diamond on every frame with a key; expanded, a row per
//!   keyed path follows with its diamonds and value line
//!   (`features/keyframes.md` → Timeline strip).
//! - Keys: click a diamond to select it (on a collapsed row, every key on
//!   that frame), Shift-click to add; drag on an empty part of a key row to
//!   box-select. Dragging a selected key moves the selection, snapped to
//!   frames, or to beats with Ctrl. Delete removes it (the app's shortcut),
//!   double-click puts the playhead on the key, right-click eases it. The
//!   new key lists are in [`crate::key_edit`].
//!
//! The math is in [`crate::timeline`]; this file only draws and turns input
//! into [`StripAction`]s.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui;
use mvs_audio::peaks::PeakOverview;
use mvs_core::modulation::keyframes::{Ease, Key, KeyValue, key_frame};
use mvs_core::project::{Content, Layer, LayerId, Project};
use mvs_core::time::{Timing, frame_at, frame_time};
use mvs_script::decl::ParamDecl;

use crate::inspector::option_label;
use crate::key_edit::{self, KeyRef, Selection};
use crate::key_rows::{self, KEY_AMBER, Row, Track};
use crate::position::drag_time;
use crate::time_field::Grid;
use crate::timeline::{
    Edge, LineKind, View, body_delta, drag_edge, edge_at, grid_lines, moved_timing,
    nearest_beat_time, nearest_frame_time, snap_edge,
};

const WAVE_HEIGHT: f32 = 64.0;
/// Gridlines: mid-gray (#808080) at these opacities, over the waveform.
// TODO(ui): make the grid colors app settings.
const BAR_LINE_ALPHA: f32 = 0.5;
const BEAT_LINE_ALPHA: f32 = 0.3;
/// Bar numbers, opaque on a small dark backing.
const LABEL_GRAY: u8 = 210;
const ROW_HEIGHT: f32 = 16.0;
/// How close to an in/out edge, in pixels, a press grabs it.
const EDGE_GRAB_PX: f32 = 4.0;
/// The expander of a layer with keys: pixels from the strip's left edge,
/// past the reach of an in edge at the left edge.
const EXPANDER_X: std::ops::Range<f32> = 6.0..16.0;
/// A key diamond's half width.
const DIAMOND_PX: f32 = 4.0;
/// Wheel points per doubling of the zoom. A mouse wheel notch is about 50
/// points, so a notch zooms by about 1.19×.
const WHEEL_PER_DOUBLING: f64 = 200.0;

/// What the strip shows, from the app.
pub struct StripContext<'a> {
    pub project: &'a Project,
    /// Project end in seconds.
    pub end: f64,
    /// The decoded audio's length, for shading the padding.
    pub audio_len: f64,
    pub peaks: Option<&'a PeakOverview>,
    /// The time of the frame the preview shows.
    pub playhead: f64,
    /// The audio clock, for a smooth playhead while playing.
    pub clock: f64,
    pub playing: bool,
    pub selected: Option<LayerId>,
    /// Video layers whose proxy is being made, with how far it is (0 to 1).
    pub proxy_progress: BTreeMap<LayerId, f32>,
    /// The params a layer declares, which its key rows follow.
    pub declared: &'a dyn Fn(&Layer) -> Option<&'a [ParamDecl]>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StripAction {
    /// The playhead was pressed (`first`) or dragged onto a new frame, at
    /// that frame's time.
    Playhead {
        t: f64,
        first: bool,
    },
    /// The button that moved the playhead was released.
    Released,
    Select(LayerId),
    /// An in/out, body or key drag, or an edit of several key lists, starts
    /// or ends: one undo step in between.
    BeginGesture,
    EndGesture,
    Timing(LayerId, Timing),
    /// A video clip's in edge was trimmed: its timing with the `source_in`
    /// that keeps the picture in place.
    Trim {
        layer: LayerId,
        timing: Timing,
        source_in: f64,
    },
    /// A path's new key list; `None` removes its keys.
    Keys {
        layer: LayerId,
        path: String,
        keys: Option<Vec<Key>>,
    },
    /// Put the playhead on this frame (a double-clicked key).
    Seek(u64),
}

/// A drag of the selected keys.
struct KeyDrag {
    /// The frame of the grabbed key, which snapping applies to.
    grabbed: i64,
    origin_x: f32,
    /// The key lists of the selection's paths before the drag: every step
    /// moves them from here, so a key passed over comes back.
    originals: BTreeMap<(LayerId, String), Vec<Key>>,
    /// The selection before the drag.
    base: Selection,
    delta: i64,
}

/// A drag of a layer bar's body.
struct BodyDrag {
    layer: LayerId,
    origin_x: f32,
    /// The layer's timing and key lists before the drag: every step moves
    /// them from here.
    timing: Timing,
    keys: BTreeMap<String, Vec<Key>>,
    /// The key selection before the drag.
    base: Selection,
    /// The move sent last: frames, and whether the keys went along.
    sent: (i64, bool),
}

/// An in or out edge drag.
struct EdgeDrag {
    layer: LayerId,
    edge: Edge,
    /// A video clip's timing and `source_in` before an in-edge trim.
    trim: Option<(Timing, f64)>,
}

/// A box selection in progress.
struct BoxSelect {
    origin: egui::Pos2,
    /// What stays selected besides the box: the selection with Shift held.
    base: Selection,
}

/// A playhead press in progress.
struct Scrub {
    /// The dragged time, before snapping to frames.
    t: f64,
    frame: u64,
}

/// The strip's own state: zoom and the drag in progress. Not saved.
#[derive(Default)]
pub struct Strip {
    /// `None` while zoomed all the way out, so the fit follows the window
    /// width and the project length.
    view: Option<View>,
    scrub: Option<Scrub>,
    edge: Option<EdgeDrag>,
    body: Option<BodyDrag>,
    panning: bool,
    last_playhead: Option<f64>,
    /// Layers whose key rows show.
    expanded: BTreeSet<LayerId>,
    /// The selected keys.
    keys: Selection,
    key_drag: Option<KeyDrag>,
    boxing: Option<BoxSelect>,
    /// The layer selection the strip last saw or made: when it changes
    /// elsewhere (the layer list), the key selection goes.
    seen_selected: Option<LayerId>,
    /// The selection after a drag step, taken up on the next frame.
    moved_selection: Option<Selection>,
}

/// What's under the pointer on the rows.
#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Expander(LayerId),
    Edge(LayerId, Edge),
    Bar(LayerId),
    /// An empty part of a key row: selects its layer.
    KeyRow(LayerId),
    /// A diamond: the keys it stands for, on `frame`.
    Key {
        layer: LayerId,
        refs: Vec<KeyRef>,
        frame: i64,
    },
}

/// The keys of `layer` on `frame`, a collapsed row's diamond.
fn refs_at(layer: &Layer, project: &Project, frame: i64) -> Vec<KeyRef> {
    layer
        .keyframes
        .iter()
        .filter(|(_, keys)| key_rows::key_frames(keys, project).contains(&frame))
        .map(|(path, _)| KeyRef {
            layer: layer.id,
            path: path.clone(),
            frame,
        })
        .collect()
}

/// The diamonds a row shows: each frame with the keys it stands for.
/// Expanded layer rows show none.
fn row_diamonds(
    row: &Row,
    project: &Project,
    expanded: &BTreeSet<LayerId>,
) -> Vec<(i64, Vec<KeyRef>)> {
    let Some(layer) = project.layers.get(row.layer_index()) else {
        return Vec::new();
    };
    match row {
        Row::Path(_, path) => layer.keyframes.get(path).map_or_else(Vec::new, |keys| {
            key_rows::key_frames(keys, project)
                .into_iter()
                .map(|frame| {
                    let r = KeyRef {
                        layer: layer.id,
                        path: path.clone(),
                        frame,
                    };
                    (frame, vec![r])
                })
                .collect()
        }),
        Row::Layer(_) if expanded.contains(&layer.id) => Vec::new(),
        Row::Layer(_) => key_rows::layer_key_frames(layer, project)
            .into_iter()
            .map(|frame| (frame, refs_at(layer, project, frame)))
            .collect(),
    }
}

impl Strip {
    /// Whether the playhead is held, so the app keeps repainting.
    pub fn is_scrubbing(&self) -> bool {
        self.scrub.is_some()
    }

    pub fn has_selected_keys(&self) -> bool {
        !self.keys.is_empty()
    }

    /// Removes the selected keys, as one undo step.
    pub fn delete_keys(&mut self, project: &Project) -> Vec<StripAction> {
        let mut actions = vec![StripAction::BeginGesture];
        for ((layer, path), frames) in key_edit::by_path(&self.keys) {
            if let Some(keys) = project.layer(layer).and_then(|l| l.keyframes.get(&path)) {
                let keys = key_edit::removed(keys, project, &frames);
                actions.push(StripAction::Keys { layer, path, keys });
            }
        }
        actions.push(StripAction::EndGesture);
        self.keys.clear();
        actions
    }

    /// Re-eases the selected keys, as one undo step.
    fn ease_keys(&self, project: &Project, ease: Ease, actions: &mut Vec<StripAction>) {
        actions.push(StripAction::BeginGesture);
        for ((layer, path), frames) in key_edit::by_path(&self.keys) {
            if let Some(keys) = project.layer(layer).and_then(|l| l.keyframes.get(&path)) {
                let new = key_edit::eased(keys, project, &frames, ease);
                if new != *keys {
                    actions.push(StripAction::Keys {
                        layer,
                        path,
                        keys: Some(new),
                    });
                }
            }
        }
        actions.push(StripAction::EndGesture);
    }

    fn select(&mut self, id: LayerId, actions: &mut Vec<StripAction>) {
        self.seen_selected = Some(id);
        actions.push(StripAction::Select(id));
    }

    pub fn show(&mut self, ui: &mut egui::Ui, cx: &StripContext) -> Vec<StripAction> {
        let mut actions = Vec::new();
        let project = cx.project;
        let fps = project.output.fps.max(1);
        let end = cx.end.max(0.0);
        let width = ui.available_width().max(1.0);
        // TODO(timeline): scroll the rows vertically once there are many.
        self.expanded
            .retain(|id| project.layer(*id).is_some_and(|l| !l.keyframes.is_empty()));
        // A drag step's selection, now that the app has moved its keys.
        if let Some(keys) = self.moved_selection.take() {
            self.keys = keys;
        }
        if self.key_drag.is_none() && self.body.is_none() {
            if cx.selected != self.seen_selected {
                self.keys.clear();
            }
            self.keys = key_edit::pruned(&self.keys, project);
        }
        self.seen_selected = cx.selected;
        let rows = key_rows::rows(project, &self.expanded, cx.declared);
        let size = egui::vec2(width, WAVE_HEIGHT + rows.len() as f32 * ROW_HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let wave_rect = egui::Rect::from_min_size(rect.min, egui::vec2(width, WAVE_HEIGHT));
        let rows_rect =
            egui::Rect::from_min_max(egui::pos2(rect.left(), wave_rect.bottom()), rect.max);
        let id = egui::Id::unique("timeline_strip");
        let wave = ui.interact(wave_rect, id.with("wave"), egui::Sense::click_and_drag());
        let row_resp = ui.interact(rows_rect, id.with("rows"), egui::Sense::click_and_drag());
        let left = rect.left();

        let mut view = self.view.unwrap_or_else(|| View::fit(end, width, fps));
        view = view.clamped(end, width, fps);

        // Follow the playhead: by pages while playing; while paused, only
        // when it moves, so panning away from it sticks.
        if cx.playing {
            view = view.follow(cx.clock, true, end, width, fps);
        } else if self.last_playhead != Some(cx.playhead) {
            view = view.follow(cx.playhead, false, end, width, fps);
        }
        self.last_playhead = Some(cx.playhead);

        // Wheel: zoom around the pointer, pan sideways.
        if let Some(pointer) = ui.input(|i| i.pointer.hover_pos())
            && rect.contains(pointer)
        {
            let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta()));
            let x = pointer.x - left;
            if scroll.y != 0.0 {
                let factor = 2f64.powf(f64::from(scroll.y) / WHEEL_PER_DOUBLING);
                view = view.zoom_at(x, factor, end, width, fps);
            }
            if zoom != 1.0 {
                view = view.zoom_at(x, f64::from(zoom), end, width, fps);
            }
            if scroll.x != 0.0 {
                view = view.pan(scroll.x, end, width, fps);
            }
            ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
        }
        for resp in [&wave, &row_resp] {
            if resp.dragged_by(egui::PointerButton::Middle) {
                view = view.pan(resp.drag_delta().x, end, width, fps);
            }
        }

        self.playhead_input(ui, &wave, &view, cx, &mut actions);
        let hovered_edge = self.row_input(
            ui,
            &row_resp,
            (rows_rect, &rows),
            &mut view,
            cx,
            &mut actions,
        );
        let grid = Grid::of(project);

        // Draw.
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        let x_of = |t: f64| left + view.x_of(t);
        let x_end = x_of(end).min(rect.right());
        painter.rect_filled(
            egui::Rect::from_min_max(wave_rect.min, egui::pos2(x_end, wave_rect.bottom())),
            2.0,
            visuals.extreme_bg_color,
        );
        // Head and tail padding: no audio there.
        let head = project.padding.head;
        let padding = visuals.widgets.noninteractive.bg_fill;
        for (a, b) in [(0.0, head), (head + cx.audio_len, end)] {
            if b > a {
                let r = egui::Rect::from_x_y_ranges(
                    x_of(a).max(left)..=x_of(b).min(rect.right()),
                    wave_rect.y_range(),
                );
                painter.rect_filled(r, 0.0, padding);
            }
        }

        if let Some(peaks) = cx.peaks {
            let color = visuals.widgets.inactive.fg_stroke.color;
            let (mid, half) = (wave_rect.center().y, WAVE_HEIGHT / 2.0 - 2.0);
            let last_px = (x_end - left).max(0.0) as usize;
            for px in 0..last_px.min(width as usize) {
                let t0 = view.t_at(px as f32) - head;
                let t1 = view.t_at(px as f32 + 1.0) - head;
                if let Some((lo, hi)) = peaks.range(t0, t1) {
                    let x = left + px as f32 + 0.5;
                    painter.line_segment(
                        [
                            egui::pos2(x, mid - hi * half),
                            egui::pos2(x, mid - lo * half),
                        ],
                        egui::Stroke::new(1.0, color),
                    );
                }
            }
        }

        // Gridlines and bar numbers go over the waveform, so they stay
        // visible against a busy one.
        for line in grid_lines(&view, width, &grid) {
            let x = x_of(line.t);
            let alpha = match line.kind {
                LineKind::Bar => BAR_LINE_ALPHA,
                LineKind::Beat => BEAT_LINE_ALPHA,
            };
            painter.vline(
                x,
                rect.y_range(),
                egui::Stroke::new(1.0, egui::Color32::from_gray(128).gamma_multiply(alpha)),
            );
            if let Some(n) = line.label {
                let galley = painter.layout_no_wrap(
                    n.to_string(),
                    egui::FontId::proportional(10.0),
                    egui::Color32::from_gray(LABEL_GRAY),
                );
                let pos = egui::pos2(x + 2.0, wave_rect.top() + 1.0);
                let backing = egui::Rect::from_min_size(pos, galley.size()).expand(1.0);
                painter.rect_filled(backing, 2.0, visuals.extreme_bg_color);
                painter.galley(pos, galley, egui::Color32::from_gray(LABEL_GRAY));
            }
        }

        // Rows, topmost layer first like the layer list, each followed by
        // its key rows while expanded.
        let font = egui::FontId::proportional(10.0);
        let frame_x = |frame: i64| x_of(frame as f64 / f64::from(fps));
        // The frame at each pixel column's middle, for the value lines.
        let columns: Vec<u64> = if rows.iter().any(|r| matches!(r, Row::Path(..))) {
            let last_px = ((x_end - left).max(0.0) as usize).min(width as usize);
            (0..last_px)
                .map(|px| frame_at(view.t_at(px as f32 + 0.5), fps))
                .collect()
        } else {
            Vec::new()
        };
        for (row, kind) in rows.iter().enumerate() {
            let top = rows_rect.top() + row as f32 * ROW_HEIGHT;
            let row_rect =
                egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(width, ROW_HEIGHT));
            let layer = &project.layers[kind.layer_index()];
            let Row::Path(_, path) = kind else {
                self.draw_layer_row(&painter, visuals, row_rect, layer, cx, hovered_edge, &view);
                continue;
            };
            let Some(keys) = layer.keyframes.get(path) else {
                continue;
            };
            let lane = egui::Rect::from_x_y_ranges(left..=x_end, row_rect.y_range());
            painter.rect_filled(lane, 0.0, visuals.faint_bg_color);
            let inner = lane.shrink2(egui::vec2(0.0, 3.0));
            let line_color = visuals.weak_text_color();
            match key_rows::sample(layer, path, keys, project, &columns) {
                Track::Line(ys) => {
                    let points = ys
                        .iter()
                        .enumerate()
                        .map(|(px, y)| {
                            egui::pos2(left + px as f32 + 0.5, inner.bottom() - y * inner.height())
                        })
                        .collect();
                    painter.add(egui::Shape::line(
                        points,
                        egui::Stroke::new(1.0, line_color),
                    ));
                }
                Track::Steps(on) => {
                    let points = on
                        .iter()
                        .enumerate()
                        .map(|(px, on)| {
                            let y = if *on { inner.top() } else { inner.bottom() };
                            egui::pos2(left + px as f32 + 0.5, y)
                        })
                        .collect();
                    painter.add(egui::Shape::line(
                        points,
                        egui::Stroke::new(1.0, line_color),
                    ));
                }
                Track::Colors(colors) => {
                    // One rectangle per run of equal columns.
                    let mut start = 0;
                    for px in 1..=colors.len() {
                        if px == colors.len() || colors[px] != colors[start] {
                            let r = egui::Rect::from_x_y_ranges(
                                left + start as f32..=left + px as f32,
                                inner.y_range(),
                            );
                            painter.rect_filled(r, 0.0, colors[start]);
                            start = px;
                        }
                    }
                }
            }
            for frame in key_rows::key_frames(keys, project) {
                let r = KeyRef {
                    layer: layer.id,
                    path: path.clone(),
                    frame,
                };
                diamond(
                    &painter,
                    egui::pos2(frame_x(frame), row_rect.center().y),
                    visuals,
                    self.keys.contains(&r),
                );
            }
            let galley = painter.layout_no_wrap(
                key_rows::label(layer, path),
                font.clone(),
                visuals.text_color(),
            );
            let pos = egui::pos2(
                left + EXPANDER_X.end + 4.0,
                row_rect.center().y - galley.size().y / 2.0,
            );
            let backing = egui::Rect::from_min_size(pos, galley.size()).expand(1.0);
            painter.rect_filled(backing, 2.0, visuals.extreme_bg_color.gamma_multiply(0.8));
            painter.galley(pos, galley, visuals.text_color());
        }

        if let (Some(b), Some(pos)) = (&self.boxing, ui.input(|i| i.pointer.latest_pos())) {
            let r = egui::Rect::from_two_pos(b.origin, pos).intersect(rows_rect);
            let color = visuals.selection.bg_fill;
            painter.rect_filled(r, 0.0, color.gamma_multiply(0.2));
            painter.rect_stroke(
                r,
                0.0,
                egui::Stroke::new(1.0, color),
                egui::StrokeKind::Inside,
            );
        }

        let shown = if cx.playing { cx.clock } else { cx.playhead };
        painter.vline(
            x_of(shown),
            rect.y_range(),
            egui::Stroke::new(2.0, visuals.selection.bg_fill),
        );

        self.view = (!view.is_fit(end, width, fps)).then_some(view);
        actions
    }

    /// A layer's row: its in/out bar with fades and name, the edge under
    /// the pointer, and for a layer with keys the expander and, collapsed,
    /// a diamond on each frame with a key.
    #[allow(clippy::too_many_arguments)]
    fn draw_layer_row(
        &self,
        painter: &egui::Painter,
        visuals: &egui::Visuals,
        row_rect: egui::Rect,
        layer: &mvs_core::project::Layer,
        cx: &StripContext,
        hovered_edge: Option<(LayerId, Edge)>,
        view: &View,
    ) {
        let left = row_rect.left();
        let end = cx.end.max(0.0);
        let x_of = |t: f64| left + view.x_of(t);
        let top = row_rect.top();
        let t = &layer.timing;
        let (x_in, x_out) = (x_of(t.in_), x_of(t.out_at(end)));
        let bar = egui::Rect::from_min_max(
            egui::pos2(x_in, top + 1.0),
            egui::pos2(x_out.max(x_in + 1.0), top + ROW_HEIGHT - 1.0),
        );
        let selected = cx.selected == Some(layer.id);
        let mut fill = if selected {
            visuals.selection.bg_fill
        } else {
            visuals.widgets.inactive.bg_fill
        };
        if !layer.enabled {
            fill = fill.gamma_multiply(0.4);
        }
        painter.rect_filled(bar, 2.0, fill);
        if let Some(p) = cx.proxy_progress.get(&layer.id) {
            // A thin line along the bottom, filling as the proxy is made.
            let w = bar.width() * p.clamp(0.0, 1.0);
            let line = egui::Rect::from_min_size(
                egui::pos2(bar.left(), bar.bottom() - 2.0),
                egui::vec2(w, 2.0),
            );
            painter.rect_filled(line, 0.0, visuals.warn_fg_color);
        }
        let text_color = if selected {
            visuals.selection.stroke.color
        } else {
            visuals.text_color()
        };
        let fade = egui::Stroke::new(1.0, text_color.gamma_multiply(0.6));
        if t.fade_in > 0.0 {
            let x = x_of(t.in_ + t.fade_in).min(bar.right());
            painter.line_segment([bar.left_bottom(), egui::pos2(x, bar.top())], fade);
        }
        if t.fade_out > 0.0 {
            let x = x_of(t.out_at(end) - t.fade_out).max(bar.left());
            painter.line_segment([egui::pos2(x, bar.top()), bar.right_bottom()], fade);
        }
        let keyed = !layer.keyframes.is_empty();
        let text_left = if keyed { left + EXPANDER_X.end } else { left };
        painter
            .with_clip_rect(bar.intersect(painter.clip_rect()))
            .text(
                egui::pos2(bar.left().max(text_left) + 4.0, bar.center().y),
                egui::Align2::LEFT_CENTER,
                &layer.name,
                egui::FontId::proportional(10.0),
                text_color,
            );
        let grabbed = self
            .edge
            .as_ref()
            .map(|e| (e.layer, e.edge))
            .or(hovered_edge)
            .filter(|(id, _)| *id == layer.id);
        if let Some((_, edge)) = grabbed {
            let x = match edge {
                Edge::In => bar.left(),
                Edge::Out => bar.right(),
            };
            painter.vline(
                x,
                bar.y_range(),
                egui::Stroke::new(2.0, visuals.strong_text_color()),
            );
        }
        if !keyed {
            return;
        }
        let expanded = self.expanded.contains(&layer.id);
        if !expanded {
            let fps = f64::from(cx.project.output.fps.max(1));
            for frame in key_rows::layer_key_frames(layer, cx.project) {
                let x = x_of(frame as f64 / fps);
                let selected = self
                    .keys
                    .iter()
                    .any(|r| r.layer == layer.id && r.frame == frame);
                diamond(
                    painter,
                    egui::pos2(x, row_rect.center().y),
                    visuals,
                    selected,
                );
            }
        }
        // The expander: a triangle pointing right while collapsed, down
        // while expanded, on a small backing so it reads over the bar.
        let r = egui::Rect::from_x_y_ranges(
            left + EXPANDER_X.start..=left + EXPANDER_X.end,
            row_rect.y_range(),
        )
        .shrink2(egui::vec2(0.0, 2.0));
        painter.rect_filled(r, 2.0, visuals.extreme_bg_color);
        let c = r.center();
        let h = 3.0;
        let points = if expanded {
            vec![
                egui::pos2(c.x - h, c.y - h * 0.6),
                egui::pos2(c.x + h, c.y - h * 0.6),
                egui::pos2(c.x, c.y + h * 0.8),
            ]
        } else {
            vec![
                egui::pos2(c.x - h * 0.6, c.y - h),
                egui::pos2(c.x + h * 0.8, c.y),
                egui::pos2(c.x - h * 0.6, c.y + h),
            ]
        };
        painter.add(egui::Shape::convex_polygon(
            points,
            KEY_AMBER,
            egui::Stroke::NONE,
        ));
    }

    /// Press, drag and release on the waveform.
    fn playhead_input(
        &mut self,
        ui: &egui::Ui,
        wave: &egui::Response,
        view: &View,
        cx: &StripContext,
        actions: &mut Vec<StripAction>,
    ) {
        let fps = cx.project.output.fps.max(1);
        let end = cx.end.max(0.0);
        let (primary, fine, dx) = ui.input(|i| {
            (
                i.pointer.primary_down(),
                i.modifiers.shift,
                i.pointer.delta().x,
            )
        });
        let held = primary && wave.is_pointer_button_down_on();
        // A click whose press and release land in one frame never shows as
        // held: it presses and releases at once.
        let pressed = held || wave.clicked();
        if let Some(scrub) = &mut self.scrub {
            if held {
                scrub.t = drag_time(scrub.t, dx, view.secs_per_px, fine, fps, end);
                let frame = frame_at(scrub.t, fps);
                if frame != scrub.frame {
                    scrub.frame = frame;
                    actions.push(StripAction::Playhead {
                        t: frame_time(frame, fps),
                        first: false,
                    });
                }
            }
        } else if pressed {
            // A plain press jumps to the pointer, for rough positioning. A
            // Shift press starts at the playhead, wherever it is, so it only
            // ever fine-tunes. After that, movement is relative, so Shift can
            // be pressed or released mid-drag.
            let at_pointer = wave
                .interact_pointer_pos()
                .map_or(cx.playhead, |p| view.t_at(p.x - wave.rect.left()));
            let t = if fine { cx.playhead } else { at_pointer }.clamp(0.0, end);
            let frame = frame_at(t, fps);
            self.scrub = Some(Scrub { t, frame });
            actions.push(StripAction::Playhead {
                t: frame_time(frame, fps),
                first: true,
            });
        }
        if self.scrub.is_some() && !held {
            self.scrub = None;
            actions.push(StripAction::Released);
        }
    }

    /// Selection, edge and key drags, expanders and panning on the rows.
    /// Returns the edge under the pointer, for highlighting.
    fn row_input(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        (rows_rect, rows): (egui::Rect, &[Row]),
        view: &mut View,
        cx: &StripContext,
        actions: &mut Vec<StripAction>,
    ) -> Option<(LayerId, Edge)> {
        let project = cx.project;
        let grid = &Grid::of(project);
        let fps = project.output.fps.max(1);
        let end = cx.end.max(0.0);
        let width = rows_rect.width();
        let left = rows_rect.left();
        let shown = *view;
        let expanded = self.expanded.clone();
        let frame_x = |frame: i64| shown.x_of(frame as f64 / f64::from(fps));
        // The diamond under `x` (from the strip's left) in `row`, nearest
        // first.
        let diamond_at = |row: &Row, x: f32| -> Option<(i64, Vec<KeyRef>)> {
            row_diamonds(row, project, &expanded)
                .into_iter()
                .map(|(frame, refs)| ((frame_x(frame) - x).abs(), frame, refs))
                .filter(|(d, _, _)| *d <= DIAMOND_PX + 1.0)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, frame, refs)| (frame, refs))
        };
        let hit = |pos: egui::Pos2| -> Option<Hit> {
            if !rows_rect.contains(pos) {
                return None;
            }
            let row = rows.get(((pos.y - rows_rect.top()) / ROW_HEIGHT) as usize)?;
            let layer = project.layers.get(row.layer_index())?;
            let x = pos.x - left;
            let key = |(frame, refs)| Hit::Key {
                layer: layer.id,
                refs,
                frame,
            };
            if let Row::Path(..) = row {
                return Some(diamond_at(row, x).map_or(Hit::KeyRow(layer.id), key));
            }
            if !layer.keyframes.is_empty() && EXPANDER_X.contains(&x) {
                return Some(Hit::Expander(layer.id));
            }
            let in_x = shown.x_of(layer.timing.in_);
            let out_x = shown.x_of(layer.timing.out_at(end));
            if let Some(edge) = edge_at(x, in_x, out_x, EDGE_GRAB_PX) {
                return Some(Hit::Edge(layer.id, edge));
            }
            if let Some(d) = diamond_at(row, x) {
                return Some(key(d));
            }
            (in_x..=out_x).contains(&x).then_some(Hit::Bar(layer.id))
        };
        // The keys of the diamonds inside `r`.
        let boxed = |r: egui::Rect| -> Selection {
            let mut sel = Selection::new();
            for (i, row) in rows.iter().enumerate() {
                let top = rows_rect.top() + i as f32 * ROW_HEIGHT;
                if !r
                    .y_range()
                    .intersects(egui::Rangef::new(top, top + ROW_HEIGHT))
                {
                    continue;
                }
                for (frame, refs) in row_diamonds(row, project, &expanded) {
                    if r.x_range().contains(left + frame_x(frame)) {
                        sel.extend(refs);
                    }
                }
            }
            sel
        };
        let shift = ui.input(|i| i.modifiers.shift);
        let hovered = resp.hover_pos().and_then(hit);
        let hovered_edge = match hovered {
            Some(Hit::Edge(id, edge)) => Some((id, edge)),
            _ => None,
        };
        if self.edge.is_some() || hovered_edge.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        } else if self.key_drag.is_some() || self.body.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if let Some(Hit::Key { .. } | Hit::Bar(_)) = hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        } else if let Some(Hit::Expander(_)) = hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if resp.drag_started_by(egui::PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin());
            match origin.and_then(hit) {
                Some(Hit::Edge(id, edge)) => {
                    let trim = project.layer(id).and_then(|l| match (&l.content, edge) {
                        (Content::Video(v), Edge::In) => Some((l.timing.clone(), v.source_in)),
                        _ => None,
                    });
                    self.edge = Some(EdgeDrag {
                        layer: id,
                        edge,
                        trim,
                    });
                    self.select(id, actions);
                    actions.push(StripAction::BeginGesture);
                }
                Some(Hit::Bar(id)) => {
                    if let Some(layer) = project.layer(id) {
                        self.body = Some(BodyDrag {
                            layer: id,
                            origin_x: origin.map_or(0.0, |p| p.x),
                            timing: layer.timing.clone(),
                            keys: layer.keyframes.clone().into_iter().collect(),
                            base: self.keys.clone(),
                            sent: (0, true),
                        });
                        self.select(id, actions);
                        actions.push(StripAction::BeginGesture);
                    }
                }
                Some(Hit::Key { layer, refs, frame }) => {
                    if !refs.iter().all(|r| self.keys.contains(r)) {
                        if !shift {
                            self.keys.clear();
                        }
                        self.keys.extend(refs);
                    }
                    self.select(layer, actions);
                    let originals = key_edit::by_path(&self.keys)
                        .into_keys()
                        .filter_map(|(id, path)| {
                            let keys = project.layer(id)?.keyframes.get(&path)?.clone();
                            Some(((id, path), keys))
                        })
                        .collect();
                    self.key_drag = Some(KeyDrag {
                        grabbed: frame,
                        origin_x: origin.map_or(0.0, |p| p.x),
                        originals,
                        base: self.keys.clone(),
                        delta: 0,
                    });
                    actions.push(StripAction::BeginGesture);
                }
                Some(Hit::KeyRow(id)) => {
                    let base = if shift {
                        self.keys.clone()
                    } else {
                        Selection::new()
                    };
                    if let Some(origin) = origin {
                        self.boxing = Some(BoxSelect { origin, base });
                    }
                    self.select(id, actions);
                }
                _ => self.panning = true,
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            let beat_snap = ui.input(|i| i.modifiers.command);
            let pos = resp.interact_pointer_pos();
            if let Some(EdgeDrag {
                layer: id,
                edge,
                trim,
            }) = &self.edge
            {
                let (id, edge) = (*id, *edge);
                if let (Some(layer), Some(pos)) = (project.layer(id), pos) {
                    let t = view.t_at(pos.x - left).clamp(0.0, end);
                    let tolerance = f64::from(EDGE_GRAB_PX) * view.secs_per_px;
                    let t = snap_edge(t, end, tolerance, |t| {
                        if beat_snap {
                            nearest_beat_time(t, grid)
                        } else {
                            nearest_frame_time(t, fps)
                        }
                    });
                    let timing = drag_edge(&layer.timing, edge, t, end);
                    if let (Some((t0, s0)), Content::Video(v)) = (trim, &layer.content) {
                        let (timing, source_in) = mvs_core::video::trim_in(t0, *s0, timing.in_);
                        if timing != layer.timing || source_in != v.source_in {
                            actions.push(StripAction::Trim {
                                layer: id,
                                timing,
                                source_in,
                            });
                        }
                    } else if timing != layer.timing {
                        actions.push(StripAction::Timing(id, timing));
                    }
                }
            } else if let (Some(drag), Some(pos)) = (&mut self.body, pos) {
                let t = drag.timing.in_ + f64::from(pos.x - drag.origin_x) * view.secs_per_px;
                let target = if beat_snap {
                    nearest_beat_time(t, grid)
                } else {
                    nearest_frame_time(t, fps)
                };
                let delta = body_delta(drag.timing.in_, target, fps, end);
                let with_keys = !shift;
                if (delta, with_keys) != drag.sent {
                    drag.sent = (delta, with_keys);
                    let timing = moved_timing(&drag.timing, delta, fps);
                    actions.push(StripAction::Timing(drag.layer, timing));
                    let delta = if with_keys { delta } else { 0 };
                    for (path, keys) in &drag.keys {
                        actions.push(StripAction::Keys {
                            layer: drag.layer,
                            path: path.clone(),
                            keys: Some(key_edit::all_moved(keys, project, delta)),
                        });
                    }
                    // The layer's selected keys follow, as for a key drag.
                    self.moved_selection = Some(
                        drag.base
                            .iter()
                            .map(|r| KeyRef {
                                frame: r.frame + if r.layer == drag.layer { delta } else { 0 },
                                ..r.clone()
                            })
                            .collect(),
                    );
                }
            } else if let (Some(drag), Some(pos)) = (&mut self.key_drag, pos) {
                let fps_f = f64::from(fps);
                let t = drag.grabbed as f64 / fps_f
                    + f64::from(pos.x - drag.origin_x) * view.secs_per_px;
                let target = if beat_snap {
                    (nearest_beat_time(t, grid) * fps_f).round() as i64
                } else {
                    (t * fps_f).round() as i64
                };
                let delta = target - drag.grabbed;
                if delta != drag.delta {
                    drag.delta = delta;
                    let selected = key_edit::by_path(&drag.base);
                    for ((layer, path), keys) in &drag.originals {
                        let Some(frames) = selected.get(&(*layer, path.clone())) else {
                            continue;
                        };
                        let new = key_edit::moved(keys, project, frames, delta);
                        actions.push(StripAction::Keys {
                            layer: *layer,
                            path: path.clone(),
                            keys: Some(new),
                        });
                    }
                    // The app moves the keys after this frame is drawn, so
                    // the selection follows them on the next one; until
                    // then it still names the keys where they're drawn.
                    self.moved_selection = Some(key_edit::shifted(&drag.base, delta));
                }
            } else if let (Some(b), Some(pos)) = (&self.boxing, pos) {
                let mut sel = boxed(egui::Rect::from_two_pos(b.origin, pos));
                sel.extend(b.base.iter().cloned());
                self.keys = sel;
            } else if self.panning {
                *view = view.pan(resp.drag_delta().x, end, width, fps);
            }
        }
        if resp.drag_stopped() {
            let edge = self.edge.take().is_some();
            let body = self.body.take().is_some();
            if edge || body || self.key_drag.take().is_some() {
                actions.push(StripAction::EndGesture);
            }
            self.boxing = None;
            self.panning = false;
        }
        if resp.clicked() {
            match resp.interact_pointer_pos().and_then(hit) {
                Some(Hit::Expander(id)) => {
                    if !self.expanded.remove(&id) {
                        self.expanded.insert(id);
                    }
                }
                Some(Hit::Key { layer, refs, .. }) => {
                    if !shift {
                        self.keys.clear();
                    }
                    self.keys.extend(refs);
                    self.select(layer, actions);
                }
                Some(Hit::Edge(id, _) | Hit::Bar(id) | Hit::KeyRow(id)) => {
                    if !shift {
                        self.keys.clear();
                    }
                    self.select(id, actions);
                }
                None => {
                    if !shift {
                        self.keys.clear();
                    }
                }
            }
        }
        if resp.double_clicked()
            && let Some(Hit::Key { frame, .. }) = resp.interact_pointer_pos().and_then(hit)
        {
            actions.push(StripAction::Seek(frame.max(0) as u64));
        }
        // Right-click: a key outside the selection becomes the selection,
        // then the ease menu acts on it.
        if resp.secondary_clicked()
            && let Some(Hit::Key { layer, refs, .. }) = resp.interact_pointer_pos().and_then(hit)
            && !refs.iter().all(|r| self.keys.contains(r))
        {
            self.keys = refs.into_iter().collect();
            self.select(layer, actions);
        }
        if let Some(eases) = self.eases(project) {
            resp.context_menu(|ui| self.ease_menu(ui, project, &eases, actions));
        }
        hovered_edge
    }

    /// The selected keys' eases, without bools, which hold: `None` when
    /// only bools are selected.
    fn eases(&self, project: &Project) -> Option<Vec<Ease>> {
        let eases: Vec<Ease> = self
            .keys
            .iter()
            .filter_map(|r| {
                let keys = project.layer(r.layer)?.keyframes.get(&r.path)?;
                keys.iter()
                    .rfind(|k| key_frame(project, k.beat) == r.frame)
                    .filter(|k| !matches!(k.value, KeyValue::Bool(_)))
                    .map(|k| k.ease)
            })
            .collect();
        (!eases.is_empty()).then_some(eases)
    }

    /// The right-click menu: an ease for the selected keys. The current one
    /// is checked when they share it.
    fn ease_menu(
        &self,
        ui: &mut egui::Ui,
        project: &Project,
        eases: &[Ease],
        actions: &mut Vec<StripAction>,
    ) {
        let shared = eases.iter().all(|e| *e == eases[0]).then_some(eases[0]);
        let label = if self.keys.len() == 1 {
            "Ease to the next key"
        } else {
            "Ease of the selected keys"
        };
        ui.label(egui::RichText::new(label).weak());
        egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                for e in Ease::all() {
                    let resp = ui.selectable_label(shared == Some(e), option_label(&e.to_string()));
                    if resp.clicked() {
                        self.ease_keys(project, e, actions);
                        ui.close();
                    }
                }
            });
    }
}

/// A key diamond centered on `c`, outlined so it reads over a bar. A
/// selected one is white and a pixel larger.
fn diamond(painter: &egui::Painter, c: egui::Pos2, visuals: &egui::Visuals, selected: bool) {
    let (d, fill) = if selected {
        (DIAMOND_PX + 1.0, egui::Color32::WHITE)
    } else {
        (DIAMOND_PX, KEY_AMBER)
    };
    painter.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(c.x, c.y - d),
            egui::pos2(c.x + d, c.y),
            egui::pos2(c.x, c.y + d),
            egui::pos2(c.x - d, c.y),
        ],
        fill,
        egui::Stroke::new(1.0, visuals.extreme_bg_color),
    ));
}
