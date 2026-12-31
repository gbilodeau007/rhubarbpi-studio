//! The project tree on the left, laid out like TIA Portal's.

use crate::app::{App, Tab};
use crate::dialogs::Dialog;
use egui::{CollapsingHeader, RichText};
use plc_core::{BlockKind, BlockType, DataBlock};

pub fn show(ui: &mut egui::Ui, app: &mut App) {
    ui.add_space(4.0);
    ui.strong("Project tree");
    ui.separator();
    egui::ScrollArea::vertical().id_salt("tree").auto_shrink([false, false]).show(ui, |ui| {
        CollapsingHeader::new(RichText::new(format!("📁 {}", app.project.name)).strong())
            .id_salt("tree_project")
            .default_open(true)
            .show(ui, |ui| {
                item(ui, app, "📝 Project properties", Tab::Settings);
                CollapsingHeader::new(format!("🖥 PLC_1 [{}]", app.project.device.label()))
                    .id_salt("tree_plc")
                    .default_open(true)
                    .show(ui, |ui| {
                        item(ui, app, "🔌 Device configuration", Tab::Io);
                        if app.project.device.family() == plc_core::io::Family::RaspberryPi {
                            let n = app.project.profinet.as_ref().map_or(0, |p| p.devices.len());
                            item(ui, app, &format!("🌐 Profinet IO ({n})"), Tab::Profinet);
                        }
                        program_blocks(ui, app);
                        technology_objects(ui, app);
                        CollapsingHeader::new("🏷 PLC tags").id_salt("tree_tags").default_open(true).show(ui, |ui| {
                            let n = app.project.tags.len();
                            item(ui, app, &format!("Tag table ({n})"), Tab::Tags);
                        });
                        data_types(ui, app);
                        online_tools(ui, app);
                    });
            });
    });
}

fn program_blocks(ui: &mut egui::Ui, app: &mut App) {
    CollapsingHeader::new("🧩 Program blocks").id_salt("tree_blocks").default_open(true).show(ui, |ui| {
        if ui.selectable_label(false, "➕ Add new block").clicked() {
            app.dialog = Some(Dialog::new_block(&app.project, None));
        }
        let mut blocks: Vec<_> = app
            .project
            .blocks
            .iter()
            // Technology objects have a folder of their own.
            .filter(|b| !matches!(&b.kind, BlockKind::Db(db) if db.tpo().is_some()))
            .map(|b| {
                let order = match b.block_type() {
                    BlockType::Ob => 0,
                    BlockType::Fb => 1,
                    BlockType::Fc => 2,
                    BlockType::Db => 3,
                };
                let lang = match &b.kind {
                    BlockKind::Db(DataBlock::Global { .. }) => "DB".to_string(),
                    BlockKind::Db(DataBlock::OfType { udt, .. }) => format!("DB {udt}"),
                    BlockKind::Db(DataBlock::Instance { fb, .. }) => format!("iDB {fb}"),
                    _ => b.code().map_or(String::new(), |c| c.body.language().label().to_string()),
                };
                (order, b.number, b.id, b.title(), lang)
            })
            .collect();
        blocks.sort();
        for (_, _, id, title, lang) in blocks {
            let tab = Tab::Block(id);
            let icon = match app.project.block(id).map(|b| b.block_type()) {
                Some(BlockType::Ob) => "⚙",
                Some(BlockType::Fb) => "▣",
                Some(BlockType::Fc) => "▢",
                _ => "🗄",
            };
            let resp = item_with_note(ui, app, &format!("{icon} {title}"), &lang, tab);
            resp.context_menu(|ui| {
                if ui.button("Open").clicked() {
                    app.open_tab(tab);
                }
                if ui.button("Rename…").clicked() {
                    app.dialog = Some(Dialog::rename(&app.project, tab));
                }
                add_to_library_menu(ui, app, id_name(app, tab));
                if let Some(b) = app.project.block(id)
                    && b.block_type() == BlockType::Fb && ui.button("Create instance DB").clicked() {
                        let fb = b.name.clone();
                        let name = app.project.free_name(&format!("{fb}_DB"));
                        let num = app.project.free_number(BlockType::Db, 1);
                        let new = app.project.add_block(&name, num, BlockKind::Db(DataBlock::Instance { fb, start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None, pndev: None }));
                        app.mark_discrete();
                        app.open_tab(Tab::Block(new));
                    }
                ui.separator();
                if ui.button("Delete").clicked() {
                    app.dialog = Some(Dialog::ConfirmDelete(tab));
                }
            });
        }
    });
}

fn data_types(ui: &mut egui::Ui, app: &mut App) {
    CollapsingHeader::new("🔣 PLC data types").id_salt("tree_udts").default_open(true).show(ui, |ui| {
        if ui.selectable_label(false, "➕ Add new data type").clicked() {
            app.add_udt();
        }
        let mut udts: Vec<_> = app.project.udts.iter().map(|u| (u.name.to_lowercase(), u.id, u.name.clone())).collect();
        udts.sort();
        for (_, id, name) in udts {
            let tab = Tab::Udt(id);
            let resp = item(ui, app, &format!("🔣 {name}"), tab);
            resp.context_menu(|ui| {
                if ui.button("Open").clicked() {
                    app.open_tab(tab);
                }
                if ui.button("Rename…").clicked() {
                    app.dialog = Some(Dialog::rename(&app.project, tab));
                }
                add_to_library_menu(ui, app, id_name(app, tab));
                if ui.button("Create DB").on_hover_text("A global DB with this type's members").clicked() {
                    let new = app.project.add_db_of_type(&name);
                    app.mark_discrete();
                    app.open_tab(Tab::Block(new));
                }
                ui.separator();
                if ui.button("Delete").clicked() {
                    app.dialog = Some(Dialog::ConfirmDelete(tab));
                }
            });
        }
    });
}

