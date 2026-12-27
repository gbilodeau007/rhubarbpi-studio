//! PLC tag table and PLC data type (UDT) editors.

use super::EditCtx;
use crate::style::palette;
use crate::widgets::{diag_list, editor_header, type_choices, VarTable};
use egui::{RichText, TextEdit};
use plc_core::address::{Address, Area};
use plc_core::types::{is_identifier, Elementary};
use plc_core::{Id, Project, Tag};

pub fn udt(ui: &mut egui::Ui, p: &mut Project, id: Id, ctx: &mut EditCtx) {
    let choices = type_choices(p, false);
    let mut create = false;
    let Some(u) = p.udt_mut(id) else { return };
    ui.horizontal(|ui| {
        editor_header(ui, &u.name, "PLC data type");
        if ui.small_button("Rename…").clicked() {
            ctx.dialog = Some(crate::dialogs::Dialog::Rename { tab: crate::app::Tab::Udt(id), old: u.name.clone(), name: u.name.clone() });
        }
        create = ui.small_button("Create DB").on_hover_text("Add a global DB with this type's members; it follows later changes of the type").clicked();
    });
    ui.horizontal(|ui| {
        ui.label("Comment:");
        ui.add(TextEdit::singleline(&mut u.comment).desired_width(400.0).min_size(egui::vec2(400.0, 0.0)));
    });
    ui.separator();
    diag_list(ui, ctx.diags);
    egui::ScrollArea::vertical().id_salt(("udt", id)).auto_shrink([false, false]).show(ui, |ui| {
        let table = VarTable { id: &format!("udt_{id}"), show_retain: false, read_only: false, allow_fb: false };
        ctx.discrete |= table.show(ui, &mut u.members, &choices);
    });
    if create {
        let name = u.name.clone();
        ctx.open = Some(crate::app::Tab::Block(p.add_db_of_type(&name)));
        ctx.discrete = true;
    }
}

/// The next free bit-memory address for a tag of type `ty`.
fn free_memory_address(p: &Project, ty: Elementary) -> String {
    let used: Vec<Address> = p.tags.iter().filter_map(|t| t.address.parse().ok()).collect();
    let fits = |a: &Address| !used.iter().any(|u| u.overlaps(a));
    if ty == Elementary::Bool {
        (0u32..)
            .flat_map(|byte| (0..8).map(move |bit| Address::bit(Area::M, byte, bit)))
            .find(fits)
            .unwrap()
            .to_string()
    } else {
        let width = match ty.bits() {
            8 => plc_core::address::Width::Byte,
            16 => plc_core::address::Width::Word,
            32 => plc_core::address::Width::DWord,
            _ => plc_core::address::Width::LWord,
        };
        let step = (width.bits() / 8).max(1);
        (0u32..).step_by(step as usize).map(|b| Address { area: Area::M, byte: b, width }).find(fits).unwrap().to_string()
    }
}

