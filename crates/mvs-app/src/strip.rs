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
//!   set the timing, snapped to frames, or to beats with Ctrl.
//!
//! The math is in [`crate::timeline`]; this file only draws and turns input
//! into [`StripAction`]s.

use eframe::egui;
use mvs_audio::peaks::PeakOverview;
use mvs_core::project::{LayerId, Project};
use mvs_core::time::{Timing, frame_at, frame_time};

use crate::position::drag_time;
use crate::time_field::Grid;
use crate::timeline::{
    Edge, LineKind, View, drag_edge, edge_at, grid_lines, nearest_beat_time, nearest_frame_time,
    snap_edge,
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
    /// An in/out drag starts or ends: one undo step in between.
    BeginEdge,
    EndEdge,
    Timing(LayerId, Timing),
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
    edge: Option<(LayerId, Edge)>,
    panning: bool,
    last_playhead: Option<f64>,
}

impl Strip {
    /// Whether the playhead is held, so the app keeps repainting.
    pub fn is_scrubbing(&self) -> bool {
        self.scrub.is_some()
    }

    pub fn show(&mut self, ui: &mut egui::Ui, cx: &StripContext) -> Vec<StripAction> {
        let mut actions = Vec::new();
        let project = cx.project;
        let fps = project.output.fps.max(1);
        let end = cx.end.max(0.0);
        let width = ui.available_width().max(1.0);
        // TODO(timeline): scroll the rows vertically once there are many.
        let rows = project.layers.len();
        let size = egui::vec2(width, WAVE_HEIGHT + rows as f32 * ROW_HEIGHT);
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
        let hovered_edge = self.row_input(ui, &row_resp, rows_rect, &mut view, cx, &mut actions);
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

        // Layer rows, topmost layer first like the layer list.
        let font = egui::FontId::proportional(10.0);
        for (row, layer) in project.layers.iter().rev().enumerate() {
            let top = rows_rect.top() + row as f32 * ROW_HEIGHT;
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
            painter.with_clip_rect(bar.intersect(rect)).text(
                egui::pos2(bar.left().max(left) + 4.0, bar.center().y),
                egui::Align2::LEFT_CENTER,
                &layer.name,
                font.clone(),
                text_color,
            );
            let grabbed = self.edge.or(hovered_edge).filter(|(id, _)| *id == layer.id);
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

    /// Selection, edge drags and panning on the layer rows. Returns the edge
    /// under the pointer, for highlighting.
    fn row_input(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        rows_rect: egui::Rect,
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
        // The layer under `pos`, and its edge if one is close enough.
        let hit = |pos: egui::Pos2| -> Option<(LayerId, Option<Edge>)> {
            if !rows_rect.contains(pos) {
                return None;
            }
            let row = ((pos.y - rows_rect.top()) / ROW_HEIGHT) as usize;
            let index = project.layers.len().checked_sub(row + 1)?;
            let layer = &project.layers[index];
            let x = pos.x - left;
            let in_x = shown.x_of(layer.timing.in_);
            let out_x = shown.x_of(layer.timing.out_at(end));
            match edge_at(x, in_x, out_x, EDGE_GRAB_PX) {
                Some(edge) => Some((layer.id, Some(edge))),
                None if (in_x..=out_x).contains(&x) => Some((layer.id, None)),
                None => None,
            }
        };
        let hovered = resp
            .hover_pos()
            .and_then(hit)
            .and_then(|(id, edge)| Some((id, edge?)));
        if self.edge.is_some() || hovered.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }

        if resp.drag_started_by(egui::PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin());
            match origin.and_then(hit) {
                Some((id, Some(edge))) => {
                    self.edge = Some((id, edge));
                    actions.push(StripAction::Select(id));
                    actions.push(StripAction::BeginEdge);
                }
                _ => self.panning = true,
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some((id, edge)) = self.edge {
                let beat_snap = ui.input(|i| i.modifiers.command);
                if let (Some(layer), Some(pos)) = (project.layer(id), resp.interact_pointer_pos()) {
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
                    if timing != layer.timing {
                        actions.push(StripAction::Timing(id, timing));
                    }
                }
            } else if self.panning {
                *view = view.pan(resp.drag_delta().x, end, width, fps);
            }
        }
        if resp.drag_stopped() {
            if self.edge.take().is_some() {
                actions.push(StripAction::EndEdge);
            }
            self.panning = false;
        }
        if resp.clicked()
            && let Some((id, _)) = resp.interact_pointer_pos().and_then(hit)
        {
            actions.push(StripAction::Select(id));
        }
        hovered
    }
}
