//! Top-level window: menu, toolbar, project tree, editor tabs and the inspector.

use crate::dialogs::{self, Dialog};
use crate::editors::{self, EditCtx, EditorState};
use crate::help::{self, Help};
use crate::history::History;
use crate::device::{self, DeviceAction, DeviceLink};
use crate::online::{Online, Snapshot, View};
use crate::recent::{self, Recent};
use crate::trend::{TrendCmd, TrendRun};
use crate::sim::{self, Sim, SimAction};
use crate::tree;
use egui::{Key, KeyboardShortcut, Modifiers, RichText};
use plc_core::io::Device;
use plc_core::validate::{self, Diagnostic, Location, Severity};
use plc_core::{Id, Project, PROJECT_EXTENSION};
use std::collections::HashMap;
use std::path::PathBuf;

/// What an editor tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Block(Id),
    Udt(Id),
    Tags,
    Io,
    Profinet,
    Settings,
    Watch(Id),
    Trend(Id),
}

/// Where online values come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Sim,
    Device,
}

/// A command that may discard unsaved changes, and so needs confirmation first.
#[derive(Debug, Clone, PartialEq)]
pub enum Pending {
    NewProject { name: String, device: Device },
    Example,
    Open(PathBuf),
    /// A project read from a device, and the passwords left out of it.
    Uploaded(Box<Project>, Vec<String>),
    Quit,
}

