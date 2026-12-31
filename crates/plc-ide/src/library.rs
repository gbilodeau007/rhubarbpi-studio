//! The Libraries panel: global `.pilib` libraries of blocks and data types, shared
//! between projects. Which libraries are open is remembered between sessions.

use crate::app::{App, Tab};
use crate::dialogs::Dialog;
use egui::RichText;
use plc_core::library::{Library, LIBRARY_EXTENSION};
use plc_core::{BlockKind, BlockType, DataBlock};
use std::path::{Path, PathBuf};

/// The list of open libraries.
const LIST_FILE: &str = "libraries.txt";

pub struct OpenLibrary {
    pub path: PathBuf,
    pub lib: Library,
}

/// What the user asked for in the panel or the project tree.
#[derive(Debug, Clone, PartialEq)]
pub enum LibAction {
    /// Create a library file; then add a project item to it, if given.
    New { then_add: Option<String> },
    Open,
    Close(usize),
    /// Store a project block or data type (and what it needs) in a library.
    AddFromProject { lib: usize, name: String },
    /// Copy a library item (and what it needs) into the project.
    CopyToProject { lib: usize, name: String, replace: bool },
    Remove { lib: usize, name: String },
}

/// A file in the IDE's configuration folder.
pub fn config_file(name: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))?;
    Some(base.join("rhubarbpi-studio").join(name))
}

/// The libraries open in the last session (those that still load).
pub fn load_open_libraries() -> Vec<OpenLibrary> {
    let Some(file) = config_file(LIST_FILE) else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let path = PathBuf::from(l.trim());
            Library::load(&path).ok().map(|lib| OpenLibrary { path, lib })
        })
        .collect()
}

pub fn remember_open_libraries(libs: &[OpenLibrary]) {
    let Some(file) = config_file(LIST_FILE) else { return };
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let text: String = libs.iter().map(|l| format!("{}\n", l.path.display())).collect();
    let _ = std::fs::write(file, text);
}

fn kind_label(b: &plc_core::Block) -> String {
    match &b.kind {
        BlockKind::Db(db) => match db {
            DataBlock::Global { .. } => "DB".into(),
            DataBlock::OfType { udt, .. } => format!("DB of {udt}"),
            DataBlock::Instance { fb, .. } => match db.tpo() {
                Some(t) => format!("TPO {}", t.short_name()),
                None => format!("iDB {fb}"),
            },
        },
        _ => {
            let lang = b.code().map_or("", |c| c.body.language().label());
            format!("{} · {lang}", b.block_type().prefix())
        }
    }
}

fn icon(b: &plc_core::Block) -> &'static str {
    match b.block_type() {
        BlockType::Ob => "⚙",
        BlockType::Fb => "▣",
        BlockType::Fc => "▢",
        BlockType::Db if matches!(&b.kind, BlockKind::Db(db) if db.tpo().is_some()) => "⚙",
        BlockType::Db => "🗄",
    }
}

