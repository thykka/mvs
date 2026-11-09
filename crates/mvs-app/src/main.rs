//! mvs application entry point. For now it's a placeholder window that proves
//! the egui + wgpu + LuaJIT stack builds and runs on every target.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

fn main() -> eframe::Result {
    let lua_ok = mvs_script::ScriptRuntime::new(0)
        .and_then(|rt| rt.load("probe", "x = 1"))
        .is_ok();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "mvs",
        options,
        Box::new(move |_cc| Ok(Box::new(App { lua_ok }))),
    )
}

struct App {
    lua_ok: bool,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("mvs — music visualizer studio");
            ui.label(format!(
                "LuaJIT runtime: {}",
                if self.lua_ok { "ok" } else { "FAILED" }
            ));
        });
    }
}