pub struct App {
    pub project: Project,
    path: Option<PathBuf>,
    /// The project as last saved or loaded, to tell whether there are unsaved changes.
    saved: Project,
    history: History,
    tabs: Vec<Tab>,
    active: Option<Tab>,
    diags: Vec<Diagnostic>,
    checked: Option<Project>,
    pub editor_state: HashMap<Tab, EditorState>,
    help: Help,
    /// The item just clicked in the project tree, until something else is clicked or
    /// typed: F1 then is about it, not about the editor it opened.
    pub tree_pick: Option<Tab>,
    pub dialog: Option<Dialog>,
    /// The project came from a device and was never saved.
    uploaded: bool,
    status: String,
    allow_close: bool,
    title: String,
    show_inspector: bool,
    /// Set when this frame's edit is a structural command (its own undo step).
    discrete: bool,
    quit_requested: bool,
    /// The running simulation, if any.
    pub sim: Option<Sim>,
    /// Show live values and power flow in the editors while simulating.
    pub monitor: bool,
    /// The device panel and its connection, when open.
    device: Option<DeviceLink>,
    device_start_after: bool,
    /// The project last compiled for the device, with its image id and program.
    device_build: Option<(Project, Option<(u32, plc_compiler::Compiled)>)>,
    /// Device memory, while the device runs this project's program.
    device_snap: Option<Snapshot>,
    /// The connected Raspberry Pi's Profinet IO device states.
    device_pn: Option<editors::profinet::PnView>,
    device_label: String,
    /// The current (or last) trend recording, and where its samples come from.
    trend_run: Option<TrendRun>,
    trend_source: Option<Source>,
    trend_error: Option<String>,
    /// Last failed watch table write.
    write_error: Option<String>,
    /// Open global libraries, and whether their panel is shown.
    pub libraries: Vec<crate::library::OpenLibrary>,
    pub show_libraries: bool,
    /// The projects opened or saved last.
    pub recent: Recent,
    /// The project tree, and the panels on the right (simulation, device, libraries),
    /// folded away to give the editor more room. They keep running while folded.
    left_collapsed: bool,
    right_collapsed: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, path: Option<PathBuf>) -> Self {
        let mut app = Self::with_project(plc_core::example::example_project(), None);
        app.libraries = crate::library::load_open_libraries();
        app.recent = Recent::load();
        app.status = "Loaded the example project. Use Project ▸ New to start your own.".into();
        if let Some(path) = path {
            app.open_file(path);
        }
        crate::open_files::set_context(&cc.egui_ctx);
        app
    }

    /// Opens a file given on the command line or by the system (a double-click in the
    /// file manager): a library in the Libraries panel, anything else as the project.
    pub fn open_file(&mut self, path: PathBuf) {
        let is_library = path.extension().is_some_and(|e| e.eq_ignore_ascii_case(plc_core::library::LIBRARY_EXTENSION));
        if is_library {
            self.open_library(path);
        } else {
            self.request(Pending::Open(path));
        }
    }

    fn with_project(project: Project, path: Option<PathBuf>) -> Self {
        let main = project.blocks.first().map(|b| Tab::Block(b.id));
        App {
            saved: project.clone(),
            history: History::new(&project),
            tabs: main.into_iter().collect(),
            active: main,
            project,
            path,
            diags: Vec::new(),
            checked: None,
            editor_state: HashMap::new(),
            help: Help::default(),
            tree_pick: None,
            dialog: None,
            status: String::new(),
            allow_close: false,
            title: String::new(),
            show_inspector: true,
            discrete: false,
            quit_requested: false,
            sim: None,
            monitor: true,
            device: None,
            device_start_after: true,
            device_build: None,
            device_snap: None,
            device_pn: None,
            device_label: String::new(),
            trend_run: None,
            trend_source: None,
            trend_error: None,
            write_error: None,
            libraries: Vec::new(),
            show_libraries: false,
            recent: Recent::default(),
            left_collapsed: false,
            right_collapsed: false,
            uploaded: false,
        }
    }

    pub fn set_status(&mut self, s: String) {
        self.status = s;
    }

    fn replace_project(&mut self, project: Project, path: Option<PathBuf>) {
        let dialog = self.dialog.take();
        let libraries = std::mem::take(&mut self.libraries);
        let show_libraries = self.show_libraries;
        let help = std::mem::take(&mut self.help);
        let recent = std::mem::take(&mut self.recent);
        *self = Self::with_project(project, path);
        self.dialog = dialog;
        self.libraries = libraries;
        self.show_libraries = show_libraries;
        self.help = help;
        self.recent = recent;
    }

    pub fn dirty(&self) -> bool {
        self.uploaded || self.project != self.saved
    }

    /// Opens a project read from the device, asking first about unsaved changes.
    fn take_uploaded(&mut self) {
        // One question at a time.
        if self.dialog.is_some() {
            return;
        }
        let Some(data) = self.device.as_ref().and_then(|d| d.state.lock().unwrap().uploaded.take()) else { return };
        match plc_core::source::unpack(&data) {
            Ok((mut project, left_out)) => {
                // The address that works from here, not from where it was downloaded.
                project.connection = self.project.connection.clone();
                self.request(Pending::Uploaded(Box::new(project), left_out));
            }
            Err(e) => self.dialog = Some(Dialog::Error(format!("Could not open the project from the device:\n{e}"))),
        }
    }

    // ---- File commands -------------------------------------------------------------

    /// Runs `p` now if nothing is unsaved, otherwise asks first.
    pub fn request(&mut self, p: Pending) {
        if self.dirty() {
            self.dialog = Some(Dialog::Discard(p));
        } else {
            self.run_pending(p);
        }
    }

    pub fn run_pending(&mut self, p: Pending) {
        match p {
            Pending::NewProject { name, device } => {
                self.replace_project(Project::new(&name, device), None);
                self.status = format!("New project '{name}' for {}.", device.label());
            }
            Pending::Example => {
                self.replace_project(plc_core::example::example_project(), None);
                self.status = "Loaded the example project.".into();
            }
            Pending::Open(path) => self.open_path(path),
            Pending::Uploaded(project, left_out) => {
                // The device stays connected: it is the one this project runs on.
                let device = self.device.take();
                self.replace_project(*project, None);
                self.device = device;
                self.uploaded = true;
                self.status = format!("Opened '{}' from the Raspberry Pi. Save it to keep it.", self.project.name);
                if !left_out.is_empty() {
                    self.dialog = Some(Dialog::LeftOut(left_out));
                }
            }
            Pending::Quit => {
                self.allow_close = true;
                self.quit_requested = true;
            }
        }
    }

    fn open_path(&mut self, path: PathBuf) {
        match Project::load(&path) {
            Ok(p) => {
                self.recent.add(&path);
                self.replace_project(p, Some(path.clone()));
                self.status = format!("Opened {}", path.display());
            }
            Err(e) => self.dialog = Some(Dialog::Error(format!("Could not open {}:\n{e}", path.display()))),
        }
    }

    pub fn open_dialog(&mut self) {
        let picked = rfd::FileDialog::new().add_filter("RhubarbPi project", &[PROJECT_EXTENSION, "plcproj"]).pick_file();
        if let Some(path) = picked {
            self.request(Pending::Open(path));
        }
    }

    /// Opens a project of the recent list. When its file is gone, asks whether to take it
    /// off the list: it may only be on a drive that isn't connected now.
    fn open_recent(&mut self, path: PathBuf) {
        if path.is_file() {
            self.request(Pending::Open(path));
        } else {
            self.dialog = Some(Dialog::RecentGone(path));
        }
    }

    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        // Files aren't looked up here: one on a network drive could hold up the window.
        let mut open = None;
        let home = std::env::home_dir();
        for p in self.recent.paths() {
            let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
            let button = egui::Button::new(name).shortcut_text(recent::short_folder(p, home.as_deref()));
            if ui.add(button).on_hover_text(p.display().to_string()).clicked() {
                open = Some(p.clone());
            }
        }
        ui.separator();
        if ui.button("Clear this list").on_hover_text("The project files stay").clicked() {
            self.recent.clear();
        }
        if let Some(p) = open {
            self.open_recent(p);
        }
    }

    /// Saves to the current path, or asks for one. Returns whether the project was saved.
    pub fn save(&mut self, save_as: bool) -> bool {
        let path = match (&self.path, save_as) {
            // Projects from before the rename are saved under the new extension.
            (Some(p), false) => p.with_extension(PROJECT_EXTENSION),
            _ => {
                let file = format!("{}.{PROJECT_EXTENSION}", sanitize_file_name(&self.project.name));
                let Some(mut p) = rfd::FileDialog::new()
                    .add_filter("RhubarbPi project", &[PROJECT_EXTENSION])
                    .set_file_name(file)
                    .save_file()
                else {
                    return false;
                };
                if p.extension().is_none() {
                    p.set_extension(PROJECT_EXTENSION);
                }
                p
            }
        };
        match self.project.save(&path) {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.saved = self.project.clone();
                self.uploaded = false;
                self.recent.add(&path);
                self.path = Some(path);
                true
            }
            Err(e) => {
                self.dialog = Some(Dialog::Error(format!("Could not save {}:\n{e}", path.display())));
                false
            }
        }
    }

    // ---- Tabs ----------------------------------------------------------------------

    pub fn open_tab(&mut self, tab: Tab) {
        if !self.tabs.contains(&tab) {
            self.tabs.push(tab);
        }
        self.active = Some(tab);
    }

    pub fn tab_title(&self, tab: Tab) -> String {
        match tab {
            Tab::Block(id) => self.project.block(id).map_or("?".into(), |b| b.title()),
            Tab::Udt(id) => self.project.udt(id).map_or("?".into(), |u| format!("{} [UDT]", u.name)),
            Tab::Tags => "PLC tags".into(),
            Tab::Io => "Device configuration".into(),
            Tab::Profinet => "Profinet IO".into(),
            Tab::Settings => "Project properties".into(),
            Tab::Watch(id) => self.project.watch_tables.iter().find(|t| t.id == id).map_or("?".into(), |t| t.name.clone()),
            Tab::Trend(id) => self.project.trends.iter().find(|t| t.id == id).map_or("?".into(), |t| t.name.clone()),
        }
    }

    fn tab_exists(&self, tab: Tab) -> bool {
        match tab {
            Tab::Block(id) => self.project.block(id).is_some(),
            Tab::Udt(id) => self.project.udt(id).is_some(),
            Tab::Watch(id) => self.project.watch_tables.iter().any(|t| t.id == id),
            Tab::Trend(id) => self.project.trends.iter().any(|t| t.id == id),
            _ => true,
        }
    }

    /// Drops tabs whose block or UDT no longer exists (deleted, or undone).
    fn prune_tabs(&mut self) {
        let existing: Vec<Tab> = self.tabs.iter().copied().filter(|t| self.tab_exists(*t)).collect();
        self.tabs = existing;
        if self.active.is_some_and(|t| !self.tabs.contains(&t)) {
            self.active = self.tabs.last().copied();
        }
    }

    pub fn diags_for(&self, tab: Tab) -> Vec<Diagnostic> {
        self.diags.iter().filter(|d| location_tab(&d.location) == tab).cloned().collect()
    }

    pub fn active_tab(&self) -> Option<Tab> {
        self.active
    }

    pub fn has_errors(&self, tab: Tab) -> bool {
        self.diags.iter().any(|d| d.severity == Severity::Error && location_tab(&d.location) == tab)
    }

    pub fn counts(&self) -> (usize, usize) {
        let e = self.diags.iter().filter(|d| d.severity == Severity::Error).count();
        (e, self.diags.len() - e)
    }

    // ---- UI ------------------------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let text_focused = ctx.memory(|m| m.focused().is_some());
        let (save, save_as, open, new, compile) = ctx.input_mut(|i| {
            // Check Ctrl+Shift+S before Ctrl+S, which would also match it.
            let save_as = i.consume_shortcut(&sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::S));
            (
                i.consume_shortcut(&sc(Modifiers::COMMAND, Key::S)),
                save_as,
                i.consume_shortcut(&sc(Modifiers::COMMAND, Key::O)),
                i.consume_shortcut(&sc(Modifiers::COMMAND, Key::N)),
                i.consume_shortcut(&sc(Modifiers::COMMAND, Key::B)),
            )
        });
        if save_as {
            self.save(true);
        } else if save {
            self.save(false);
        }
        if open {
            self.open_dialog();
        }
        if new {
            self.dialog = Some(Dialog::new_project());
        }
        if compile {
            self.compile();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5)) {
            if self.sim.is_some() { self.stop_simulation() } else { self.download() }
        }
        // Dialogs are answered first; the help would open behind them.
        if self.dialog.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            self.help_on_selection();
        }
        // While a text field has focus, Ctrl+Z belongs to that field.
        if !text_focused {
            let (undo, redo) = ctx.input_mut(|i| {
                let redo = i.consume_shortcut(&sc(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z))
                    || i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Y));
                (i.consume_shortcut(&sc(Modifiers::COMMAND, Key::Z)), redo)
            });
            if undo {
                self.undo();
            }
            if redo {
                self.redo();
            }
        }
    }

    /// Opens the help at the topic of what is selected.
    fn help_on_selection(&mut self) {
        let tab = self.active;
        let topic = self
            .tree_pick
            .filter(|t| Some(*t) == tab)
            .and_then(|t| help::find::at_tree(&self.project, t))
            .unwrap_or_else(|| help::find::at_editor(&self.project, tab, tab.and_then(|t| self.editor_state.get(&t))));
        self.help.show_topic(&topic);
    }

    pub fn undo(&mut self) {
        if self.history.undo(&mut self.project) {
            self.status = "Undone.".into();
        }
    }

    pub fn redo(&mut self) {
        if self.history.redo(&mut self.project) {
            self.status = "Redone.".into();
        }
    }

    /// Checks the project and compiles it. Problems go to the inspector.
    pub fn compile(&mut self) -> Option<plc_compiler::Compiled> {
        self.diags = validate::check(&self.project);
        self.checked = Some(self.project.clone());
        let (e, w) = self.counts();
        if e > 0 {
            self.show_inspector = true;
            self.status = format!("Check finished: {e} error(s), {w} warning(s).");
            return None;
        }
        match plc_compiler::compile(&self.project) {
            Ok(c) => {
                self.status = format!(
                    "Compiled: {} instructions, {} bytes of data, {w} warning(s).",
                    c.program.code.len(),
                    c.program.stack_base - plc_vm::layout::DB_START
                );
                Some(c)
            }
            Err(errors) => {
                for ce in &errors {
                    let location = match ce.block {
                        Some(id) => Location::Block(id),
                        None if ce.detail.starts_with("tag") => Location::Tags,
                        None => Location::Project,
                    };
                    self.diags.push(Diagnostic { severity: Severity::Error, location, detail: ce.detail.clone(), message: ce.message.clone() });
                }
                self.show_inspector = true;
                self.status = format!("Compile failed: {} error(s).", errors.len());
                None
            }
        }
    }

    /// Compiles and loads the program into the simulator, starting it if needed.
    pub fn download(&mut self) {
        let Some(c) = self.compile() else { return };
        match &mut self.sim {
            Some(s) => {
                s.reload(c, &self.project);
                self.status = "Downloaded to the simulator; cold restart.".into();
            }
            None => {
                self.sim = Some(Sim::new(c, &self.project));
                self.status = "Simulation started.".into();
            }
        }
    }

    pub fn stop_simulation(&mut self) {
        self.sim = None;
        self.status = "Simulation closed.".into();
    }

    pub fn open_device(&mut self, ctx: &egui::Context) {
        if self.device.is_none() {
            self.device = Some(DeviceLink::new(ctx.clone()));
        }
    }

    /// Checksum of the image the project compiles to, recomputed when it changes.
    fn local_image_id(&mut self) -> Option<u32> {
        if self.device_build.as_ref().is_none_or(|(p, _)| !p.same_program(&self.project)) {
            let build = plc_compiler::compile(&self.project).ok().and_then(|c| {
                let img = plc_compiler::build_image(&self.project, &c).ok()?;
                Some((plc_vm::image::checksum(&img.encode()), c))
            });
            self.device_build = Some((self.project.clone(), build));
        }
        self.device_build.as_ref().unwrap().1.as_ref().map(|(id, _)| *id)
    }

    /// Whether the connected device runs the program this project compiles to.
    fn device_matches(&mut self) -> bool {
        let Some(link) = &self.device else { return false };
        if !link.connected() {
            return false;
        }
        let pid = link.program_id();
        pid.is_some() && pid == self.local_image_id()
    }

    /// Where online values come from now: the device when it runs this project's
    /// program, otherwise the simulation.
    pub fn source(&self) -> Option<Source> {
        let device = self.device_snap.is_some();
        if device {
            Some(Source::Device)
        } else if self.sim.is_some() {
            Some(Source::Sim)
        } else {
            None
        }
    }

    pub fn trend_recording(&self, id: Id) -> bool {
        self.trend_run.as_ref().is_some_and(|r| r.trend == id && r.active())
    }

    /// Once per frame: keeps device monitoring, snapshots and trend samples flowing.
    fn refresh_online(&mut self) {
        let matches = self.device_matches();
        if let Some(link) = &self.device {
            let bytes = matches.then(|| self.device_build.as_ref().and_then(|(_, b)| b.as_ref()).map(|(_, c)| c.program.stack_base)).flatten();
            let mut st = link.state.lock().unwrap();
            st.monitor = bytes;
            if let Some(snap) = st.snapshot.take() {
                self.device_snap = Some(snap);
            }
            if let Some(e) = st.write_error.take() {
                self.write_error = Some(e);
            }
            self.device_label = st.target.as_ref().map_or("device".into(), |t| format!("device {}", t.describe()));
            self.device_pn = st.profinet.clone().map(|online| editors::profinet::PnView { online, same_program: matches });
        } else {
            self.device_pn = None;
        }
        let id = self.device_build.as_ref().and_then(|(_, b)| b.as_ref()).map(|(id, _)| *id);
        if !matches || self.device_snap.as_ref().is_some_and(|s| Some(s.program) != id) {
            self.device_snap = None;
        }

        // Trend samples.
        let Some(run) = &mut self.trend_run else { return };
        if !run.active() {
            return;
        }
        match self.trend_source {
            Some(Source::Sim) => match &mut self.sim {
                Some(sim) => {
                    for smp in std::mem::take(&mut sim.samples) {
                        run.push(&smp);
                    }
                }
                None => run.state = crate::trend::RunState::Stopped,
            },
            Some(Source::Device) => match self.device.as_ref().filter(|l| l.connected()) {
                Some(link) => {
                    let (samples, lost) = {
                        let mut st = link.state.lock().unwrap();
                        (std::mem::take(&mut st.samples), std::mem::take(&mut st.samples_lost))
                    };
                    run.lost |= lost;
                    for smp in &samples {
                        run.push(smp);
                    }
                }
                None => run.state = crate::trend::RunState::Stopped,
            },
            None => {}
        }
        if !run.active() {
            self.stop_sampling();
        }
    }

    fn stop_sampling(&mut self) {
        match self.trend_source.take() {
            Some(Source::Sim) => {
                if let Some(sim) = &mut self.sim {
                    sim.probe.clear();
                    sim.samples.clear();
                }
            }
            Some(Source::Device) => {
                if let Some(link) = &self.device {
                    link.sample(Vec::new());
                }
            }
            None => {}
        }
    }

    fn trend_cmd(&mut self, cmd: TrendCmd) {
        self.trend_error = None;
        if let Some(run) = &mut self.trend_run
            && run.active()
        {
            run.state = crate::trend::RunState::Stopped;
        }
        self.stop_sampling();
        let TrendCmd::Start(id) = cmd else { return };
        let Some(mut cfg) = self.project.trends.iter().find(|t| t.id == id).cloned() else { return };
        // Empty rows (a tag just added, or one cleared) are left out of the recording.
        cfg.tags.retain(|t| !t.trim().is_empty());
        if cfg.tags.is_empty() {
            self.trend_error = Some("Enter at least one tag to record.".into());
            return;
        }
        let mut operands: Vec<String> = cfg.tags.clone();
        if let plc_core::TrendTrigger::OnTag { operand, .. } = &cfg.trigger {
            operands.push(operand.clone());
        }
        let source = self.source();
        let resolved: Result<Vec<_>, String> = {
            let Some(view) = self.live_view() else {
                self.trend_error = Some("Not online: start the simulation or connect to the device.".into());
                return;
            };
            operands.iter().map(|o| view.point(o).map_err(|e| format!("{}: {e}", o.trim()))).collect()
        };
        let points = match resolved {
            Ok(p) => p,
            Err(e) => {
                self.trend_error = Some(e);
                return;
            }
        };
        let types = points.iter().map(|p| p.ctype.clone()).collect();
        let raw: Vec<(u32, plc_vm::Ty)> = points.iter().map(|p| (p.addr, p.ty)).collect();
        let label = match source {
            Some(Source::Device) => {
                if let Some(link) = &self.device {
                    link.sample(raw);
                }
                self.device_label.clone()
            }
            _ => {
                if let Some(sim) = &mut self.sim {
                    sim.samples.clear();
                    sim.probe = raw;
                }
                "simulation".to_string()
            }
        };
        self.trend_source = source;
        self.trend_run = Some(TrendRun::new(cfg, types, label));
    }

    /// Online access to the program, from the device or the simulation.
    fn live_view(&self) -> Option<View<'_>> {
        live_view(&self.device_build, &self.device_snap, &self.device_label, &self.sim)
    }

    fn apply_writes(&mut self, writes: Vec<(String, String)>) {
        for (operand, text) in writes {
            let source = self.source();
            let prepared = match self.live_view() {
                Some(v) => v.prepare_write(&operand, &text),
                None => Err("not online".into()),
            };
            let r = prepared.and_then(|(addr, ty, raw)| match source {
                Some(Source::Device) => {
                    if let Some(link) = &self.device {
                        link.write_value(addr, ty, raw, &operand);
                    }
                    Ok(())
                }
                _ => match &mut self.sim {
                    Some(sim) => sim.plc.vm.write(ty, addr, raw).map_err(|e| e.to_string()),
                    None => Err("not online".into()),
                },
            });
            self.write_error = r.err().map(|e| format!("Cannot write {}: {e}", operand.trim()));
        }
    }

    fn device_action(&mut self, a: DeviceAction) {
        match a {
            DeviceAction::Upload => {
                if let Some(d) = &self.device {
                    d.upload();
                }
            }
            DeviceAction::OpenProfinet => self.open_tab(Tab::Profinet),
            DeviceAction::Close => {
                if let Some(d) = &self.device {
                    d.disconnect();
                }
                self.device = None;
            }
            DeviceAction::Download(start) => {
                let Some(c) = self.compile() else { return };
                match plc_compiler::build_image(&self.project, &c) {
                    Ok(img) => {
                        if let Some(d) = &self.device {
                            if img.web.is_some()
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::web_server_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            if img.opcua.is_some()
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::opcua_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            if (img.modbus_server.is_some() || !img.modbus_clients.is_empty())
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::modbus_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            if (!img.rtu_masters.is_empty() || !img.rtu_slaves.is_empty())
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::rtu_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            if !img.logix_clients.is_empty()
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::logix_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            if img.enip.is_some()
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::enip_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            if img.pndev.is_some()
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::pn_device_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            if !img.csv.is_empty()
                                && let Some(problem) = d.info().as_ref().and_then(crate::device::csv_problem)
                            {
                                self.status = problem;
                                return;
                            }
                            // A Raspberry Pi keeps the project too, without its passwords.
                            let source = (img.family == plc_vm::image::Family::RaspberryPi).then(|| plc_core::source::pack(&self.project).ok()).flatten();
                            d.download(img.encode(), source, start);
                            self.status = "Download sent to the device; see the Device panel.".into();
                        }
                    }
                    Err(e) => self.status = format!("Cannot build the program image: {e}"),
                }
            }
            DeviceAction::UpdateRuntime => self.update_runtime(),
            DeviceAction::Show(f) => {
                if let Some(c) = self.compile()
                    && let Some((id, loc)) = c.debug.locate(f.pc) {
                        self.sim_action(SimAction::Open(Tab::Block(id), Some(loc)));
                    }
            }
        }
    }

    /// Asks for a runtime firmware file, checks it against the project's device, and
    /// after confirmation sends it to the device.
    fn update_runtime(&mut self) {
        use plc_core::io::Family;
        let Some(d) = &self.device else { return };
        let device = self.project.device;
        let family = device.family();
        let mut dialog = rfd::FileDialog::new().set_title(format!("Runtime firmware for the {}", device.label()));
        dialog = match family {
            Family::Pico => dialog.add_filter("Pico firmware", &["uf2"]),
            Family::RaspberryPi => dialog.add_filter("Raspberry Pi runtime", &["*"]),
        };
        let Some(path) = dialog.pick_file() else { return };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("Cannot read {}: {e}", path.display());
                return;
            }
        };
        let what = match family {
            Family::Pico => crate::firmware::check_uf2(&bytes, device),
            Family::RaspberryPi => crate::firmware::check_pi_runtime(&bytes).map(|cpu| format!("Raspberry Pi runtime for {cpu}, {} KiB", bytes.len() / 1024)),
        };
        let what = match what {
            Ok(w) => w,
            Err(e) => {
                self.status = format!("Not updated: {e}.");
                return;
            }
        };
        let file = path.file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned());
        let how = match family {
            Family::Pico => "The Pico stops its program, restarts into its USB bootloader and takes the new firmware, then starts again.",
            Family::RaspberryPi => "The runtime stops the PLC, replaces its own program file and restarts.",
        };
        let ok = rfd::MessageDialog::new()
            .set_title("Update the runtime?")
            .set_description(format!("{file}\n{what}\n\n{how} The program stored on the device stays, and runs again if it was in RUN."))
            .set_buttons(rfd::MessageButtons::OkCancelCustom("Update".into(), "Cancel".into()))
            .show();
        let update = match &ok {
            rfd::MessageDialogResult::Ok => true,
            rfd::MessageDialogResult::Custom(c) => c == "Update",
            _ => false,
        };
        if !update {
            return;
        }
        d.update_runtime(bytes, family, crate::device::target_of(&self.project));
        self.status = "Updating the runtime; see the Device panel.".into();
    }

    fn sim_action(&mut self, a: SimAction) {
        match a {
            SimAction::Download => self.download(),
            SimAction::Close => self.stop_simulation(),
            SimAction::Open(tab, loc) => {
                self.open_tab(tab);
                let st = self.editor_state.entry(tab).or_default();
                match loc {
                    Some(plc_compiler::SrcLoc::Network(n)) => st.ladder.scroll_to = Some(n as usize),
                    Some(plc_compiler::SrcLoc::Line(l)) => st.st.goto_line = Some(l as usize),
                    None => {}
                }
            }
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            let project_menu = ui.menu_button("Project", |ui| {
                if ui.button("New…").clicked() {
                    self.dialog = Some(Dialog::new_project());
                }
                if ui.button("New from example").clicked() {
                    self.request(Pending::Example);
                }
                if ui.button("Open…").clicked() {
                    self.open_dialog();
                }
                // Greyed out while there is nothing to list.
                if self.recent.paths().is_empty() {
                    ui.add_enabled(false, egui::Button::new("Open Recent Project")).on_disabled_hover_text("No project was opened or saved yet");
                } else {
                    ui.menu_button("Open Recent Project", |ui| self.recent_menu(ui));
                }
                ui.separator();
                if ui.add(egui::Button::new("Save").shortcut_text("Ctrl+S")).clicked() {
                    self.save(false);
                }
                if ui.add(egui::Button::new("Save as…").shortcut_text("Ctrl+Shift+S")).clicked() {
                    self.save(true);
                }
                ui.separator();
                if ui.button("Properties").clicked() {
                    self.open_tab(Tab::Settings);
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    self.request(Pending::Quit);
                }
            });
            if project_menu.response.clicked() {
                self.recent.refresh();
            }
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(self.history.can_undo(), egui::Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
                    self.undo();
                }
                if ui.add_enabled(self.history.can_redo(), egui::Button::new("Redo").shortcut_text("Ctrl+Y")).clicked() {
                    self.redo();
                }
            });
            ui.menu_button("Program", |ui| {
                if ui.button("Add new block…").clicked() {
                    self.dialog = Some(Dialog::new_block(&self.project, None));
                }
                if ui.button("Add new PLC data type").clicked() {
                    self.add_udt();
                }
                ui.separator();
                if ui.add(egui::Button::new("Compile").shortcut_text("Ctrl+B")).clicked() {
                    self.compile();
                }
            });
            ui.menu_button("Online", |ui| {
                if self.sim.is_none() {
                    if ui.add(egui::Button::new("Start simulation").shortcut_text("F5")).clicked() {
                        self.download();
                    }
                } else {
                    if ui.button("Download to simulation").clicked() {
                        self.download();
                    }
                    if ui.add(egui::Button::new("Stop simulation").shortcut_text("F5")).clicked() {
                        self.stop_simulation();
                    }
                }
                ui.separator();
                if ui.button("Device: connect, download, run…").clicked() {
                    self.open_device(ui.ctx());
                    ui.close();
                }
                ui.separator();
                ui.checkbox(&mut self.monitor, "Monitor in editors").on_hover_text("Live values and power flow, from the device or the simulation");
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.show_inspector, "Inspector");
                ui.checkbox(&mut self.show_libraries, "Libraries");
                ui.separator();
                egui::widgets::global_theme_preference_buttons(ui);
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Help contents").clicked() {
                    self.help.show_topic(help::topics::CONTENTS);
                }
                if ui.add(egui::Button::new("Help on the selection").shortcut_text("F1")).clicked() {
                    self.help_on_selection();
                }
                ui.separator();
                if ui.button("About").clicked() {
                    self.dialog = Some(Dialog::About);
                }
                if ui.button("Keyboard shortcuts").clicked() {
                    self.dialog = Some(Dialog::Shortcuts);
                }
            });
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("📄 New").on_hover_text("New project (Ctrl+N)").clicked() {
                self.dialog = Some(Dialog::new_project());
            }
            if ui.button("📂 Open").on_hover_text("Open project (Ctrl+O)").clicked() {
                self.open_dialog();
            }
            if ui.button("💾 Save").on_hover_text("Save project (Ctrl+S)").clicked() {
                self.save(false);
            }
            ui.separator();
            if ui.add_enabled(self.history.can_undo(), egui::Button::new("⟲")).on_hover_text("Undo (Ctrl+Z)").clicked() {
                self.undo();
            }
            if ui.add_enabled(self.history.can_redo(), egui::Button::new("⟳")).on_hover_text("Redo (Ctrl+Y)").clicked() {
                self.redo();
            }
            ui.separator();
            if ui.button("✔ Compile").on_hover_text("Check and compile the whole program (Ctrl+B)").clicked() {
                self.compile();
            }
            let simulating = self.sim.is_some();
            if ui.add_enabled(simulating, egui::Button::new("⬇ Download")).on_hover_text("Compile and load into the simulation").on_disabled_hover_text("Start a simulation first").clicked() {
                self.download();
            }
            if ui.selectable_label(simulating, "▶ Simulate").on_hover_text("Start or stop the PLC simulation (F5)").clicked() {
                if simulating { self.stop_simulation() } else { self.download() }
            }
            let online = self.source().is_some();
            ui.add_enabled_ui(online, |ui| {
                ui.toggle_value(&mut self.monitor, "👓 Monitor")
                    .on_hover_text("Show live values and power flow in the editors")
                    .on_disabled_hover_text("Start the simulation, or connect to a device running this project's program");
            });
            ui.separator();
            if ui.selectable_label(self.device.is_some(), "🔗 Device").on_hover_text("Connect to the PLC, download and run").clicked() {
                if self.device.is_some() { self.device_action(DeviceAction::Close) } else { self.open_device(ui.ctx()) }
            }
            ui.toggle_value(&mut self.show_libraries, "📚 Libraries").on_hover_text("Global libraries of blocks and data types");
            ui.separator();
            ui.label(RichText::new(format!("Target: {}", self.project.device.label())).weak());
        });
    }

    pub fn add_udt(&mut self) {
        let name = self.project.free_name("UserDataType");
        let id = self.project.add_udt(&name);
        self.mark_discrete();
        self.open_tab(Tab::Udt(id));
    }

    pub fn mark_discrete(&mut self) {
        self.discrete = true;
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                for tab in self.tabs.clone() {
                    let active = self.active == Some(tab);
                    let frame = egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(6, 3))
                        .corner_radius(egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 })
                        .fill(if active { ui.visuals().extreme_bg_color } else { ui.visuals().faint_bg_color });
                    frame.show(ui, |ui| {
                        let title = self.tab_title(tab);
                        let has_err = self.diags.iter().any(|d| d.severity == Severity::Error && location_tab(&d.location) == tab);
                        let mut text = RichText::new(title);
                        if active {
                            text = text.strong();
                        }
                        if has_err {
                            text = text.color(crate::style::palette(ui).error);
                        }
                        if ui.selectable_label(active, text).clicked() {
                            self.active = Some(tab);
                        }
                        if ui.small_button("×").on_hover_text("Close").clicked() {
                            close = Some(tab);
                        }
                    });
                }
            });
        });
        if let Some(tab) = close {
            let i = self.tabs.iter().position(|t| *t == tab).unwrap();
            self.tabs.remove(i);
            if self.active == Some(tab) {
                self.active = self.tabs.get(i.min(self.tabs.len().saturating_sub(1))).copied();
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let (e, w) = self.counts();
        ui.horizontal(|ui| {
            ui.strong("Inspector ▸ Check results");
            let pal = crate::style::palette(ui);
            ui.label(RichText::new(format!("{e} error(s)")).color(if e > 0 { pal.error } else { pal.muted }));
            ui.label(RichText::new(format!("{w} warning(s)")).color(if w > 0 { pal.warning } else { pal.muted }));
        });
        ui.separator();
        let mut goto = None;
        egui::ScrollArea::vertical().id_salt("diags").auto_shrink([false, false]).show(ui, |ui| {
            if self.diags.is_empty() {
                ui.label(RichText::new("No problems found.").weak());
            }
            let pal = crate::style::palette(ui);
            egui::Grid::new("diag_grid").striped(true).num_columns(4).show(ui, |ui| {
                for d in &self.diags {
                    let (icon, color) = match d.severity {
                        Severity::Error => ("⛔", pal.error),
                        Severity::Warning => ("⚠", pal.warning),
                    };
                    ui.label(RichText::new(icon).color(color));
                    let tab = location_tab(&d.location);
                    if ui.link(self.tab_title(tab)).clicked() {
                        goto = Some((tab, d.detail.clone()));
                    }
                    ui.label(&d.detail);
                    ui.label(&d.message);
                    ui.end_row();
                }
            });
        });
        if let Some((tab, detail)) = goto {
            self.open_tab(tab);
            // Jump to the network the message is about.
            if let Some(n) = detail.strip_prefix("Network ").and_then(|n| n.parse::<usize>().ok()) {
                self.editor_state.entry(tab).or_default().ladder.scroll_to = Some(n - 1);
            }
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let file = self.path.as_ref().and_then(|p| p.file_name()).map_or("unsaved".into(), |f| f.to_string_lossy().into_owned());
        let title = format!("{}{} ({file}) — RhubarbPi Studio", if self.dirty() { "● " } else { "" }, self.project.name);
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn handle_close(&mut self, ctx: &egui::Context) {
        if self.quit_requested {
            self.quit_requested = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Discard(Pending::Quit));
        }
    }
}

/// Online access: the device when its memory is being read, otherwise the simulation.
fn live_view<'a>(
    build: &'a Option<(Project, Option<(u32, plc_compiler::Compiled)>)>,
    snap: &'a Option<Snapshot>,
    label: &'a str,
    sim: &'a Option<Sim>,
) -> Option<View<'a>> {
    if let (Some((project, Some((_, compiled)))), Some(snap)) = (build, snap) {
        return Some(View { compiled, project, mem: snap, label });
    }
    sim.as_ref().map(|s| s.view())
}

