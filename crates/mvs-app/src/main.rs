//! mvs application entry point: `mvs [project.mvs.json | song.mp3]`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    // Links and starts LuaJIT once, so a broken vendored build shows at startup.
    if let Err(e) = mvs_script::ScriptRuntime::new(0).and_then(|rt| rt.load("probe", "x = 1")) {
        eprintln!("LuaJIT runtime failed: {e}");
    }
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("mvs")
            .with_inner_size([1280.0, 860.0]),
        ..Default::default()
    };
    eframe::run_native(
        "mvs",
        options,
        Box::new(move |cc| Ok(Box::new(mvs_app::app::App::new(cc, path)))),
    )
}
