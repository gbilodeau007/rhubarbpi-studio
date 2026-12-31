//! Modal dialogs: new project, add new block, rename, delete, unsaved changes.

use crate::app::{App, Pending, Tab};
use egui::{Modal, RichText};
use plc_core::io::Device;
use plc_core::types::is_identifier;
use plc_core::*;

pub enum Dialog {
    NewProject { name: String, device: Device },
    NewBlock(NewBlock),
    NewTpo(NewTpo),
    /// Copying a library item would replace project items that differ.
    LibraryConflict { lib: usize, name: String, conflicts: Vec<String> },
    Rename { tab: Tab, old: String, name: String },
    ConfirmDelete(Tab),
    Discard(Pending),
    Error(String),
    /// A project of the recent list whose file isn't there.
    RecentGone(std::path::PathBuf),
    /// A project came from a device without these passwords.
    LeftOut(Vec<String>),
    About,
    Shortcuts,
}

pub struct NewTpo {
    ty: plc_core::tpo::TpoType,
    name: String,
    name_edited: bool,
    auto_number: bool,
    number: u16,
}

impl NewTpo {
    fn refresh(&mut self, p: &Project) {
        if !self.name_edited {
            self.name = p.free_numbered_name(self.ty.short_name());
        }
        if self.auto_number {
            self.number = p.free_number(BlockType::Db, 1);
        }
    }

    fn problem(&self, p: &Project) -> Option<String> {
        if !is_identifier(&self.name) {
            return Some("The name must start with a letter or _ and contain only letters, digits and _.".into());
        }
        if p.block_by_name(&self.name).is_some() || p.udt_by_name(&self.name).is_some() {
            return Some(format!("'{}' is already used.", self.name));
        }
        if self.number == 0 || p.blocks.iter().any(|b| b.block_type() == BlockType::Db && b.number == self.number) {
            return Some(format!("DB{} is already used.", self.number));
        }
        None
    }

