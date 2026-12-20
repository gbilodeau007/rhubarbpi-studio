//! A log of frames and events, shown as a list that follows new lines.

use std::collections::VecDeque;

use egui::{Color32, RichText};

const MAX_LINES: usize = 5000;

#[derive(Clone, Copy, PartialEq)]
pub enum Dir {
    Tx,
    Rx,
    Info,
    Error,
}

struct Line {
    time: String,
    dir: Dir,
    hex: String,
    note: String,
}

pub struct Log {
    lines: VecDeque<Line>,
    paused: bool,
    show_hex: bool,
    errors_only: bool,
    saved: Option<Result<String, String>>,
    /// Whether it shows frames (and so offers Pause and Bytes).
    frames: bool,
}

fn now() -> String {
    chrono::Local::now().format("%H:%M:%S%.3f").to_string()
}

impl Log {
    pub fn new(frames: bool) -> Self {
        Log { lines: VecDeque::new(), paused: false, show_hex: true, errors_only: false, saved: None, frames }
    }

    fn push(&mut self, dir: Dir, hex: String, note: String) {
        if self.paused && matches!(dir, Dir::Tx | Dir::Rx) {
            return;
        }
        if self.lines.len() >= MAX_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(Line { time: now(), dir, hex, note });
    }

    /// A frame sent or received, with what it means.
    pub fn frame(&mut self, dir: Dir, bytes: &[u8], note: String, ms: Option<f64>) {
        let note = match ms {
            Some(ms) => format!("{note}  ({ms:.1} ms)"),
            None => note,
        };
        self.push(dir, crate::mbproto::hex(bytes), note);
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.push(Dir::Info, String::new(), text.into());
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.push(Dir::Error, String::new(), text.into());
    }

    #[cfg(test)]
    pub fn lines_len(&self) -> usize {
        self.lines.len()
    }

    fn text(&self) -> String {
        let mut s = String::new();
        for l in &self.lines {
            let d = match l.dir {
                Dir::Tx => "TX",
                Dir::Rx => "RX",
                Dir::Info => "--",
                Dir::Error => "!!",
            };
            if l.hex.is_empty() {
                s.push_str(&format!("{} {d} {}\n", l.time, l.note));
            } else {
                s.push_str(&format!("{} {d} {}  | {}\n", l.time, l.hex, l.note));
            }
        }
        s
    }

    /// Pause, filters, clear, copy and save; laid out right to left.
    pub fn buttons(&mut self, ui: &mut egui::Ui, file_name: &str) {
        if ui.small_button("💾 Save…").on_hover_text("Save the log as a text file").clicked()
            && let Some(path) = rfd::FileDialog::new().set_file_name(file_name).add_filter("Text", &["txt", "log"]).save_file()
        {
            self.saved = Some(match std::fs::write(&path, self.text()) {
                Ok(()) => Ok(format!("saved {}", path.display())),
                Err(e) => Err(format!("cannot save {}: {e}", path.display())),
            });
        }
        if ui.small_button("📋 Copy").clicked() {
            ui.ctx().copy_text(self.text());
        }
        if ui.small_button("Clear").clicked() {
            self.lines.clear();
            self.saved = None;
        }
        ui.checkbox(&mut self.errors_only, "Errors only");
        if !self.frames {
            return;
        }
        ui.checkbox(&mut self.show_hex, "Bytes");
        let label = if self.paused { "▶ Resume" } else { "⏸ Pause" };
        ui.toggle_value(&mut self.paused, label).on_hover_text("Stop adding frames (events are still added)");
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        if let Some(r) = &self.saved {
            match r {
                Ok(m) => ui.label(RichText::new(m).weak()),
                Err(m) => ui.label(RichText::new(m).color(Color32::from_rgb(210, 80, 60))),
            };
        }
        let shown: Vec<&Line> = self
            .lines
            .iter()
            .filter(|l| !self.errors_only || l.dir == Dir::Error || l.note.contains("exception"))
            .collect();
        let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
        let weak = ui.visuals().weak_text_color();
        egui::ScrollArea::both().auto_shrink([false, false]).stick_to_bottom(true).show_rows(ui, row_h, shown.len(), |ui, range| {
            for l in &shown[range] {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&l.time).monospace().color(weak));
                    let (d, c) = match l.dir {
                        Dir::Tx => ("TX ▶", Color32::from_rgb(80, 140, 220)),
                        Dir::Rx => ("RX ◀", Color32::from_rgb(60, 170, 80)),
                        Dir::Info => ("  ℹ ", weak),
                        Dir::Error => ("  ✖ ", Color32::from_rgb(210, 80, 60)),
                    };
                    ui.label(RichText::new(d).monospace().color(c));
                    if self.show_hex && !l.hex.is_empty() {
                        ui.label(RichText::new(&l.hex).monospace());
                    }
                    let col = if l.dir == Dir::Error || l.note.contains("exception") { Color32::from_rgb(210, 80, 60) } else { ui.visuals().text_color() };
                    ui.label(RichText::new(&l.note).monospace().color(col));
                });
            }
        });
    }
}