pub fn tags(ui: &mut egui::Ui, p: &mut Project, ctx: &mut EditCtx) {
    editor_header(ui, "PLC tags", "Global names for inputs (%I), outputs (%Q) and bit memory (%M)");
    ui.separator();
    let pal = palette(ui);
    let io_by_addr: Vec<(String, u8)> = p.io.iter().map(|c| (c.address.to_ascii_uppercase(), c.gpio)).collect();
    let bad: Vec<(String, String)> = ctx
        .diags
        .iter()
        .filter_map(|d| Some((d.detail.strip_prefix("tag '")?.strip_suffix('\'')?.to_string(), d.message.clone())))
        .collect();
    let mut remove = None;
    egui::ScrollArea::vertical().id_salt("tags").auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("tag_grid").striped(true).num_columns(7).spacing([6.0, 3.0]).show(ui, |ui| {
            for h in ["Name", "Data type", "Address", "Retain", "Comment", "I/O", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for (i, t) in p.tags.iter_mut().enumerate() {
                let problems: Vec<&str> = bad.iter().filter(|(n, _)| *n == t.name).map(|(_, m)| m.as_str()).collect();
                let bad_name = !is_identifier(&t.name) || !problems.is_empty();
                let edit = TextEdit::singleline(&mut t.name).desired_width(150.0).min_size(egui::vec2(150.0, 0.0));
                let r = ui.add(if bad_name { edit.text_color(pal.error) } else { edit });
                if !problems.is_empty() {
                    r.on_hover_text(problems.join("\n"));
                }
                egui::ComboBox::from_id_salt(("tag_ty", i)).width(80.0).selected_text(t.data_type.clone()).show_ui(ui, |ui| {
                    for e in Elementary::ALL.iter().filter(|e| !matches!(e, Elementary::String | Elementary::Char | Elementary::HwIo)) {
                        ui.selectable_value(&mut t.data_type, e.name().to_string(), e.name());
                    }
                });
                let addr_ok = t.address.parse::<Address>().is_ok();
                let edit = TextEdit::singleline(&mut t.address).desired_width(80.0).min_size(egui::vec2(80.0, 0.0)).font(egui::TextStyle::Monospace);
                ui.add(if addr_ok { edit } else { edit.text_color(pal.error) });
                ui.checkbox(&mut t.retain, "");
                ui.add(TextEdit::singleline(&mut t.comment).desired_width(260.0).min_size(egui::vec2(260.0, 0.0)));
                match io_by_addr.iter().find(|(a, _)| *a == t.address.to_ascii_uppercase()) {
                    Some((_, g)) => ui.label(RichText::new(format!("GPIO{g}")).color(pal.muted)),
                    None => ui.label(""),
                };
                if ui.small_button("🗑").on_hover_text("Delete").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            p.tags.remove(i);
            ctx.discrete = true;
        }
        ui.horizontal(|ui| {
            if ui.button("➕ Add tag").clicked() {
                let name = (1..).map(|i| format!("Tag_{i}")).find(|n| p.tag(n).is_none()).unwrap();
                let address = free_memory_address(p, Elementary::Bool);
                p.tags.push(Tag { name, data_type: "Bool".into(), address, ..Default::default() });
                ctx.discrete = true;
            }
            if ui.button("Sort by address").clicked() {
                p.tags.sort_by_key(|t| t.address.parse::<Address>().map(|a| (a.area as u8, a.byte, match a.width {
                    plc_core::address::Width::Bit(b) => b,
                    _ => 0,
                })).unwrap_or((9, u32::MAX, 0)));
                ctx.discrete = true;
            }
        });
        ui.add_space(12.0);
        ui.label(RichText::new("System tags").strong());
        ui.label(
            RichText::new("Built in and read-only: use them in any block, with or without quotes. Clocks are TRUE for the first half of their period.")
                .weak()
                .small(),
        );
        egui::Grid::new("sys_tag_grid").striped(true).num_columns(4).spacing([10.0, 3.0]).show(ui, |ui| {
            for h in ["Name", "Data type", "Online", "Meaning"] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            for t in &plc_core::system::SYSTEM_TAGS {
                ui.label(RichText::new(format!("\"{}\"", t.name)).monospace().color(pal.global));
                ui.label(t.data_type);
                match ctx.live.map(|o| o.watch(&format!("\"{}\"", t.name))) {
                    Some(Ok(v)) => ui.label(RichText::new(&v).monospace().color(if v == "TRUE" { pal.live_on } else { pal.text })),
                    Some(Err(e)) => ui.label(RichText::new("—").weak()).on_hover_text(e),
                    None => ui.label(""),
                };
                ui.label(t.help);
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_core::io::Device;

    #[test]
    fn free_addresses_skip_used_ones() {
        let mut p = Project::new("T", Device::Pico);
        assert_eq!(free_memory_address(&p, Elementary::Bool), "%M0.0");
        p.tags.push(Tag { name: "a".into(), data_type: "Bool".into(), address: "%M0.0".into(), ..Default::default() });
        assert_eq!(free_memory_address(&p, Elementary::Bool), "%M0.1");
        assert_eq!(free_memory_address(&p, Elementary::Int), "%MW2");
        assert_eq!(free_memory_address(&p, Elementary::Real), "%MD4");
    }
}