/// A thin strip with a fold arrow, between the editor and a side panel (`left`: the
/// project tree; else the right-hand panels). `open` tells whether the panel is shown.
/// Returns whether it should be shown from the next frame on.
fn fold_strip(ui: &mut egui::Ui, id: &str, left: bool, open: bool, names: &[&str]) -> bool {
    let mut open_next = open;
    let panel = if left { egui::Panel::left(id.to_owned()) } else { egui::Panel::right(id.to_owned()) };
    panel.resizable(false).exact_size(22.0).show_separator_line(false).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            // ⏴ points the way the panel goes.
            let (arrow, verb) = match (left, open) {
                (true, true) | (false, false) => ("⏴", if open { "Fold away" } else { "Show" }),
                _ => ("⏵", if open { "Fold away" } else { "Show" }),
            };
            let tip = format!("{verb}: {}", names.join(", "));
            if ui.add(egui::Button::new(arrow).frame(false)).on_hover_text(&tip).clicked() {
                open_next = !open;
            }
            if !open {
                // The folded panels' names, one letter per line, as a vertical label.
                for (i, n) in names.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(8.0);
                    }
                    let text: String = n.chars().flat_map(|c| [c, '\n']).collect();
                    if ui.add(egui::Label::new(RichText::new(text.trim_end()).small().weak()).sense(egui::Sense::click())).on_hover_text(&tip).clicked() {
                        open_next = true;
                    }
                }
            }
        });
    });
    open_next
}

