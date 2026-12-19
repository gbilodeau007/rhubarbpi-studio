//! On Linux and Windows, a file opened from the file manager starts a new process.
//! If an IDE window is already open, that process hands the file over to it and
//! exits, so the file opens in the running window instead of a new one: through a
//! local socket on Linux, a named pipe on Windows. (macOS does this itself: see
//! macos.rs.) Starting the IDE without a file still opens a new window.

use std::path::{Path, PathBuf};

pub use imp::{listen, stop};

/// Hands `path` to an IDE that is already running. True if it took it, in which
/// case this process has nothing more to do.
pub fn send_to_running(path: &Path) -> bool {
    // The running IDE has its own working folder
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    imp::send(&path)
}

/// Opens the files another launch passed over.
fn received(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    for path in paths {
        crate::open_files::push(path);
    }
    crate::open_files::raise_window();
}

#[cfg(unix)]
mod imp {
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

    pub fn send(path: &Path) -> bool {
        let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        // A path can't contain NUL, so NUL ends it whatever characters it has
        let mut msg = path.as_os_str().to_owned().into_vec();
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
                let paths = msg.split(|&b| b == 0).filter(|p| !p.is_empty()).map(|p| PathBuf::from(OsString::from_vec(p.to_vec())));
                super::received(paths.collect());
            }
        });
    }

    /// Removes the socket when the IDE that made it exits.
    pub fn stop() {
        if LISTENING.load(Ordering::SeqCst) {
            let _ = std::fs::remove_file(socket_path());
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::mem::ManuallyDrop;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_INBOUND};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_WAIT, WaitNamedPipeW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    /// The pipe the running IDE listens on, one per user. A pipe goes away with the
    /// process that made it, so a crash leaves nothing behind.
    fn pipe_name() -> Vec<u16> {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        let name: String = user.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' }).collect();
        format!(r"\\.\pipe\rhubarbpi-studio-{name}").encode_utf16().chain(Some(0)).collect()
    }

    pub fn send(path: &Path) -> bool {
        let name = pipe_name();
        let name_str = String::from_utf16_lossy(&name[..name.len() - 1]);
        let mut pipe = None;
        // The running IDE takes one launch at a time; another may be handing over its file
        for _ in 0..5 {
            match std::fs::OpenOptions::new().write(true).open(&name_str) {
                Ok(f) => {
                    pipe = Some(f);
                    break;
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    // SAFETY: name is NUL-terminated UTF-16
                    unsafe { WaitNamedPipeW(name.as_ptr(), 2000) };
                }
                // No IDE running
                Err(_) => return false,
            }
        }
        let Some(mut pipe) = pipe else { return false };
        // Windows lets only the program the user is working in bring a window to the
        // front: this launch is that program, so it passes the right on to the IDE
        let mut server = 0u32;
        // SAFETY: pipe is an open pipe handle and server a valid out pointer
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } != 0 {
            unsafe { AllowSetForegroundWindow(server) };
        }
        // UTF-16 code units, little-endian, NUL-terminated (a path can't contain NUL)
        let msg: Vec<u8> = path.as_os_str().encode_wide().chain(Some(0)).flat_map(u16::to_le_bytes).collect();
        pipe.write_all(&msg).is_ok() && pipe.flush().is_ok()
    }

    /// Starts taking files from later launches, unless another IDE already does.
    pub fn listen() {
        let name = pipe_name();
        // SAFETY: name is NUL-terminated UTF-16; no security attributes means the
        // default ones, under which only this user (and administrators) can write.
        // FIRST_PIPE_INSTANCE fails if another IDE already made the pipe.
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                0,
                4096,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            // Another IDE window takes the files
            return;
        }
        // Raw handles are pointers, which can't cross threads by themselves
        let handle = handle as usize;
        let _ = std::thread::Builder::new().name("open-files".into()).spawn(move || {
            let handle = handle as windows_sys::Win32::Foundation::HANDLE;
            // The pipe lives as long as the IDE, so it is never closed here
            // SAFETY: handle is the pipe made above, owned by this thread from now on
            let mut pipe = ManuallyDrop::new(unsafe { File::from_raw_handle(handle) });
            loop {
                // SAFETY: handle is a valid pipe handle; a client that came between the
                // pipe's creation and this call shows as ERROR_PIPE_CONNECTED, which is fine
                unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) };
                let mut msg = Vec::new();
                // The sender closing its end reads as the end of the message
                let _ = pipe.read_to_end(&mut msg);
                // SAFETY: as above; makes the pipe ready for the next launch
                unsafe { DisconnectNamedPipe(handle) };
                let units: Vec<u16> = msg.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
                let paths = units.split(|&u| u == 0).filter(|p| !p.is_empty()).map(|p| PathBuf::from(OsString::from_wide(p)));
                super::received(paths.collect());
            }
        });
    }

    /// The pipe closes with the process.
    pub fn stop() {}
}
