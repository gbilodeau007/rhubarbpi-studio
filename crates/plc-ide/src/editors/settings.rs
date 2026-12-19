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
        ui.label("Time zone:");
        ui.horizontal(|ui| {
            ui.label("UTC");
            let mut hours = p.clock.utc_offset_min as f64 / 60.0;
            let sign = if hours >= 0.0 { "+" } else { "" };
            let r = ui.add(egui::DragValue::new(&mut hours).range(-12.0..=14.0).speed(0.25).fixed_decimals(2).prefix(sign).suffix(" h"));
            if r.changed() {
                // Whole quarter hours, as all time zones are.
                p.clock.utc_offset_min = ((hours * 4.0).round() * 15.0) as i32;
            }
            r.on_hover_text("Standard (winter) time minus UTC: −5 for New York, +1 for Paris, +5.5 for India");
            let before = p.clock.dst;
            egui::ComboBox::from_id_salt("set_dst").selected_text(p.clock.dst.label()).show_ui(ui, |ui| {
                for d in plc_core::DstRule::ALL {
                    ui.selectable_value(&mut p.clock.dst, d, d.label());
                }
            });
            if before != p.clock.dst {
                ctx.discrete = true;
            }
        });
        ui.end_row();
    });
    ui.add(
        egui::Label::new(
            RichText::new(
                "The time zone is for the date and time system tags (\"_TOD\", \"_Date\", \"_Weekday\", \"_Time_Valid\"). \
                 A Pico W gets the time from the network (NTP) once on Wi-Fi; a Pico without Wi-Fi gets it from this computer when the IDE connects (until it is switched off); \
                 a Raspberry Pi uses its system clock; the simulation uses this computer's clock.",
            )
            .weak()
            .small(),
        )
        .wrap(),
    );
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
