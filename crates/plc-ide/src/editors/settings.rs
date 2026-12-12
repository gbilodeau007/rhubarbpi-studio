//! Project properties.

use super::EditCtx;
use crate::widgets::{diag_list, editor_header};
use egui::{RichText, TextEdit};
use plc_core::io::Device;
use plc_core::{BlockType, Project};

pub fn show(ui: &mut egui::Ui, p: &mut Project, ctx: &mut EditCtx) {
    editor_header(ui, "Project properties", "");
    ui.separator();
    diag_list(ui, ctx.diags);
    egui::Grid::new("settings").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Name:");
        ui.add(TextEdit::singleline(&mut p.name).desired_width(300.0));
        ui.end_row();
        ui.label("Comment:");
        ui.add(TextEdit::multiline(&mut p.comment).desired_rows(3).desired_width(400.0));
        ui.end_row();
        ui.label("Target device:");
        let before = p.device;
        egui::ComboBox::from_id_salt("set_dev").selected_text(p.device.label()).show_ui(ui, |ui| {
            for d in Device::ALL {
                ui.selectable_value(&mut p.device, d, d.label());
            }
        });
        if before != p.device {
            ctx.discrete = true;
        }
        ui.end_row();
    });
    ui.add_space(12.0);
    ui.strong("Contents");
    let count = |t: BlockType| p.blocks.iter().filter(|b| b.block_type() == t).count();
    ui.label(format!(
        "{} OB · {} FB · {} FC · {} DB · {} data types · {} tags · {} I/O channels",
        count(BlockType::Ob),
        count(BlockType::Fb),
        count(BlockType::Fc),
        count(BlockType::Db),
        p.udts.len(),
        p.tags.len(),
        p.io.len()
    ));
    ui.label(RichText::new(format!("File format version {}", p.format_version)).weak());
}
