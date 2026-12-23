//! Watch tables (VAT) and trends: online tools, saved with the project.

use super::EditCtx;
use crate::app::Tab;
use crate::style::palette;
use crate::trend::{self, TrendCmd};
use crate::widgets::editor_header;
use egui::{RichText, TextEdit};
use plc_core::types::{DataType, Elementary};
use plc_core::{BlockKind, DataBlock, Id, Project, TrendTrigger, TriggerCondition, VarDecl, WatchRow, TREND_TAGS};

/// Says where live values come from, or how to get some.
pub(super) fn online_note(ui: &mut egui::Ui, ctx: &EditCtx) {
    let pal = palette(ui);
    match ctx.live {
        Some(o) => ui.label(RichText::new(format!("● Online: {}", o.source())).color(pal.live_on)),
        None => ui.label(
            RichText::new("○ Offline. Start the simulation (F5), or connect to a device that runs this project's program.").color(pal.muted),
        ),
    };
}

pub fn watch_table(ui: &mut egui::Ui, p: &mut Project, id: Id, ctx: &mut EditCtx) {
    let pal = palette(ui);
    let choices = trendable_operands(p);
    let Some(t) = p.watch_table_mut(id) else { return };
    ui.horizontal(|ui| {
        editor_header(ui, &t.name, "Watch table");
        if ui.small_button("Rename…").clicked() {
            ctx.dialog = Some(crate::dialogs::Dialog::Rename { tab: Tab::Watch(id), old: t.name.clone(), name: t.name.clone() });
        }
    });
    ui.horizontal(|ui| {
        online_note(ui, ctx);
        ui.separator();
        let any = t.rows.iter().any(|r| r.modify_enabled && !r.operand.trim().is_empty());
        if ui
            .add_enabled(ctx.live.is_some() && any, egui::Button::new("⚡ Modify all ticked"))
            .on_hover_text("Write the Modify value of every ticked row, at once")
            .clicked()
        {
            for r in t.rows.iter().filter(|r| r.modify_enabled && !r.operand.trim().is_empty()) {
                ctx.writes.push((r.operand.clone(), r.modify.clone()));
            }
        }
    });
    if let Some(e) = ctx.write_error {
        ui.label(RichText::new(format!("⛔ {e}")).color(pal.error));
    }
    ui.separator();
    let mut remove = None;
    let mut add_after = None;
    let mut picked = false;
    egui::ScrollArea::both().id_salt(("watch", id)).auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new(("watch_grid", id)).num_columns(7).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
            for h in ["", "Operand", "Monitor value", "Modify value", "", "Comment", ""] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            for (i, row) in t.rows.iter_mut().enumerate() {
                ui.checkbox(&mut row.modify_enabled, "").on_hover_text("Include in \"Modify all ticked\"");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut row.operand).font(egui::FontId::monospace(13.0)).hint_text("\"Tag\", %MW10, \"DB\".x").desired_width(220.0).min_size(egui::vec2(220.0, 0.0)));
                    if pick_operand(ui, ("watch_operand", i), &mut row.operand, &choices) {
                        picked = true;
                    }
                });
                let value = if row.operand.trim().is_empty() { None } else { ctx.live.map(|o| o.watch(&row.operand)) };
                match value {
                    None => ui.label(""),
                    Some(Ok(v)) => {
                        let color = match v.as_str() {
                            "TRUE" => pal.live_on,
                            "FALSE" => pal.muted,
                            _ => pal.literal,
                        };
                        ui.label(RichText::new(v).monospace().color(color))
                    }
                    Some(Err(e)) => ui.label(RichText::new("⚠").color(pal.warning)).on_hover_text(e),
                };
                let edit = ui.add(TextEdit::singleline(&mut row.modify).hint_text("value").desired_width(110.0).min_size(egui::vec2(110.0, 0.0)));
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let can = ctx.live.is_some() && !row.operand.trim().is_empty() && !row.modify.trim().is_empty();
                if ui.add_enabled(can, egui::Button::new("✎ Modify").small()).on_hover_text("Write this value now (or press Enter)").clicked() || (enter && can) {
                    ctx.writes.push((row.operand.clone(), row.modify.clone()));
                }
                ui.add(TextEdit::singleline(&mut row.comment).desired_width(200.0).min_size(egui::vec2(200.0, 0.0)));
                ui.horizontal(|ui| {
                    if ui.small_button("➕").on_hover_text("Insert a row below").clicked() {
                        add_after = Some(i);
                    }
                    if ui.small_button("🗑").on_hover_text("Delete the row").clicked() {
                        remove = Some(i);
                    }
                });
                ui.end_row();
            }
        });
        ui.add_space(4.0);
        if ui.button("➕ Add row").clicked() {
            add_after = Some(t.rows.len().saturating_sub(1));
            if t.rows.is_empty() {
                t.rows.push(WatchRow::default());
                add_after = None;
            }
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new("Values: TRUE/FALSE, 123, -4.5, 16#FF, T#2s, D#2025-06-30, TOD#08:30:00. A Bool tag can be modified while the program runs; the program may overwrite it in its next cycle.")
                .weak()
                .small(),
        );
    });
    if picked {
        ctx.discrete = true;
    }
    if let Some(i) = remove {
        t.rows.remove(i);
        ctx.discrete = true;
    }
    if let Some(i) = add_after {
        t.rows.insert((i + 1).min(t.rows.len()), WatchRow::default());
        ctx.discrete = true;
    }
}

