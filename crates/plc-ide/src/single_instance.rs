//! On Linux, a file opened from the file manager starts a new process. If an IDE
//! window is already open, that process hands the file over to it through a local
//! socket and exits, so the file opens in the running window instead of a new one.
//! (macOS does this itself: see macos.rs.)

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set once this process listens on the socket, so only the owner removes it.
static LISTENING: AtomicBool = AtomicBool::new(false);

/// The socket the running IDE listens on: one per user (and login session, where
/// the system gives each its own runtime folder).
fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("rhubarbpi-studio.sock");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    std::env::temp_dir().join(format!("rhubarbpi-studio-{user}.sock"))
}

/// Hands `path` to an IDE that is already running. True if it took it, in which
/// case this process has nothing more to do.
pub fn send_to_running(path: &Path) -> bool {
    // The running IDE has its own working folder
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    // A path can't contain NUL, so NUL ends it whatever characters it has
    let mut msg = path.into_os_string().into_vec();
    msg.push(0);
    stream.write_all(&msg).is_ok() && stream.flush().is_ok()
}

/// Starts taking files from later launches, unless another IDE already does.
pub fn listen() {
    let socket = socket_path();
    let listener = match UnixListener::bind(&socket) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if UnixStream::connect(&socket).is_ok() {
                // Another IDE window takes the files
                return;
            }
            // Left behind by an IDE that didn't exit normally
            let _ = std::fs::remove_file(&socket);
            match UnixListener::bind(&socket) {
                Ok(l) => l,
                Err(_) => return,
            }
        }
        Err(_) => return,
    };
    LISTENING.store(true, Ordering::SeqCst);
    let _ = std::thread::Builder::new().name("open-files".into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut msg = Vec::new();
            let _ = stream.read_to_end(&mut msg);
            let mut any = false;
            for part in msg.split(|&b| b == 0).filter(|p| !p.is_empty()) {
                crate::open_files::push(PathBuf::from(OsString::from_vec(part.to_vec())));
                any = true;
            }
            if any {
                crate::open_files::raise_window();
            }
        }
    });
}

/// Removes the socket when the IDE that made it exits.
pub fn stop() {
    if LISTENING.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(socket_path());
    }
}
