//! Reusable widgets: the declaration table used for interfaces, DBs and UDTs.

use crate::style::palette;
use egui::{RichText, TextEdit};
use plc_core::types::{is_identifier, DataType, Elementary};
use plc_core::validate::STANDARD_FBS;
use plc_core::{BlockType, Project, VarDecl};
use std::collections::HashSet;

pub struct VarTable<'a> {
    pub id: &'a str,
    pub show_retain: bool,
    pub read_only: bool,
    /// Offer FB types (multi-instances) in the type menu.
    pub allow_fb: bool,
}

/// Data types offered in the type picker. (HW_IO is only for inputs of blocks, which add it.)
pub fn type_choices(p: &Project, allow_fb: bool) -> Vec<String> {
    let mut v: Vec<String> = Elementary::ALL.iter().filter(|e| **e != Elementary::HwIo).map(|e| e.name().to_string()).collect();
    v.extend(p.udts.iter().map(|u| format!("\"{}\"", u.name)));
    if allow_fb {
        v.extend(STANDARD_FBS.iter().map(|s| s.to_string()));
        v.extend(p.blocks.iter().filter(|b| b.block_type() == BlockType::Fb).map(|b| format!("\"{}\"", b.name)));
    }
    v
}

impl VarTable<'_> {
    /// Shows the table. Returns true if rows were added, removed or moved
    /// (structural edits that should be their own undo step).
    pub fn show(&self, ui: &mut egui::Ui, vars: &mut Vec<VarDecl>, choices: &[String]) -> bool {
        let pal = palette(ui);
        let mut structural = false;
        let mut remove = None;
        let mut swap = None;
        let mut seen = HashSet::new();
        let dup: HashSet<String> = vars
            .iter()
            .map(|v| v.name.to_ascii_lowercase())
            .filter(|n| !seen.insert(n.clone()))
            .collect();
        let n = vars.len();
        egui::Grid::new(self.id).striped(true).num_columns(7).spacing([6.0, 3.0]).show(ui, |ui| {
            for h in ["Name", "Data type", "Default value", if self.show_retain { "Retain" } else { "" }, "Comment", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for (i, v) in vars.iter_mut().enumerate() {
                let bad_name = !is_identifier(&v.name) || dup.contains(&v.name.to_ascii_lowercase());
                let name_edit = TextEdit::singleline(&mut v.name).desired_width(140.0).min_size(egui::vec2(140.0, 0.0)).interactive(!self.read_only);
                let r = ui.add(if bad_name { name_edit.text_color(pal.error) } else { name_edit });
                if bad_name {
                    r.on_hover_text(if v.name.is_empty() { "Name is missing" } else { "Invalid or duplicate name" });
                }

                ui.horizontal(|ui| {
                    let ty = v.data_type.parse::<DataType>();
                    let edit = TextEdit::singleline(&mut v.data_type).desired_width(150.0).min_size(egui::vec2(150.0, 0.0)).interactive(!self.read_only);
                    let r = ui.add(if ty.is_err() { edit.text_color(pal.error) } else { edit });
                    if let Err(e) = ty {
                        r.on_hover_text(e.to_string());
                    }
                    if !self.read_only {
                        ui.menu_button("⏷", |ui| {
                            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                                for c in choices {
                                    if ui.button(c).clicked() {
                                        if v.initial.is_empty() || v.initial == default_of(&v.data_type) {
                                            v.initial = default_of(c);
                                        }
                                        v.data_type = c.clone();
                                        ui.close();
                                    }
                                }
                                ui.separator();
                                if ui.button("Array[0..9] of …").clicked() {
                                    v.data_type = format!("Array[0..9] of {}", if v.data_type.is_empty() { "Int" } else { &v.data_type });
                                    ui.close();
                                }
                            });
                        });
                    }
                });

                ui.add(TextEdit::singleline(&mut v.initial).desired_width(90.0).min_size(egui::vec2(90.0, 0.0)).hint_text(default_of(&v.data_type)).interactive(!self.read_only));
                if self.show_retain {
                    ui.add_enabled(!self.read_only, egui::Checkbox::without_text(&mut v.retain));
                } else {
                    ui.label("");
                }
                ui.add(TextEdit::singleline(&mut v.comment).desired_width(220.0).min_size(egui::vec2(220.0, 0.0)).interactive(!self.read_only));
                if self.read_only {
                    ui.label("");
                } else {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).on_hover_text("Move up").clicked() {
                            swap = Some((i, i - 1));
                        }
                        if ui.add_enabled(i + 1 < n, egui::Button::new("⏷").small()).on_hover_text("Move down").clicked() {
                            swap = Some((i, i + 1));
                        }
                        if ui.small_button("🗑").on_hover_text("Delete").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            vars.remove(i);
            structural = true;
        }
        if let Some((a, b)) = swap {
            vars.swap(a, b);
            structural = true;
        }
        if !self.read_only && ui.small_button("➕ Add").clicked() {
            let ty = vars.last().map_or("Bool".to_string(), |v| v.data_type.clone());
            let name = (1..).map(|i| format!("var{i}")).find(|n| !vars.iter().any(|v| v.name.eq_ignore_ascii_case(n))).unwrap();
            vars.push(VarDecl::new(&name, &ty));
            structural = true;
        }
        structural
    }
}

fn default_of(ty: &str) -> String {
    ty.parse::<DataType>().map(|t| t.default_value()).unwrap_or_default()
}

/// A small heading with a weak subtitle, used at the top of editors.
pub fn editor_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.horizontal(|ui| {
        ui.heading(title);
        if !subtitle.is_empty() {
            ui.label(RichText::new(subtitle).weak());
        }
    });
}

/// Lists diagnostics inline, under an editor.
///
/// Drawn in a scope of its own, so the widgets after it keep their ids while the list
/// grows or shrinks: otherwise fixing an error by typing would move the focus out of
/// the field being typed in.
pub fn diag_list(ui: &mut egui::Ui, diags: &[plc_core::validate::Diagnostic]) {
    let pal = palette(ui);
    ui.push_id("diag_list", |ui| {
        for d in diags {
            let (icon, color) = match d.severity {
                plc_core::validate::Severity::Error => ("⛔", pal.error),
                plc_core::validate::Severity::Warning => ("⚠", pal.warning),
            };
            let text = if d.detail.is_empty() { d.message.clone() } else { format!("{}: {}", d.detail, d.message) };
            ui.label(RichText::new(format!("{icon} {text}")).color(color));
        }
    });
}
