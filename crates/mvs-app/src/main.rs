//! mvs application entry point. Until the app shell lands (`preview-playback`),
//! this is a bare audio player that exercises decoding, playback, scrubbing
//! and the audio clock: `mvs [song.mp3]`, or type a path into the window.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use eframe::egui;
use mvs_audio::decode::{DecodeJob, LoadedAudio};
use mvs_audio::output::AudioOutput;

/// Frame rate used for the frame readout and scrub snippets.
const FPS: u32 = 30;

fn main() -> eframe::Result {
    let lua_ok = mvs_script::ScriptRuntime::new(0)
        .and_then(|rt| rt.load("probe", "x = 1"))
        .is_ok();
    let path = std::env::args().nth(1).unwrap_or_default();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "mvs",
        options,
        Box::new(move |_cc| {
            let mut app = App {
                lua_ok,
                path,
                ..App::default()
            };
            if !app.path.is_empty() {
                app.start_load();
            }
            Ok(Box::new(app))
        }),
    )
}

#[derive(Default)]
struct App {
    lua_ok: bool,
    path: String,
    job: Option<DecodeJob>,
    loaded: Option<LoadedAudio>,
    output: Option<AudioOutput>,
    error: Option<String>,
    /// The last frame a scrub snippet was requested for.
    scrub_frame: Option<u64>,
}

impl App {
    fn start_load(&mut self) {
        self.error = None;
        self.job = Some(DecodeJob::spawn(PathBuf::from(self.path.trim())));
    }

    fn poll_job(&mut self) {
        let Some(result) = self.job.as_ref().and_then(DecodeJob::poll) else {
            return;
        };
        self.job = None;
        match result {
            Ok(loaded) => {
                if self.output.is_none() {
                    match AudioOutput::open_default() {
                        Ok(out) => self.output = Some(out),
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
                if let Some(out) = &self.output {
                    out.load(loaded.audio.clone());
                }
                self.loaded = Some(loaded);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        let (Some(out), Some(loaded)) = (&self.output, &self.loaded) else {
            return;
        };
        let duration = loaded.audio.duration();
        let playing = out.is_playing();
        let toggle = ui.input(|i| i.key_pressed(egui::Key::Space));
        ui.horizontal(|ui| {
            if ui.button(if playing { "Pause" } else { "Play" }).clicked() || toggle {
                if playing {
                    out.pause();
                } else {
                    out.play();
                }
            }
            let t = out.clock();
            ui.monospace(format!(
                "{} / {}   frame {}",
                fmt_time(t),
                fmt_time(duration),
                mvs_core::time::frame_at(t, FPS)
            ));
        });
        ui.label(format!(
            "{} · {} Hz → {} Hz",
            out.device_name(),
            loaded.audio.sample_rate,
            out.device_rate()
        ));

        // Waveform with the playhead. Click or drag to seek; dragging scrubs.
        let size = egui::vec2(ui.available_width(), 120.0);
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
        let color = ui.visuals().widgets.inactive.fg_stroke.color;
        let width = rect.width().max(1.0);
        let mid = rect.center().y;
        let half = rect.height() / 2.0;
        for px in 0..width as usize {
            let t0 = duration * px as f64 / f64::from(width);
            let t1 = duration * (px + 1) as f64 / f64::from(width);
            if let Some((lo, hi)) = loaded.peaks.range(t0, t1) {
                let x = rect.left() + px as f32 + 0.5;
                painter.line_segment(
                    [
                        egui::pos2(x, mid - hi * half),
                        egui::pos2(x, mid - lo * half),
                    ],
                    egui::Stroke::new(1.0, color),
                );
            }
        }
        let to_time =
            |x: f32| (f64::from((x - rect.left()) / width) * duration).clamp(0.0, duration);
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = to_time(pos.x);
            if resp.dragged() {
                let frame = mvs_core::time::frame_at(t, FPS);
                if self.scrub_frame != Some(frame) {
                    self.scrub_frame = Some(frame);
                    out.scrub(t);
                }
            } else if resp.clicked() {
                out.seek(t);
            }
        }
        if resp.drag_stopped() {
            self.scrub_frame = None;
        }
        let x = rect.left() + (out.clock() / duration.max(1e-9)) as f32 * width;
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            egui::Stroke::new(2.0, ui.visuals().selection.bg_fill),
        );
        if out.is_playing() || self.scrub_frame.is_some() {
            ui.ctx().request_repaint();
        }
    }
}

fn fmt_time(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!("{:02}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_job();
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("mvs — music visualizer studio");
            ui.label(format!(
                "LuaJIT runtime: {}",
                if self.lua_ok { "ok" } else { "FAILED" }
            ));
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Audio file:");
                let edit = ui.text_edit_singleline(&mut self.path);
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Load").clicked() || enter {
                    self.start_load();
                }
            });
            if let Some(job) = &self.job {
                ui.add(egui::ProgressBar::new(job.progress()).text("Decoding…"));
                ui.ctx().request_repaint();
            }
            if let Some(e) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            self.transport(ui);
        });
    }
}
