//! macOS: files opened from Finder (a double-click, "Open With", or dropping
//! onto the Dock icon) arrive as an `application:openURLs:` message to the
//! application delegate, not on the command line. winit's delegate has no such
//! method, so one is added to its class here, through the Objective-C runtime,
//! after the event loop exists and before it starts: in time for the files that
//! launch the app.

use std::ffi::{CStr, c_char, c_void};
use std::path::PathBuf;

type Id = *mut c_void;
type Sel = *const c_void;
type Class = *mut c_void;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Class;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn class_addMethod(cls: Class, name: Sel, imp: *const c_void, types: *const c_char) -> u8;
    fn objc_msgSend();
}

/// `-[NSArray count]`
unsafe fn count(array: Id) -> usize {
    let send: unsafe extern "C" fn(Id, Sel) -> usize = unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { send(array, sel_registerName(c"count".as_ptr())) }
}

/// `-[NSArray objectAtIndex:]`
unsafe fn object_at(array: Id, i: usize) -> Id {
    let send: unsafe extern "C" fn(Id, Sel, usize) -> Id = unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    unsafe { send(array, sel_registerName(c"objectAtIndex:".as_ptr()), i) }
}

/// `-[NSURL fileSystemRepresentation]`: the path as a C string, or null for a non-file URL.
unsafe fn file_path(url: Id) -> Option<PathBuf> {
    let send: unsafe extern "C" fn(Id, Sel) -> *const c_char = unsafe { std::mem::transmute(objc_msgSend as *const c_void) };
    let p = unsafe { send(url, sel_registerName(c"fileSystemRepresentation".as_ptr())) };
    if p.is_null() {
        return None;
    }
    use std::os::unix::ffi::OsStrExt;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(p) }.to_bytes())))
}

/// `- (void)application:(NSApplication *)app openURLs:(NSArray<NSURL *> *)urls`
unsafe extern "C" fn open_urls(_this: Id, _cmd: Sel, _app: Id, urls: Id) {
    if urls.is_null() {
        return;
    }
    for i in 0..unsafe { count(urls) } {
        if let Some(path) = unsafe { file_path(object_at(urls, i)) } {
            crate::open_files::push(path);
        }
    }
}

/// Adds the handler to winit's application delegate. Call after the event loop is built.
pub fn handle_open_files() {
    unsafe {
        let cls = objc_getClass(c"WinitApplicationDelegate".as_ptr());
        if cls.is_null() {
            eprintln!("RhubarbPi Studio: winit's application delegate was not found; files opened from Finder are ignored");
            return;
        }
        // v@:@@ = returns void; self, _cmd, two objects
        class_addMethod(cls, sel_registerName(c"application:openURLs:".as_ptr()), open_urls as *const c_void, c"v@:@@".as_ptr());
    }
}
