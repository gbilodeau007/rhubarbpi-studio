//! Watch tables (VAT) and trends: online tools, saved with the project.

use super::EditCtx;
use crate::app::Tab;
use crate::style::palette;
use crate::trend::{self, TrendCmd};
use crate::widgets::editor_header;
use egui::{RichText, TextEdit};
use plc_core::{Id, Project, TrendTrigger, TriggerCondition, WatchRow, TREND_TAGS};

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
    egui::ScrollArea::both().id_salt(("watch", id)).auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new(("watch_grid", id)).num_columns(7).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
            for h in ["", "Operand", "Monitor value", "Modify value", "", "Comment", ""] {
                ui.label(RichText::new(h).weak());
            }
            ui.end_row();
            for (i, row) in t.rows.iter_mut().enumerate() {
                ui.checkbox(&mut row.modify_enabled, "").on_hover_text("Include in \"Modify all ticked\"");
                ui.add(TextEdit::singleline(&mut row.operand).font(egui::FontId::monospace(13.0)).hint_text("\"Tag\", %MW10, \"DB\".x").desired_width(220.0).min_size(egui::vec2(220.0, 0.0)));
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
            RichText::new("Values: TRUE/FALSE, 123, -4.5, 16#FF, T#2s. A Bool tag can be modified while the program runs; the program may overwrite it in its next cycle.")
                .weak()
                .small(),
        );
    });
    if let Some(i) = remove {
        t.rows.remove(i);
        ctx.discrete = true;
    }
    if let Some(i) = add_after {
        t.rows.insert((i + 1).min(t.rows.len()), WatchRow::default());
        ctx.discrete = true;
    }
}

pub fn trend(ui: &mut egui::Ui, p: &mut Project, id: Id, ctx: &mut EditCtx) {
    let pal = palette(ui);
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
            if ui.add_enabled(ctx.live.is_some() && !t.tags.is_empty(), egui::Button::new(label)).clicked() {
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
                    if t.tags.len() < TREND_TAGS && ui.small_button("➕ Add tag").clicked() {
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