/// The panel. Returns what to do, if anything.
pub fn panel(ui: &mut egui::Ui, app: &App) -> Option<LibAction> {
    let mut act = None;
    let pal = crate::style::palette(ui);
    ui.horizontal(|ui| {
        ui.heading("Libraries");
    });
    ui.label(RichText::new("Global libraries: blocks and data types to reuse in any project.").weak().small());
    ui.horizontal(|ui| {
        if ui.button("➕ New…").on_hover_text("Create a library file").clicked() {
            act = Some(LibAction::New { then_add: None });
        }
        if ui.button("📂 Open…").on_hover_text("Open a library file").clicked() {
            act = Some(LibAction::Open);
        }
    });
    ui.separator();
    if app.libraries.is_empty() {
        ui.label(RichText::new("No library open. Create one, then right-click a block or data type in the project tree and choose Add to library.").weak());
        return act;
    }
    egui::ScrollArea::vertical().id_salt("libs").auto_shrink([false, false]).show(ui, |ui| {
        for (i, l) in app.libraries.iter().enumerate() {
            let n = l.lib.udts.len() + l.lib.blocks.len();
            let header = egui::CollapsingHeader::new(RichText::new(format!("📚 {}", l.lib.name)).strong())
                .id_salt(("lib", i, l.path.display().to_string()))
                .default_open(true)
                .show(ui, |ui| {
                    ui.label(RichText::new(format!("{} · {n} items", l.path.display())).weak().small());
                    // Store a project item.
                    let mut names: Vec<String> = app.project.udts.iter().map(|u| u.name.clone()).chain(app.project.blocks.iter().map(|b| b.name.clone())).collect();
                    names.sort_by_key(|n| n.to_lowercase());
                    egui::ComboBox::from_id_salt(("lib_add", i)).selected_text("➕ Add from project…").width(220.0).show_ui(ui, |ui| {
                        for name in names {
                            if ui.selectable_label(false, &name).clicked() {
                                act = Some(LibAction::AddFromProject { lib: i, name });
                            }
                        }
                    });
                    ui.add_space(4.0);
                    if n == 0 {
                        ui.label(RichText::new("Empty.").weak());
                    }
                    let mut items: Vec<(u8, String, String, &str)> = Vec::new();
                    for u in &l.lib.udts {
                        items.push((0, u.name.clone(), "UDT".into(), "🔣"));
                    }
                    for b in &l.lib.blocks {
                        let order = match b.block_type() {
                            BlockType::Ob => 1,
                            BlockType::Fb => 2,
                            BlockType::Fc => 3,
                            BlockType::Db => 4,
                        };
                        items.push((order, b.name.clone(), kind_label(b), icon(b)));
                    }
                    items.sort_by_key(|a| (a.0, a.1.to_lowercase()));
                    egui::Grid::new(("lib_items", i)).num_columns(3).striped(true).spacing([8.0, 2.0]).show(ui, |ui| {
                        for (_, name, kind, icon) in items {
                            let needs = l.lib.needs(&name);
                            let mut tip = kind.clone();
                            if !needs.is_empty() {
                                tip.push_str(&format!("\nNeeds: {}", needs.join(", ")));
                            }
                            let used = l.lib.used_by(&name);
                            if !used.is_empty() {
                                tip.push_str(&format!("\nUsed by: {}", used.join(", ")));
                            }
                            let in_project = app.project.block_by_name(&name).is_some() || app.project.udt_by_name(&name).is_some();
                            let label = ui.label(format!("{icon} {name}")).on_hover_text(tip);
                            label.context_menu(|ui| {
                                if ui.button("Remove from library").clicked() {
                                    act = Some(LibAction::Remove { lib: i, name: name.clone() });
                                }
                            });
                            ui.label(RichText::new(&kind).small().color(pal.muted));
                            let hint = if needs.is_empty() {
                                "Copy into the project".to_string()
                            } else {
                                format!("Copy into the project, with {}", needs.join(", "))
                            };
                            let text = if in_project { "⟳ Update" } else { "➕ Add" };
                            if ui.small_button(text).on_hover_text(hint).clicked() {
                                act = Some(LibAction::CopyToProject { lib: i, name: name.clone(), replace: false });
                            }
                            ui.end_row();
                        }
                    });
                });
            header.header_response.context_menu(|ui| {
                if ui.button("Close library").clicked() {
                    act = Some(LibAction::Close(i));
                }
            });
        }
    });
    act
}

fn pick_new_path(name_hint: &str) -> Option<PathBuf> {
    let mut p = rfd::FileDialog::new()
        .add_filter("RhubarbPi library", &[LIBRARY_EXTENSION])
        .set_file_name(format!("{name_hint}.{LIBRARY_EXTENSION}"))
        .save_file()?;
    if p.extension().is_none() {
        p.set_extension(LIBRARY_EXTENSION);
    }
    Some(p)
}

fn stem(path: &Path) -> String {
    path.file_stem().map_or("Library".into(), |s| s.to_string_lossy().into_owned())
}

impl App {
    /// Opens a library file in the Libraries panel (or reloads it, if it is open).
    pub fn open_library(&mut self, path: PathBuf) {
        match Library::load(&path) {
            Ok(lib) => {
                self.libraries.retain(|l| l.path != path);
                self.set_status(format!("Opened library {}", lib.name));
                self.libraries.push(OpenLibrary { path, lib });
                self.show_libraries = true;
                remember_open_libraries(&self.libraries);
            }
            Err(e) => self.dialog = Some(Dialog::Error(format!("Could not open {}:\n{e}", path.display()))),
        }
    }

