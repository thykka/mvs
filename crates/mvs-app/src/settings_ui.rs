//! The Settings window: the ffmpeg path, which export and video layers
//! use. The other settings are kept as they're used (panel sizes, loop
//! scrub) and have no field here.

use std::path::{Path, PathBuf};

use eframe::egui;
use mvs_export::ffmpeg::Detected;

use crate::settings::Settings;

/// What the window asks the app to do.
pub enum SettingsAction {
    /// Pick the ffmpeg executable with the file dialog.
    BrowseFfmpeg,
    /// Use this ffmpeg; `None`: the one on PATH.
    SetFfmpeg(Option<PathBuf>),
}

#[derive(Default)]
pub struct SettingsWindow {
    pub open: bool,
    /// The ffmpeg field's text while it's edited.
    field: String,
}

/// A typed path: blank means PATH.
fn parse_path(text: &str) -> Option<PathBuf> {
    let t = text.trim().trim_matches('"');
    (!t.is_empty()).then(|| PathBuf::from(t))
}

fn path_text(path: Option<&Path>) -> String {
    path.map(|p| p.display().to_string()).unwrap_or_default()
}

impl SettingsWindow {
    /// `detected`: what looking for the current ffmpeg found, `None` while
    /// it runs.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        settings: &Settings,
        detected: Option<&Result<Detected, String>>,
    ) -> Vec<SettingsAction> {
        let mut actions = Vec::new();
        let mut open = self.open;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.heading("ffmpeg");
                ui.label("Export and video layers run it. ffprobe is looked for next to it.");
                ui.horizontal(|ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.field)
                            .hint_text("ffmpeg on PATH")
                            .desired_width(320.0),
                    );
                    if !field.has_focus() {
                        let current = path_text(settings.ffmpeg.as_deref());
                        if field.lost_focus() && parse_path(&self.field) != settings.ffmpeg {
                            actions.push(SettingsAction::SetFfmpeg(parse_path(&self.field)));
                        } else {
                            self.field = current;
                        }
                    }
                    if ui.button("Browse…").clicked() {
                        actions.push(SettingsAction::BrowseFfmpeg);
                    }
                    if ui
                        .add_enabled(settings.ffmpeg.is_some(), egui::Button::new("Use PATH"))
                        .on_hover_text("Run the ffmpeg found on PATH")
                        .clicked()
                    {
                        actions.push(SettingsAction::SetFfmpeg(None));
                    }
                });
                match detected {
                    None => {
                        ui.label("Looking for ffmpeg…");
                    }
                    Some(Ok(d)) => {
                        let nvenc = if d.nvenc {
                            "NVENC available"
                        } else {
                            "no NVENC, export uses x264"
                        };
                        ui.label(format!("Found {} ({nvenc}).", d.path.display()));
                    }
                    Some(Err(e)) => {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            format!("Not found: {e}. Install it with `winget install ffmpeg`, or set its path here."),
                        );
                    }
                }
            });
        self.open = open;
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_or_quoted_path() {
        assert_eq!(parse_path("  "), None, "blank means PATH");
        assert_eq!(
            parse_path(r#""C:\Program Files\ffmpeg\bin\ffmpeg.exe""#),
            Some(PathBuf::from(r"C:\Program Files\ffmpeg\bin\ffmpeg.exe")),
            "quotes from Explorer's Copy as path are dropped"
        );
    }
}
