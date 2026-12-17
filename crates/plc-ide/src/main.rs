//! RhubarbPi Studio: a ladder/ST programming environment for Raspberry Pi and Pi Pico PLCs.

mod app;
mod device;
mod online;
mod trend;
mod dialogs;
mod editors;
mod history;
mod library;
mod sim;
mod sim_web;
mod style;
mod tree;
mod widgets;

use std::path::PathBuf;

fn main() -> eframe::Result {
    let path = std::env::args_os().nth(1).map(PathBuf::from);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("RhubarbPi Studio")
        // Matches the installed .desktop file, so Wayland docks show its icon
        .with_app_id("rhubarbpi-studio")
        .with_inner_size([1400.0, 900.0])
        .with_min_inner_size([800.0, 500.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../../packaging/linux/icons/128.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native("RhubarbPi Studio", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, path)))))
}
