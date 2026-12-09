//! `req-gui [DIR]` — open the req project in DIR (default: the current
//! directory) in a window (HLR-0018).

// A window application: no console window on Windows (release builds; debug
// builds keep it for diagnostics).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use req_gui::ReqGuiApp;
use std::path::PathBuf;

fn main() -> eframe::Result {
    let base = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("req")
            .with_inner_size([1200.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "req-gui",
        options,
        Box::new(move |cc| Ok(Box::new(ReqGuiApp::new(&base, Some(cc.egui_ctx.clone()))))),
    )
}
