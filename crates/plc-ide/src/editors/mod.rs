//! The editors shown in the central tab area.

mod block;
mod io;
pub mod profinet;
pub mod ladder;
mod settings;
mod st;
mod tables;
mod tools;
mod tpo;

pub use st::highlight;

use crate::app::Tab;
use crate::dialogs::Dialog;
use plc_core::validate::Diagnostic;
use plc_core::Project;

/// What an editor reads from and reports back to the app for one frame.
pub struct EditCtx<'a> {
    /// Diagnostics for the item being edited.
    pub diags: &'a [Diagnostic],
    /// Set by a structural edit, so it becomes its own undo step.
    pub discrete: bool,
    /// Ask the app to open (or focus) a tab.
    pub open: Option<Tab>,
    pub status: Option<String>,
    pub dialog: Option<Dialog>,
    /// Live values for the ladder and ST editors (when monitoring is on).
    pub online: Option<&'a dyn crate::online::Online>,
    /// Live values for watch tables and trends (whenever online).
    pub live: Option<&'a dyn crate::online::Online>,
    /// Watch table writes asked for: operand and value text.
    pub writes: Vec<(String, String)>,
    pub write_error: Option<&'a str>,
    /// The current (or last) trend recording.
    pub trend: Option<&'a crate::trend::TrendRun>,
    pub trend_cmd: Option<crate::trend::TrendCmd>,
    pub trend_error: Option<&'a str>,
    /// The connected Raspberry Pi's Profinet IO device states.
    pub profinet: Option<&'a profinet::PnView>,
}

impl<'a> EditCtx<'a> {
    /// A context with nothing online and nothing asked for yet.
    #[cfg(test)]
    pub fn new(diags: &'a [Diagnostic]) -> Self {
        EditCtx {
            diags,
            discrete: false,
            open: None,
            status: None,
            dialog: None,
            online: None,
            live: None,
            writes: Vec::new(),
            write_error: None,
            trend: None,
            trend_cmd: None,
            trend_error: None,
            profinet: None,
        }
    }
}

/// Opens the FC or FB called `name` in a tab of its own.
fn open_block(p: &Project, name: &str, ctx: &mut EditCtx) {
    match p.block_by_name(name) {
        Some(b) => ctx.open = Some(Tab::Block(b.id)),
        None => ctx.status = Some(format!("There is no block \"{name}\" in this project.")),
    }
}

/// Per-tab editor state that is not part of the project (selection, scroll requests...).
#[derive(Default)]
pub struct EditorState {
    pub ladder: ladder::LadderState,
    pub st: st::StState,
    pub profinet: profinet::PnState,
}

pub fn show(ui: &mut egui::Ui, p: &mut Project, tab: Tab, state: &mut EditorState, ctx: &mut EditCtx) {
    match tab {
        Tab::Block(id) => block::show(ui, p, id, state, ctx),
        Tab::Udt(id) => tables::udt(ui, p, id, ctx),
        Tab::Tags => tables::tags(ui, p, ctx),
        Tab::Io => io::show(ui, p, ctx),
        Tab::Profinet => profinet::show(ui, p, &mut state.profinet, ctx),
        Tab::Settings => settings::show(ui, p, ctx),
        Tab::Watch(id) => tools::watch_table(ui, p, id, ctx),
        Tab::Trend(id) => tools::trend(ui, p, id, ctx),
    }
}