/// Values a trend can record (and a watch table can show), grouped for the picker: (group, operand, type).
/// Tags and the numeric and Bool members of global and instance DBs
/// (structures one level deep). System tags are left out: they only exist online when the
/// program uses them, so they can still be typed in.
pub(super) fn trendable_operands(p: &Project) -> Vec<(String, String, String)> {
    let mut v = Vec::new();
    // Adds `prefix.name` if it is a single value, or its members if it is a structure.
    let add = |v: &mut Vec<(String, String, String)>, group: &str, prefix: &str, d: &VarDecl| {
        match d.data_type.parse::<DataType>() {
            Ok(DataType::Elementary(e)) if !matches!(e, Elementary::String | Elementary::Char) => {
                v.push((group.to_string(), format!("{prefix}.{}", d.name), d.data_type.clone()));
            }
            Ok(DataType::Named(n)) => {
                if let Some(members) = std_fb_members(&n) {
                    // A timer or counter kept inside a function block (multi-instance).
                    for (m, ty) in members {
                        v.push((group.to_string(), format!("{prefix}.{}.{m}", d.name), ty.to_string()));
                    }
                } else if let Some(u) = p.udt_by_name(n.trim_matches('"')) {
                    for m in &u.members {
                        if matches!(m.data_type.parse::<DataType>(), Ok(DataType::Elementary(e)) if !matches!(e, Elementary::String | Elementary::Char)) {
                            v.push((group.to_string(), format!("{prefix}.{}.{}", d.name, m.name), m.data_type.clone()));
                        }
                    }
                }
            }
            _ => {}
        }
    };
    for t in &p.tags {
        if !matches!(t.data_type.parse::<DataType>(), Ok(DataType::Elementary(Elementary::String | Elementary::Char))) {
            v.push(("Tags".into(), format!("\"{}\"", t.name), format!("{} · {}", t.data_type, t.address)));
        }
    }
    for b in &p.blocks {
        let BlockKind::Db(db) = &b.kind else { continue };
        let group = format!("\"{}\"", b.name);
        match db {
            DataBlock::Global { .. } | DataBlock::OfType { .. } => {
                for d in p.global_vars(db).unwrap_or_default() {
                    add(&mut v, &group, &group, d);
                }
            }
            DataBlock::Instance { fb, .. } => {
                if let Some(tpo) = db.tpo() {
                    for pin in tpo.inputs().iter().chain(tpo.outputs()) {
                        add(&mut v, &group, &group, &VarDecl::new(pin.name, pin.data_type));
                    }
                } else if let Some(members) = std_fb_members(fb) {
                    for (name, ty) in members {
                        add(&mut v, &group, &group, &VarDecl::new(name, ty));
                    }
                } else if let Some(code) = p.block_by_name(fb).and_then(|f| f.code()) {
                    let i = &code.interface;
                    for d in i.input.iter().chain(&i.output).chain(&i.in_out).chain(&i.stat) {
                        add(&mut v, &group, &group, d);
                    }
                }
            }
        }
    }
    v
}

