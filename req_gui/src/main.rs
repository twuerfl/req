//! `req-gui [DIR]` — open the req project in DIR (default: the current
//! directory if it is a req project, otherwise the last opened project) in
//! a window; *Open project…* chooses another one (HLR-0018).

// A window application: no console window on Windows (release builds; debug
// builds keep it for diagnostics).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use req_gui::ReqGuiApp;
use std::path::PathBuf;

fn main() -> eframe::Result {
    // The folder from the command line; otherwise the current directory if
    // it is a req project; otherwise the GUI opens the last project or a
    // start page with "Open project…" (LLR-0054).
    let base = std::env::args_os().nth(1).map(PathBuf::from).or_else(|| {
        std::env::current_dir()
            .ok()
            .filter(|d| req_engine::config::is_initialized(d))
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("req")
            .with_inner_size([1200.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "req-gui",
        options,
        Box::new(move |cc| {
            Ok(Box::new(ReqGuiApp::start(
                base.as_deref(),
                Some(cc.egui_ctx.clone()),
                req_gui::colours::Colours::default_path(),
            )))
        }),
    )
}