    fn ui(&mut self, ui: &mut egui::Ui, p: &Project) {
        let before = self.ty;
        ui.label(RichText::new("Type").strong());
        for t in plc_core::tpo::TpoType::ALL {
            ui.selectable_value(&mut self.ty, t, t.label()).on_hover_text(t.description());
        }
        if !plc_core::tpo::PLANNED.is_empty() {
            ui.label(RichText::new("Coming later").weak().small());
        }
        for (_, planned) in plc_core::tpo::PLANNED {
            ui.add_enabled(false, egui::Button::selectable(false, *planned)).on_disabled_hover_text("Planned for a later version: no code yet");
        }
        ui.add_space(4.0);
        ui.label(RichText::new(self.ty.description()).weak());
        ui.separator();
        egui::Grid::new("new_tpo").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Name:");
            if ui.text_edit_singleline(&mut self.name).changed() {
                self.name_edited = true;
            }
            ui.end_row();
            ui.label("Data block:");
            ui.horizontal(|ui| {
                ui.label("DB");
                ui.add_enabled(!self.auto_number, egui::DragValue::new(&mut self.number).range(1..=u16::MAX));
                if ui.checkbox(&mut self.auto_number, "Automatic").changed() {
                    self.refresh(p);
                }
            });
            ui.end_row();
        });
        if self.ty != before {
            self.refresh(p);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ObChoice {
    Cycle,
    Startup,
    Cyclic,
}

pub struct NewBlock {
    ty: BlockType,
    name: String,
    /// Once the user types a name, switching the block type no longer replaces it.
    name_edited: bool,
    language: Language,
    auto_number: bool,
    number: u16,
    ob: ObChoice,
    interval_ms: u32,
    phase_ms: u32,
    db: DbChoice,
}

/// What a new DB holds.
#[derive(Clone, PartialEq, Eq)]
enum DbChoice {
    Global,
    /// The members of a PLC data type.
    OfType(String),
    /// The instance data of an FB.
    Instance(String),
}

impl DbChoice {
    fn label(&self) -> String {
        match self {
            DbChoice::Global => "Global DB".into(),
            DbChoice::OfType(u) => format!("DB of data type \"{u}\""),
            DbChoice::Instance(f) => format!("Instance DB of \"{f}\""),
        }
    }
}

impl Dialog {
    pub fn new_project() -> Self {
        Dialog::NewProject { name: "Project1".into(), device: Device::Pico }
    }

    pub fn new_block(p: &Project, ty: Option<BlockType>) -> Self {
        let mut nb = NewBlock {
            ty: ty.unwrap_or(BlockType::Fc),
            name: String::new(),
            name_edited: false,
            language: Language::Lad,
            auto_number: true,
            number: 1,
            ob: ObChoice::Cyclic,
            interval_ms: 100,
            phase_ms: 0,
            db: DbChoice::Global,
        };
        nb.refresh(p);
        Dialog::NewBlock(nb)
    }

    pub fn new_tpo(p: &Project, ty: Option<plc_core::tpo::TpoType>) -> Self {
        let mut d = NewTpo { ty: ty.unwrap_or(plc_core::tpo::TpoType::Rfg), name: String::new(), name_edited: false, auto_number: true, number: 1 };
        d.refresh(p);
        Dialog::NewTpo(d)
    }

    pub fn rename(p: &Project, tab: Tab) -> Self {
        let old = match tab {
            Tab::Block(id) => p.block(id).map(|b| b.name.clone()),
            Tab::Udt(id) => p.udt(id).map(|u| u.name.clone()),
            Tab::Watch(id) => p.watch_tables.iter().find(|t| t.id == id).map(|t| t.name.clone()),
            Tab::Trend(id) => p.trends.iter().find(|t| t.id == id).map(|t| t.name.clone()),
            _ => None,
        }
        .unwrap_or_default();
        Dialog::Rename { tab, name: old.clone(), old }
    }
}

impl NewBlock {
    fn default_name(&self) -> String {
        match self.ty {
            BlockType::Ob => match self.ob {
                ObChoice::Cycle => "Main".into(),
                ObChoice::Startup => "Startup".into(),
                ObChoice::Cyclic => "Cyclic_interrupt".into(),
            },
            BlockType::Fb => "Block".into(),
            BlockType::Fc => "Function".into(),
            BlockType::Db => match &self.db {
                DbChoice::OfType(u) => format!("{u}_DB"),
                _ => "Data_block".into(),
            },
        }
    }

    /// Fills in the default name and number for the current choices.
    fn refresh(&mut self, p: &Project) {
        if !self.name_edited {
            self.name = p.free_name(&self.default_name());
        }
        if self.auto_number {
            let start = match (self.ty, self.ob) {
                (BlockType::Ob, ObChoice::Cycle) => 1,
                (BlockType::Ob, ObChoice::Startup) => 100,
                (BlockType::Ob, ObChoice::Cyclic) => 30,
                _ => 1,
            };
            self.number = p.free_number(self.ty, start);
        }
    }

    /// Why the block cannot be created yet, if it cannot.
    fn problem(&self, p: &Project) -> Option<String> {
        if !is_identifier(&self.name) {
            return Some("The name must start with a letter or _ and contain only letters, digits and _.".into());
        }
        if p.block_by_name(&self.name).is_some() || p.udt_by_name(&self.name).is_some() {
            return Some(format!("'{}' is already used.", self.name));
        }
        if self.number == 0 || p.blocks.iter().any(|b| b.block_type() == self.ty && b.number == self.number) {
            return Some(format!("{}{} is already used.", self.ty.prefix(), self.number));
        }
        if self.ty == BlockType::Ob && self.ob == ObChoice::Cyclic {
            if p.cyclic_interrupt_count() >= MAX_CYCLIC_INTERRUPTS {
                return Some(format!("The program already has {MAX_CYCLIC_INTERRUPTS} cyclic interrupt OBs."));
            }
            if self.interval_ms == 0 || self.phase_ms >= self.interval_ms {
                return Some("The interval must be at least 1 ms and longer than the phase offset.".into());
            }
        }
        None
    }

    fn create(&self, p: &mut Project) -> Id {
        let code = || CodeBlock { interface: Interface::default(), body: Body::new(self.language) };
        let kind = match self.ty {
            BlockType::Ob => BlockKind::Ob {
                event: match self.ob {
                    ObChoice::Cycle => ObEvent::ProgramCycle,
                    ObChoice::Startup => ObEvent::Startup,
                    ObChoice::Cyclic => ObEvent::CyclicInterrupt { interval_ms: self.interval_ms, phase_ms: self.phase_ms },
                },
                code: code(),
            },
            BlockType::Fb => BlockKind::Fb { code: code() },
            BlockType::Fc => BlockKind::Fc { code: CodeBlock { interface: Interface { return_type: "Void".into(), ..Default::default() }, ..code() } },
            BlockType::Db => BlockKind::Db(match &self.db {
                DbChoice::OfType(udt) => DataBlock::of_type(udt),
                DbChoice::Global => DataBlock::Global { vars: Vec::new() },
                DbChoice::Instance(fb) => DataBlock::Instance { fb: fb.clone(), start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None },
            }),
        };
        p.add_block(&self.name, self.number, kind)
    }

    fn ui(&mut self, ui: &mut egui::Ui, p: &Project) {
        let before = (self.ty, self.ob, self.db.clone());
        ui.horizontal(|ui| {
            for (ty, label, hint) in [
                (BlockType::Ob, "Organization block (OB)", "Called by the operating system: main cycle, startup, cyclic interrupts."),
                (BlockType::Fb, "Function block (FB)", "Code with its own memory (an instance DB)."),
                (BlockType::Fc, "Function (FC)", "Code without memory of its own."),
                (BlockType::Db, "Data block (DB)", "Global data, with its own variables or those of a data type, or the instance data of an FB."),
            ] {
                ui.selectable_value(&mut self.ty, ty, label).on_hover_text(hint);
            }
        });
        ui.separator();
        egui::Grid::new("new_block").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label("Name:");
            if ui.text_edit_singleline(&mut self.name).changed() {
                self.name_edited = true;
            }
            ui.end_row();

            match self.ty {
                BlockType::Ob => {
                    ui.label("Event:");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.ob, ObChoice::Cycle, "Program cycle");
                        ui.selectable_value(&mut self.ob, ObChoice::Startup, "Startup");
                        ui.selectable_value(&mut self.ob, ObChoice::Cyclic, "Cyclic interrupt");
                    });
                    ui.end_row();
                    if self.ob == ObChoice::Cyclic {
                        ui.label("Interval:");
                        ui.add(egui::DragValue::new(&mut self.interval_ms).range(1..=60_000).suffix(" ms"));
                        ui.end_row();
                        ui.label("Phase offset:");
                        ui.add(egui::DragValue::new(&mut self.phase_ms).range(0..=59_999).suffix(" ms"));
                        ui.end_row();
                    }
                }
                BlockType::Db => {
                    ui.label("Type:");
                    egui::ComboBox::from_id_salt("db_type").selected_text(self.db.label()).show_ui(ui, |ui| {
                        let types = p.udts.iter().map(|u| DbChoice::OfType(u.name.clone()));
                        let fbs = p.blocks.iter().filter(|b| b.block_type() == BlockType::Fb).map(|b| b.name.clone());
                        let fbs = fbs.chain(validate_std_fbs()).map(DbChoice::Instance);
                        for c in std::iter::once(DbChoice::Global).chain(types).chain(fbs) {
                            let text = c.label();
                            ui.selectable_value(&mut self.db, c, text);
                        }
                    });
                    ui.end_row();
                }
                _ => {}
            }
            if self.ty != BlockType::Db {
                ui.label("Language:");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.language, Language::Lad, "LAD (ladder)");
                    ui.selectable_value(&mut self.language, Language::St, "SCL/ST (structured text)");
                });
                ui.end_row();
            }
            ui.label("Number:");
            ui.horizontal(|ui| {
                ui.add_enabled(!self.auto_number, egui::DragValue::new(&mut self.number).range(1..=u16::MAX));
                if ui.checkbox(&mut self.auto_number, "Automatic").changed() {
                    self.refresh(p);
                }
            });
            ui.end_row();
        });
        if (self.ty, self.ob, self.db.clone()) != before {
            self.refresh(p);
        }
    }
}