    pub fn library_action(&mut self, a: LibAction) {
        match a {
            LibAction::New { then_add } => {
                let Some(path) = pick_new_path("My_library") else { return };
                let lib = Library::new(&stem(&path));
                if let Err(e) = lib.save(&path) {
                    self.dialog = Some(Dialog::Error(format!("Could not create {}:\n{e}", path.display())));
                    return;
                }
                self.libraries.retain(|l| l.path != path);
                self.libraries.push(OpenLibrary { path, lib });
                self.show_libraries = true;
                remember_open_libraries(&self.libraries);
                let i = self.libraries.len() - 1;
                self.set_status(format!("Created library {}", self.libraries[i].lib.name));
                if let Some(name) = then_add {
                    self.library_action(LibAction::AddFromProject { lib: i, name });
                }
            }
            LibAction::Open => {
                let Some(path) = rfd::FileDialog::new().add_filter("RhubarbPi library", &[LIBRARY_EXTENSION]).pick_file() else { return };
                self.open_library(path);
            }
            LibAction::Close(i) => {
                if i < self.libraries.len() {
                    self.libraries.remove(i);
                    remember_open_libraries(&self.libraries);
                }
            }
            LibAction::AddFromProject { lib, name } => {
                let Some(l) = self.libraries.get_mut(lib) else { return };
                let mut updated = l.lib.clone();
                match updated.add_from(&self.project, &name) {
                    Ok(names) => match updated.save(&l.path) {
                        Ok(()) => {
                            l.lib = updated;
                            let extra = names.len() - 1;
                            let msg = if extra == 0 {
                                format!("Added \"{name}\" to library {}", l.lib.name)
                            } else {
                                format!("Added \"{name}\" and {} to library {}", names[1..].join(", "), l.lib.name)
                            };
                            self.show_libraries = true;
                            self.set_status(msg);
                        }
                        Err(e) => self.dialog = Some(Dialog::Error(format!("Could not save {}:\n{e}", l.path.display()))),
                    },
                    Err(e) => self.dialog = Some(Dialog::Error(e)),
                }
            }
            LibAction::CopyToProject { lib, name, replace } => {
                let Some(l) = self.libraries.get(lib) else { return };
                let lib_name = l.lib.name.clone();
                let result = l.lib.copy_into(&mut self.project, &name, replace);
                match result {
                    Ok(plan) => {
                        self.mark_discrete();
                        let changed = plan.add.len() + plan.conflicts.len();
                        let msg = if changed == 0 {
                            format!("\"{name}\" is already in the project, unchanged")
                        } else {
                            let mut m = format!("Copied \"{name}\" from library {lib_name}");
                            let others: Vec<&String> = plan.add.iter().chain(&plan.conflicts).filter(|n| **n != name).collect();
                            if !others.is_empty() {
                                m.push_str(&format!(", with {}", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
                            }
                            m
                        };
                        self.set_status(msg);
                        if let Some(id) = self.project.block_by_name(&name).map(|b| b.id) {
                            self.open_tab(Tab::Block(id));
                        } else if let Some(id) = self.project.udt_by_name(&name).map(|u| u.id) {
                            self.open_tab(Tab::Udt(id));
                        }
                    }
                    Err(conflicts) => self.dialog = Some(Dialog::LibraryConflict { lib, name, conflicts }),
                }
            }
            LibAction::Remove { lib, name } => {
                let Some(l) = self.libraries.get_mut(lib) else { return };
                let mut updated = l.lib.clone();
                updated.remove(&name);
                match updated.save(&l.path) {
                    Ok(()) => {
                        l.lib = updated;
                        let msg = format!("Removed \"{name}\" from library {}", l.lib.name);
                        self.set_status(msg);
                    }
                    Err(e) => self.dialog = Some(Dialog::Error(format!("Could not save {}:\n{e}", l.path.display()))),
                }
            }
        }
    }
}
