//! RhubarbPi CommTest: a standalone Modbus TCP, OPC UA and Profinet client for testing and
//! debugging devices (PLCs, drives, meters, gateways) without RhubarbPi Studio.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod log;
mod mbproto;
mod modbus;
mod netscan;
mod opcua;
mod profinet;
mod rawlink;
mod scantab;
mod values;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const NAME: &str = "RhubarbPi CommTest";

/// Where the settings and the OPC UA client certificate are kept.
pub fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rhubarbpi-commtest"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
enum Tab {
    #[default]
    Modbus,
    OpcUa,
    Profinet,
    Scan,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
struct Settings {
    tab: Tab,
    modbus: modbus::Settings,
    opcua: opcua::Settings,
    profinet: profinet::Settings,
    scan: scantab::Settings,
}

fn settings_file() -> Option<PathBuf> {
    config_dir().map(|d| d.join("settings.json"))
}

fn load_settings() -> Settings {
    settings_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

struct App {
    tab: Tab,
    modbus: modbus::ModbusTab,
    opcua: opcua::OpcUaTab,
    profinet: profinet::ProfinetTab,
    scan: scantab::ScanTab,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let s = load_settings();
        App {
            tab: s.tab,
            modbus: modbus::ModbusTab::new(&cc.egui_ctx, s.modbus),
            opcua: opcua::OpcUaTab::new(&cc.egui_ctx, s.opcua),
            profinet: profinet::ProfinetTab::new(&cc.egui_ctx, s.profinet),
            scan: scantab::ScanTab::new(s.scan),
        }
    }

    fn save(&self) {
        let s = Settings { tab: self.tab, modbus: self.modbus.settings(), opcua: self.opcua.settings(), profinet: self.profinet.settings(), scan: self.scan.settings() };
        if let (Some(file), Ok(text)) = (settings_file(), serde_json::to_string_pretty(&s)) {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(file, text);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save();
        // Releases the connection, so the device does not wait for its watchdog.
        self.profinet.go_offline();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading(NAME);
                ui.add_space(16.0);
                ui.selectable_value(&mut self.tab, Tab::Modbus, RichText::new("Modbus TCP").size(15.0));
                ui.selectable_value(&mut self.tab, Tab::OpcUa, RichText::new("OPC UA").size(15.0));
                ui.selectable_value(&mut self.tab, Tab::Profinet, RichText::new("Profinet").size(15.0));
                ui.selectable_value(&mut self.tab, Tab::Scan, RichText::new("Network scan").size(15.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).weak());
                    egui::widgets::global_theme_preference_buttons(ui);
                });
            });
            ui.add_space(2.0);
        });
        // The other tabs keep running: a hidden Modbus tab still polls.
        match self.tab {
            Tab::Modbus => {
                self.modbus.ui(ui);
            }
            Tab::OpcUa => {
                self.opcua.ui(ui);
            }
            Tab::Profinet => {
                self.profinet.ui(ui);
            }
            Tab::Scan => {
                self.scan.ui(ui);
            }
        }
    }
}

use egui::RichText;

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(NAME)
        .with_app_id("rhubarbpi-commtest")
        .with_inner_size([1300.0, 850.0])
        .with_min_inner_size([900.0, 560.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../../packaging/linux/icons/128.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let result = eframe::run_native(
        NAME,
        options,
        Box::new(|cc| {
            add_windows_symbol_fonts(&cc.egui_ctx);
            Ok(Box::new(App::new(cc)))
        }),
    );
    if let Err(e) = &result {
        if let Some(code) = retry_with_opengl() {
            std::process::exit(code);
        }
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title(NAME).set_description(format!("{NAME} could not start its graphics:\n\n{e}")).show();
    }
    result
}

/// egui's fonts lack some symbols the UI uses; Windows has them in Segoe UI Symbol/Emoji.
fn add_windows_symbol_fonts(ctx: &egui::Context) {
    if !cfg!(windows) {
        return;
    }
    let fonts = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    for (name, file) in [("Segoe UI Symbol", "seguisym.ttf"), ("Segoe UI Emoji", "seguiemj.ttf")] {
        let Ok(bytes) = std::fs::read(fonts.join(file)) else { continue };
        let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
            .into_iter()
            .map(|family| egui::epaint::text::InsertFontFamily { family, priority: egui::epaint::text::FontPriority::Lowest })
            .collect();
        ctx.add_font(egui::epaint::text::FontInsert::new(name, egui::FontData::from_owned(bytes), families));
    }
}

/// On Windows, start again with OpenGL when the default graphics (DX12) fail.
fn retry_with_opengl() -> Option<i32> {
    if !cfg!(windows) || std::env::var_os("WGPU_BACKEND").is_some() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let status = std::process::Command::new(exe).args(std::env::args_os().skip(1)).env("WGPU_BACKEND", "gl").status().ok()?;
    Some(status.code().unwrap_or(1))
}