fn validate_std_fbs() -> impl Iterator<Item = String> {
    ["TON", "TOF", "TP", "CTU", "CTD"].into_iter().map(String::from)
}

/// Shows the open dialog, if any. A dialog closes by returning `None` from its arm.
pub fn show(ctx: &egui::Context, app: &mut App) {
    let Some(mut dialog) = app.dialog.take() else { return };
    let mut keep = true;
    let modal = Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
        ui.set_max_width(560.0);
        match &mut dialog {
            Dialog::NewProject { name, device } => {
                ui.heading("New project");
                ui.add_space(6.0);
                egui::Grid::new("np").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Project name:");
                    ui.text_edit_singleline(name);
                    ui.end_row();
                    ui.label("Target device:");
                    egui::ComboBox::from_id_salt("np_dev").selected_text(device.label()).show_ui(ui, |ui| {
                        for d in Device::ALL {
                            ui.selectable_value(device, d, d.label());
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(8.0);
                let ok = !name.trim().is_empty();
                if buttons(ui, "Create", ok, &mut keep) {
                    let p = Pending::NewProject { name: name.trim().to_string(), device: *device };
                    keep = false;
                    app.request(p);
                }
            }
            Dialog::NewBlock(nb) => {
                ui.heading("Add new block");
                ui.add_space(6.0);
                nb.ui(ui, &app.project);
                ui.add_space(8.0);
                let problem = nb.problem(&app.project);
                if let Some(p) = &problem {
                    ui.label(RichText::new(p).color(crate::style::palette(ui).error));
                }
                if buttons(ui, "OK", problem.is_none(), &mut keep) {
                    let id = nb.create(&mut app.project);
                    app.mark_discrete();
                    app.open_tab(Tab::Block(id));
                    keep = false;
                }
            }
            Dialog::NewTpo(d) => {
                ui.heading("Add new technology object");
                ui.add_space(6.0);
                d.ui(ui, &app.project);
                ui.add_space(8.0);
                let problem = d.problem(&app.project);
                if let Some(p) = &problem {
                    ui.label(RichText::new(p).color(crate::style::palette(ui).error));
                }
                if buttons(ui, "OK", problem.is_none(), &mut keep) {
                    let id = app.project.add_block(&d.name, d.number, BlockKind::Db(DataBlock::instance(d.ty.fb_name())));
                    // A new LED string or serial object takes the one channel of its kind
                    // that no other object uses.
                    if matches!(d.ty, plc_core::tpo::TpoType::NeoPixel | plc_core::tpo::TpoType::Serial) {
                        use plc_core::io::IoMode;
                        let p = &app.project;
                        let free: Vec<u8> = p
                            .io
                            .iter()
                            .filter(|c| match c.mode {
                                IoMode::NeoPixel => d.ty == plc_core::tpo::TpoType::NeoPixel && p.neopixels_on(c.gpio).is_empty(),
                                IoMode::Serial { .. } => d.ty == plc_core::tpo::TpoType::Serial && p.serials_on(c.gpio).is_empty(),
                                _ => false,
                            })
                            .map(|c| c.gpio)
                            .collect();
                        if let ([g], Some(b)) = (free.as_slice(), app.project.block_mut(id))
                            && let BlockKind::Db(DataBlock::Instance { start, .. }) = &mut b.kind
                        {
                            start.push(StartValue { name: "Pin".into(), value: g.to_string() });
                        }
                    }
                    app.mark_discrete();
                    app.open_tab(Tab::Block(id));
                    keep = false;
                }
            }
            Dialog::LibraryConflict { lib, name, conflicts } => {
                ui.heading("Replace project items?");
                ui.label(format!(
                    "The project already has {} with different content from the library:",
                    if conflicts.len() == 1 { "an item" } else { "items" }
                ));
                for c in conflicts.iter() {
                    ui.label(RichText::new(format!("• {c}")).monospace());
                }
                ui.label(RichText::new("Replacing keeps their block numbers. You can undo it with Ctrl+Z.").weak());
                ui.add_space(8.0);
                if buttons(ui, "Replace", true, &mut keep) {
                    let a = crate::library::LibAction::CopyToProject { lib: *lib, name: name.clone(), replace: true };
                    keep = false;
                    app.library_action(a);
                }
            }
            Dialog::Rename { tab, old, name } => {
                ui.heading(format!("Rename '{old}'"));
                ui.add_space(6.0);
                let r = ui.text_edit_singleline(name);
                if ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                let tool = matches!(tab, Tab::Watch(_) | Tab::Trend(_));
                if !tool {
                    ui.label(RichText::new("Calls, instance DBs, types and \"quoted\" references are updated too.").weak());
                }
                let taken = !name.trim().eq_ignore_ascii_case(old)
                    && if tool {
                        app.project.watch_tables.iter().any(|t| t.name.eq_ignore_ascii_case(name.trim()))
                            || app.project.trends.iter().any(|t| t.name.eq_ignore_ascii_case(name.trim()))
                    } else {
                        app.project.block_by_name(name).is_some() || app.project.udt_by_name(name).is_some()
                    };
                let problem = if tool && name.trim().is_empty() {
                    Some("Enter a name.")
                } else if !tool && !is_identifier(name) {
                    Some("Not a valid name.")
                } else if taken {
                    Some("That name is already used.")
                } else {
                    None
                };
                if let Some(p) = problem {
                    ui.label(RichText::new(p).color(crate::style::palette(ui).error));
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (buttons(ui, "Rename", problem.is_none(), &mut keep) || enter && problem.is_none()) && name != old {
                    match *tab {
                        Tab::Watch(id) => {
                            if let Some(t) = app.project.watch_table_mut(id) {
                                t.name = name.trim().into();
                            }
                        }
                        Tab::Trend(id) => {
                            if let Some(t) = app.project.trend_mut(id) {
                                t.name = name.trim().into();
                            }
                        }
                        _ => app.project.rename(old, name),
                    }
                    app.mark_discrete();
                    keep = false;
                } else if enter && name == old {
                    keep = false;
                }
            }
            Dialog::ConfirmDelete(tab) => {
                let title = app.tab_title(*tab);
                ui.heading(format!("Delete {title}?"));
                ui.label("You can undo this with Ctrl+Z.");
                ui.add_space(8.0);
                if buttons(ui, "Delete", true, &mut keep) {
                    match *tab {
                        Tab::Block(id) => app.project.blocks.retain(|b| b.id != id),
                        Tab::Udt(id) => app.project.udts.retain(|u| u.id != id),
                        Tab::Watch(id) => app.project.watch_tables.retain(|t| t.id != id),
                        Tab::Trend(id) => app.project.trends.retain(|t| t.id != id),
                        _ => {}
                    }
                    app.mark_discrete();
                    keep = false;
                }
            }
            Dialog::Discard(p) => {
                ui.heading("Unsaved changes");
                ui.label(format!("'{}' has changes that are not saved.", app.project.name));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        keep = false;
                        if app.save(false) {
                            app.run_pending(p.clone());
                        }
                    }
                    if ui.button("Don't save").clicked() {
                        keep = false;
                        app.run_pending(p.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        keep = false;
                    }
                });
            }
            Dialog::LeftOut(what) => {
                ui.heading("Type the passwords again");
                ui.label("Passwords and PINs are not stored on the Raspberry Pi. Before you download this project again, set:");
                for w in what.iter() {
                    ui.label(format!("•  {w}"));
                }
                ui.add_space(8.0);
                if ui.button("OK").clicked() {
                    keep = false;
                }
            }
            Dialog::RecentGone(path) => {
                ui.heading("Project not found");
                ui.label(format!("{} isn't there. It was moved, renamed or deleted, or its drive isn't connected.", path.display()));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Remove from the list").clicked() {
                        app.recent.remove(path);
                        keep = false;
                    }
                    if ui.button("Keep it").clicked() {
                        keep = false;
                    }
                });
            }
            Dialog::Error(msg) => {
                ui.heading("Error");
                ui.label(msg.as_str());
                ui.add_space(8.0);
                if ui.button("OK").clicked() {
                    keep = false;
                }
            }
            Dialog::About => {
                ui.heading("RhubarbPi Studio");
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("A ladder and structured text IDE for Raspberry Pi and Raspberry Pi Pico PLCs.");
                ui.label(RichText::new("Ladder and ST editors, a simulator, device runtimes, online monitoring, technology objects and global libraries.").weak());
                ui.add_space(8.0);
                if ui.button("Close").clicked() {
                    keep = false;
                }
            }
            Dialog::Shortcuts => {
                ui.heading("Keyboard shortcuts");
                egui::Grid::new("keys").num_columns(2).striped(true).show(ui, |ui| {
                    for (k, what) in crate::help::topics::SHORTCUTS {
                        ui.monospace(*k);
                        ui.label(*what);
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                if ui.button("Close").clicked() {
                    keep = false;
                }
            }
        }
    });
    if modal.should_close() {
        keep = false;
    }
    if keep && app.dialog.is_none() {
        app.dialog = Some(dialog);
    }
}

/// OK/Cancel row. Returns true when OK was clicked; Cancel clears `keep`.
fn buttons(ui: &mut egui::Ui, ok: &str, enabled: bool, keep: &mut bool) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        clicked = ui.add_enabled(enabled, egui::Button::new(ok)).clicked();
        if ui.button("Cancel").clicked() {
            *keep = false;
        }
    });
    clicked
}
