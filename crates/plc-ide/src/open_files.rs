//! Files the operating system asks the running IDE to open (a double-click in
//! Finder on macOS arrives as an event, not on the command line).

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static QUEUE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static CTX: OnceLock<egui::Context> = OnceLock::new();

/// Queues a file to open, and wakes the UI to open it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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