pub fn location_tab(l: &Location) -> Tab {
    match l {
        Location::Project => Tab::Settings,
        Location::Block(id) => Tab::Block(*id),
        Location::Udt(id) => Tab::Udt(*id),
        Location::Tags => Tab::Tags,
        Location::Io => Tab::Io,
        Location::Profinet => Tab::Profinet,
    }
}

fn sanitize_file_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if s.is_empty() { "project".into() } else { s }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        for path in crate::open_files::take() {
            self.open_file(path);
        }
        self.discrete = false;
        self.shortcuts(&ctx);
        let moved_on = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::PointerButton { pressed: true, .. }) || matches!(e, egui::Event::Key { pressed: true, key, .. } if *key != Key::F1)
            })
        });
        if moved_on {
            self.tree_pick = None;
        }

        egui::Panel::top("menu").show(ui, |ui| {
            self.menu_bar(ui);
            self.toolbar(ui);
        });
        self.refresh_online();
        self.take_uploaded();
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let pal = crate::style::palette(ui);
                    match self.source() {
                        Some(Source::Device) => ui.label(RichText::new(format!("● Online: {}", self.device_label)).color(pal.live_on)),
                        Some(Source::Sim) => ui.label(RichText::new("● Online: simulation").color(pal.live_on)),
                        None => ui.label(RichText::new("○ Offline").color(pal.muted)),
                    };
                    if self.dirty() {
                        ui.label(RichText::new("Unsaved changes").weak());
                    }
                });
            });
        });
        if self.show_inspector {
            egui::Panel::bottom("inspector").resizable(true).default_size(110.0).min_size(50.0).show(ui, |ui| {
                self.inspector(ui);
            });
        }
        // A thin strip beside the editor folds the right-hand panels away and back.
        let right_names: Vec<&str> = [(self.sim.is_some(), "Simulation"), (self.device.is_some(), "Device"), (self.show_libraries, "Libraries")]
            .into_iter()
            .filter_map(|(on, n)| on.then_some(n))
            .collect();
        if let Some(s) = &mut self.sim {
            s.tick(&ctx);
        }
        let right_open = !self.right_collapsed;
        if !right_open && !right_names.is_empty() {
            self.right_collapsed = !fold_strip(ui, "right_strip", false, false, &right_names);
        }
        if right_open && self.device.is_some() {
            let local_id = self.local_image_id();
            let mut act = None;
            egui::Panel::right("device").resizable(true).default_size(360.0).min_size(260.0).show(ui, |ui| {
                let link = self.device.as_ref().unwrap();
                act = device::panel(ui, link, &mut self.project, local_id, &mut self.device_start_after);
            });
            if let Some(a) = act {
                self.device_action(a);
            }
        }
        if let Some(s) = self.sim.as_mut().filter(|_| right_open) {
            let mut act = None;
            egui::Panel::right("sim").resizable(true).default_size(380.0).min_size(260.0).show(ui, |ui| {
                act = sim::panel(ui, s, &self.project);
            });
            if let Some(a) = act {
                self.sim_action(a);
            }
        }
        if right_open && self.show_libraries {
            let mut act = None;
            egui::Panel::right("libraries").resizable(true).default_size(330.0).min_size(240.0).show(ui, |ui| {
                act = crate::library::panel(ui, self);
            });
            if let Some(a) = act {
                self.library_action(a);
            }
        }
        if right_open && !right_names.is_empty() {
            self.right_collapsed = !fold_strip(ui, "right_strip", false, true, &right_names);
        }
        if !self.left_collapsed {
            egui::Panel::left("tree").resizable(true).default_size(260.0).min_size(160.0).show(ui, |ui| {
                tree::show(ui, self);
            });
        }
        self.left_collapsed = !fold_strip(ui, "left_strip", true, !self.left_collapsed, &["Project tree"]);
        egui::CentralPanel::default().show(ui, |ui| {
            self.tab_bar(ui);
            ui.separator();
            match self.active {
                None => {
                    ui.centered_and_justified(|ui| {
                        ui.label(RichText::new("Open a block from the project tree.").weak());
                    });
                }
                Some(tab) => {
                    let diags = self.diags_for(tab);
                    let view = live_view(&self.device_build, &self.device_snap, &self.device_label, &self.sim);
                    let live = view.as_ref().map(|v| v as &dyn Online);
                    let online = live.filter(|_| self.monitor);
                    let mut ectx = EditCtx {
                        diags: &diags,
                        discrete: false,
                        open: None,
                        status: None,
                        dialog: None,
                        online,
                        live,
                        writes: Vec::new(),
                        write_error: self.write_error.as_deref(),
                        trend: self.trend_run.as_ref(),
                        trend_cmd: None,
                        trend_error: self.trend_error.as_deref(),
                        profinet: self.device_pn.as_ref(),
                    };
                    let state = self.editor_state.entry(tab).or_default();
                    editors::show(ui, &mut self.project, tab, state, &mut ectx);
                    let EditCtx { discrete, open, status, dialog, writes, trend_cmd, .. } = ectx;
                    if !writes.is_empty() {
                        self.apply_writes(writes);
                    }
                    if let Some(c) = trend_cmd {
                        self.trend_cmd(c);
                    }
                    self.discrete |= discrete;
                    if let Some(t) = open {
                        self.open_tab(t);
                    }
                    if let Some(s) = status {
                        self.status = s;
                    }
                    if dialog.is_some() {
                        self.dialog = dialog;
                    }
                }
            }
        });

        self.help.window(&ctx, &self.project);
        dialogs::show(&ctx, self);

        // Undo tracking, live checks and housekeeping after all edits of this frame.
        let now = ctx.input(|i| i.time);
        self.history.track(&self.project, now, self.discrete);
        if self.checked.as_ref() != Some(&self.project) {
            self.diags = validate::check(&self.project);
            self.checked = Some(self.project.clone());
        }
        self.prune_tabs();
        self.update_title(&ctx);
        self.handle_close(&ctx);
    }
}