/// The members of a standard timer, counter or edge instance.
fn std_fb_members(fb: &str) -> Option<&'static [(&'static str, &'static str)]> {
    Some(match fb.to_ascii_uppercase().as_str() {
        "TON" | "TOF" | "TP" => &[("IN", "Bool"), ("PT", "Time"), ("Q", "Bool"), ("ET", "Time")],
        "CTU" => &[("CU", "Bool"), ("R", "Bool"), ("PV", "Int"), ("Q", "Bool"), ("CV", "Int")],
        "CTD" => &[("CD", "Bool"), ("LD", "Bool"), ("PV", "Int"), ("Q", "Bool"), ("CV", "Int")],
        "CTUD" => &[("CU", "Bool"), ("CD", "Bool"), ("R", "Bool"), ("LD", "Bool"), ("PV", "Int"), ("QU", "Bool"), ("QD", "Bool"), ("CV", "Int")],
        "R_TRIG" | "F_TRIG" => &[("CLK", "Bool"), ("Q", "Bool")],
        _ => return None,
    })
}

/// A ⏷ button that lists the operands of [`trendable_operands`]; picking one replaces `text`.
/// Returns whether it did.
pub(super) fn pick_operand(ui: &mut egui::Ui, salt: impl std::hash::Hash + std::fmt::Debug, text: &mut String, list: &[(String, String, String)]) -> bool {
    let mut picked = None;
    ui.push_id(salt, |ui| {
        ui.menu_button("⏷", |ui| {
            if list.is_empty() {
                ui.label(RichText::new("The project has no tags or data blocks yet.").weak());
                return;
            }
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                let mut group = None;
                for (g, op, ty) in list {
                    if group != Some(g) {
                        if group.is_some() {
                            ui.separator();
                        }
                        ui.label(RichText::new(g).strong().small());
                        group = Some(g);
                    }
                    let current = op.eq_ignore_ascii_case(text.trim());
                    let label = format!("{op}   ");
                    let r = ui.horizontal(|ui| {
                        let r = ui.selectable_label(current, RichText::new(label).monospace());
                        ui.label(RichText::new(ty).weak().small());
                        r
                    });
                    if r.inner.clicked() {
                        picked = Some(op.clone());
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_hover_text("Pick from the project's tags and data blocks");
    });
    match picked {
        Some(op) if op != *text => {
            *text = op;
            true
        }
        _ => false,
    }
}

pub fn trend(ui: &mut egui::Ui, p: &mut Project, id: Id, ctx: &mut EditCtx) {
    let pal = palette(ui);
    let choices = trendable_operands(p);
    let Some(t) = p.trend_mut(id) else { return };
    let run = ctx.trend.filter(|r| r.trend == id);
    let running = run.is_some_and(|r| r.active());
    ui.horizontal(|ui| {
        editor_header(ui, &t.name, "Trend");
        if ui.small_button("Rename…").clicked() {
            ctx.dialog = Some(crate::dialogs::Dialog::Rename { tab: Tab::Trend(id), old: t.name.clone(), name: t.name.clone() });
        }
    });
    ui.horizontal(|ui| {
        online_note(ui, ctx);
        ui.separator();
        if running {
            if ui.button("⏹ Stop").clicked() {
                ctx.trend_cmd = Some(TrendCmd::Stop);
            }
        } else {
            let label = if matches!(t.trigger, TrendTrigger::Continuous) { "▶ Start" } else { "▶ Arm trigger" };
            let any = t.tags.iter().any(|g| !g.trim().is_empty());
            if ui.add_enabled(ctx.live.is_some() && any, egui::Button::new(label)).clicked() {
                ctx.trend_cmd = Some(TrendCmd::Start(id));
            }
        }
        if let Some(r) = run {
            trend::status_label(ui, r);
        } else if ctx.trend.is_some_and(|r| r.active()) {
            ui.add(egui::Label::new(RichText::new("Another trend is recording; starting this one stops it.").weak()).truncate());
        }
    });
    if let Some(e) = ctx.trend_error {
        ui.label(RichText::new(format!("⛔ {e}")).color(pal.error));
    }
    ui.separator();

    egui::ScrollArea::vertical().id_salt(("trend", id)).auto_shrink([false, false]).show(ui, |ui| {
        ui.add_enabled_ui(!running, |ui| {
            egui::Grid::new(("trend_cfg", id)).num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Tags");
                ui.vertical(|ui| {
                    let mut remove = None;
                    for (i, tag) in t.tags.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            trend::swatch(ui, i);
                            ui.add(TextEdit::singleline(tag).font(egui::FontId::monospace(13.0)).hint_text("\"Tag\", %IW64, \"DB\".x").desired_width(240.0).min_size(egui::vec2(240.0, 0.0)));
                            if pick_operand(ui, ("trend_tag", i), tag, &choices) {
                                ctx.discrete = true;
                            }
                            if let Some(e) = ctx.live.and_then(|o| o.watch(tag).err()).filter(|_| !tag.trim().is_empty()) {
                                ui.label(RichText::new("⚠").color(pal.warning)).on_hover_text(e);
                            }
                            if ui.small_button("🗑").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        t.tags.remove(i);
                        ctx.discrete = true;
                    }
                    let full = t.tags.len() >= TREND_TAGS;
                    let add = ui.add_enabled(!full, egui::Button::new("➕ Add tag").small());
                    let add = if full {
                        add.on_disabled_hover_text(format!("A trend records at most {TREND_TAGS} tags: delete one (🗑) or type over it."))
                    } else {
                        add
                    };
                    if add.clicked() {
                        t.tags.push(String::new());
                        ctx.discrete = true;
                    }
                });
                ui.end_row();

                ui.label("Record");
                ui.horizontal(|ui| {
                    let continuous = matches!(t.trigger, TrendTrigger::Continuous);
                    if ui.radio(continuous, "continuously").clicked() && !continuous {
                        t.trigger = TrendTrigger::Continuous;
                    }
                    if ui.radio(!continuous, "when triggered by a tag").clicked() && continuous {
                        t.trigger = TrendTrigger::OnTag { operand: t.tags.first().cloned().unwrap_or_default(), condition: TriggerCondition::Rising, value: 0.0 };
                    }
                });
                ui.end_row();

                if let TrendTrigger::OnTag { operand, condition, value } = &mut t.trigger {
                    ui.label("Trigger");
                    ui.horizontal(|ui| {
                        ui.add(TextEdit::singleline(operand).font(egui::FontId::monospace(13.0)).hint_text("\"Start\"").desired_width(180.0).min_size(egui::vec2(180.0, 0.0)));
                        if pick_operand(ui, "trend_trigger", operand, &choices) {
                            ctx.discrete = true;
                        }
                        egui::ComboBox::from_id_salt(("cond", id)).selected_text(condition.label()).show_ui(ui, |ui| {
                            for c in TriggerCondition::ALL {
                                ui.selectable_value(condition, c, c.label());
                            }
                        });
                        if condition.needs_value() {
                            ui.add(egui::DragValue::new(value).speed(0.1));
                        }
                    });
                    ui.end_row();
                    ui.label("Before trigger");
                    ui.add(egui::Slider::new(&mut t.pre_trigger_pct, 0..=90).suffix(" %"));
                    ui.end_row();
                }

                ui.label(if matches!(t.trigger, TrendTrigger::Continuous) { "Time shown" } else { "Recording length" });
                let mut secs = t.span_ms as f64 / 1000.0;
                if ui.add(egui::DragValue::new(&mut secs).range(0.1..=600.0).speed(0.1).suffix(" s")).changed() {
                    t.span_ms = (secs * 1000.0).round() as u32;
                }
                ui.end_row();
            });
        });
        if running {
            ui.label(RichText::new("Stop the recording to change the settings.").weak().small());
        }
        ui.separator();
        match run {
            Some(r) => trend::chart(ui, r),
            None => {
                ui.label(RichText::new("Press Start to record. Every PLC cycle is recorded, on the simulator and on the device.").weak());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_trend_choice_resolves_to_one_value() {
        let p = plc_core::example::example_project();
        let compiled = plc_compiler::compile(&p).expect("example compiles");
        let list = trendable_operands(&p);
        let ops: Vec<&str> = list.iter().map(|(_, op, _)| op.as_str()).collect();
        for want in ["\"Level\"", "\"Data\".level_pct", "\"Conveyor_DB\".run", "\"Conveyor_DB\".tmr.ET"] {
            assert!(ops.contains(&want), "{want} missing from {ops:?}");
        }
        for op in ops {
            let (_, ty) = compiled.resolve(op, None).unwrap_or_else(|e| panic!("{op}: {e}"));
            assert!(ty.vm_ty().is_some(), "{op} has no single value");
        }
    }
}