fn technology_objects(ui: &mut egui::Ui, app: &mut App) {
    CollapsingHeader::new("⚙ Technology objects").id_salt("tree_tpo").default_open(true).show(ui, |ui| {
        if ui.selectable_label(false, "➕ Add new object").clicked() {
            app.dialog = Some(Dialog::new_tpo(&app.project, None));
        }
        let mut objs: Vec<_> = app
            .project
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                BlockKind::Db(db) => db.tpo().map(|t| (b.name.to_lowercase(), b.id, b.title(), t)),
                _ => None,
            })
            .collect();
        objs.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, id, title, t) in objs {
            let tab = Tab::Block(id);
            let resp = item_with_note(ui, app, &format!("⚙ {title}"), t.short_name(), tab);
            resp.context_menu(|ui| {
                if ui.button("Open").clicked() {
                    app.open_tab(tab);
                }
                if ui.button("Rename…").clicked() {
                    app.dialog = Some(Dialog::rename(&app.project, tab));
                }
                add_to_library_menu(ui, app, id_name(app, tab));
                ui.separator();
                if ui.button("Delete").clicked() {
                    app.dialog = Some(Dialog::ConfirmDelete(tab));
                }
            });
        }
    });
}

fn id_name(app: &App, tab: Tab) -> String {
    match tab {
        Tab::Block(id) => app.project.block(id).map(|b| b.name.clone()),
        Tab::Udt(id) => app.project.udt(id).map(|u| u.name.clone()),
        _ => None,
    }
    .unwrap_or_default()
}

/// "Add to library ▸" with the open libraries.
fn add_to_library_menu(ui: &mut egui::Ui, app: &mut App, name: String) {
    ui.menu_button("📚 Add to library", |ui| {
        if app.libraries.is_empty() {
            ui.label(RichText::new("No library open.").weak());
        }
        let mut pick = None;
        for (i, l) in app.libraries.iter().enumerate() {
            if ui.button(&l.lib.name).clicked() {
                pick = Some(i);
            }
        }
        ui.separator();
        if ui.button("New library…").clicked() {
            app.library_action(crate::library::LibAction::New { then_add: Some(name.clone()) });
        }
        if let Some(i) = pick {
            app.library_action(crate::library::LibAction::AddFromProject { lib: i, name });
        }
    });
}

fn online_tools(ui: &mut egui::Ui, app: &mut App) {
    CollapsingHeader::new("👁 Watch tables").id_salt("tree_watch").default_open(true).show(ui, |ui| {
        if ui.selectable_label(false, "➕ Add new watch table").clicked() {
            let id = app.project.add_watch_table();
            app.mark_discrete();
            app.open_tab(Tab::Watch(id));
        }
        let items: Vec<_> = app.project.watch_tables.iter().map(|t| (t.id, t.name.clone(), t.rows.len())).collect();
        for (id, name, n) in items {
            tool_item(ui, app, &format!("👁 {name}"), &format!("{n} rows"), Tab::Watch(id));
        }
    });
    CollapsingHeader::new("📈 Trends").id_salt("tree_trends").default_open(true).show(ui, |ui| {
        if ui.selectable_label(false, "➕ Add new trend").clicked() {
            let id = app.project.add_trend();
            app.mark_discrete();
            app.open_tab(Tab::Trend(id));
        }
        let items: Vec<_> = app.project.trends.iter().map(|t| (t.id, t.name.clone(), t.tags.len())).collect();
        for (id, name, n) in items {
            let note = if app.trend_recording(id) { "● recording".to_string() } else { format!("{n} tags") };
            tool_item(ui, app, &format!("📈 {name}"), &note, Tab::Trend(id));
        }
    });
}

fn tool_item(ui: &mut egui::Ui, app: &mut App, label: &str, note: &str, tab: Tab) {
    let resp = item_with_note(ui, app, label, note, tab);
    resp.context_menu(|ui| {
        if ui.button("Open").clicked() {
            app.open_tab(tab);
        }
        if ui.button("Rename…").clicked() {
            app.dialog = Some(Dialog::rename(&app.project, tab));
        }
        ui.separator();
        if ui.button("Delete").clicked() {
            app.dialog = Some(Dialog::ConfirmDelete(tab));
        }
    });
}

fn item(ui: &mut egui::Ui, app: &mut App, label: &str, tab: Tab) -> egui::Response {
    item_with_note(ui, app, label, "", tab)
}

fn item_with_note(ui: &mut egui::Ui, app: &mut App, label: &str, note: &str, tab: Tab) -> egui::Response {
    let pal = crate::style::palette(ui);
    let mut text = RichText::new(label);
    if app.has_errors(tab) {
        text = text.color(pal.error);
    }
    let resp = ui
        .horizontal(|ui| {
            let r = ui.selectable_label(app.active_tab() == Some(tab), text);
            if !note.is_empty() {
                ui.label(RichText::new(note).small().color(pal.muted));
            }
            r
        })
        .inner;
    if resp.clicked() {
        app.open_tab(tab);
        app.tree_pick = Some(tab);
    }
    resp
}
