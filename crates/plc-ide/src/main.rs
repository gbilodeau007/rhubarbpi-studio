//! RhubarbPi Studio: a ladder/ST programming environment for Raspberry Pi and Pi Pico PLCs.

// No console window behind the IDE on Windows
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod complete;
mod device;
mod online;
mod profinet;
mod trend;
mod dialogs;
mod editors;
mod firmware;
mod gsd_export;
mod help;
mod history;
mod library;
#[cfg(target_os = "macos")]
mod macos;
mod open_files;
mod recent;
mod sim;
#[cfg(not(target_os = "macos"))]
mod single_instance;
mod sim_csv;
mod sim_modbus;
mod sim_opcua;
mod sim_web;
mod style;
mod tree;
mod widgets;

use std::path::PathBuf;

fn main() -> eframe::Result {
    // Old macOS versions pass a -psn_ process serial number to apps started from Finder
    let path = std::env::args_os().skip(1).find(|a| !a.to_string_lossy().starts_with("-psn_")).map(PathBuf::from);
    // A file opened while the IDE is running goes to its window
    #[cfg(not(target_os = "macos"))]
    if let Some(p) = &path
        && single_instance::send_to_running(p)
    {
        return Ok(());
    }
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
    let creator: eframe::AppCreator<'_> = Box::new(move |cc| {
        add_windows_symbol_fonts(&cc.egui_ctx);
        let app = app::App::new(cc, path);
        #[cfg(not(target_os = "macos"))]
        single_instance::listen();
        Ok(Box::new(app))
    });
    let result = run("RhubarbPi Studio", options, creator);
    #[cfg(not(target_os = "macos"))]
    single_instance::stop();
    if let Err(e) = &result {
        // A window can be opened only once per process, so a second try is a new process
        if let Some(code) = retry_with_opengl() {
            // The retry reports its own errors
            std::process::exit(code);
        }
        // Without a console on Windows, an error would go unseen
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("RhubarbPi Studio")
            .set_description(format!("RhubarbPi Studio could not start its graphics:\n\n{e}"))
            .show();
    }
    result
}

#[cfg(not(target_os = "macos"))]
fn run(name: &str, options: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    eframe::run_native(name, options, creator)
}

/// On macOS the IDE makes the event loop itself, so it can add the handler for
/// files opened from Finder before the app finishes launching.
#[cfg(target_os = "macos")]
fn run(name: &str, options: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event().build()?;
    macos::handle_open_files();
    let mut app = eframe::create_native(name, options, creator, &event_loop);
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// The icons in menus, the toolbar and the project tree (📁 ⚙ ▶ ...) are not in
/// egui's own fonts. Elsewhere the system font fallback finds them; on Windows the
/// fonts that have them are loaded directly, which doesn't depend on DirectWrite's
/// fallback (missing on some systems, Wine among them).
fn add_windows_symbol_fonts(ctx: &egui::Context) {
    if !cfg!(windows) {
        return;
    }
    let fonts = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    // Segoe UI Symbol first: its arrows and shapes match the text better than emoji do
    for (name, file) in [("Segoe UI Symbol", "seguisym.ttf"), ("Segoe UI Emoji", "seguiemj.ttf")] {
        let Ok(bytes) = std::fs::read(fonts.join(file)) else { continue };
        let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
            .into_iter()
            .map(|family| egui::epaint::text::InsertFontFamily { family, priority: egui::epaint::text::FontPriority::Lowest })
            .collect();
        ctx.add_font(egui::epaint::text::FontInsert::new(name, egui::FontData::from_owned(bytes), families));
    }
}

/// Windows normally draws with Direct3D 12, which some virtual machines, remote
/// desktops and old graphics drivers can't provide. Starts the IDE again with
/// OpenGL, and gives its exit code once it ends; None if it could not be started.
fn retry_with_opengl() -> Option<i32> {
    if !cfg!(windows) || std::env::var_os("WGPU_BACKEND").is_some() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let status = std::process::Command::new(exe).args(std::env::args_os().skip(1)).env("WGPU_BACKEND", "gl").status().ok()?;
    Some(status.code().unwrap_or(1))
}
