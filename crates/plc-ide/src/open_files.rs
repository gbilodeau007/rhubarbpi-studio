//! Files the running IDE is asked to open after it started: a double-click in
//! Finder on macOS arrives as an event, and on Linux a later launch passes its
//! file over (see single_instance.rs).

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static QUEUE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Queues a file to open, and wakes the UI to open it.
#[cfg_attr(windows, allow(dead_code))]
pub fn push(path: PathBuf) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(path);
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// The files queued since the last call.
pub fn take() -> Vec<PathBuf> {
    std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn set_context(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
}

/// Brings the IDE window to the front, for a file another launch passed over.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub fn raise_window() {
    if let Some(ctx) = CTX.get() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }
}
