//! The CSV files of a program's TPO_CSV objects, for the Raspberry Pi runtime and the
//! simulator. [`Store::run`] carries out one request; call it from a thread of its own,
//! never from the PLC scan: a disk can take seconds to answer.
//!
//! All files are in one folder, by plain names: see [`file_name`]. The runtime is
//! usually root, so nothing the program says may reach outside that folder.

mod format;
#[cfg(test)]
mod tests;

pub use format::{header, parse_records, write_records};

use plc_vm::csv::*;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Most bytes of one file.
pub const MAX_FILE: u64 = 10 * 1024 * 1024;
/// Most bytes of all files together, and most files.
pub const MAX_TOTAL: u64 = 100 * 1024 * 1024;
pub const MAX_FILES: usize = 1000;
/// Space on the disk that is left to the rest of the system.
pub const MIN_FREE: u64 = 100 * 1024 * 1024;
/// Longest file name, with its .csv.
pub const MAX_NAME: usize = 64;

/// The file name for a request: a plain name of letters, digits, `_`, `-`, `.` and
/// spaces, ending in .csv. Anything else, such as a path, is refused.
pub fn file_name(o: &CsvObject, job: &Job) -> Result<String, u32> {
    let local = job.time.map(|t| plc_vm::stdfb::local_time(t, o.utc_offset_min, o.dst));
    let mut s = String::new();
    for p in &o.name {
        match p {
            NamePart::Text(t) => s.push_str(t),
            NamePart::No(_) if job.file_no < 0 => return Err(STATUS_BAD_NAME),
            NamePart::No(digits) => s.push_str(&format!("{:0w$}", job.file_no, w = (*digits).min(10) as usize)),
            NamePart::Date => s.push_str(&format::date(local.ok_or(STATUS_NO_CLOCK)?.div_euclid(format::DAY))),
            NamePart::Time => s.push_str(&format::time(local.ok_or(STATUS_NO_CLOCK)?.rem_euclid(format::DAY)).replace(':', "")[..6]),
            NamePart::Name => {
                let end = job.name_chars.iter().position(|b| *b == 0).unwrap_or(job.name_chars.len());
                let t: String = job.name_chars[..end].iter().map(|b| *b as char).collect();
                if t.trim().is_empty() {
                    return Err(STATUS_BAD_NAME);
                }
                s.push_str(t.trim());
            }
        }
    }
    if !s.to_ascii_lowercase().ends_with(".csv") {
        s.push_str(".csv");
    }
    if is_plain_name(&s) { Ok(s) } else { Err(STATUS_BAD_NAME) }
}

/// Whether a file of this name can only be in the folder itself, on any system.
fn is_plain_name(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    // Names Windows gives to devices.
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT");
    s.len() <= MAX_NAME
        && s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-. ".contains(&c))
        && !s.contains("..")
        && !device
}

/// The folder of a device's CSV files.
pub struct Store {
    dir: PathBuf,
    /// [`MAX_FILE`], [`MAX_TOTAL`] and [`MIN_FREE`]; smaller in tests.
    max_file: u64,
    max_total: u64,
    min_free: u64,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Store {
        Store { dir: dir.into(), max_file: MAX_FILE, max_total: MAX_TOTAL, min_free: MIN_FREE }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Carries out a request. This can take as long as the disk does.
    pub fn run(&self, o: &CsvObject, job: &Job) -> Outcome {
        self.try_run(o, job).unwrap_or_else(Outcome::error)
    }

    fn try_run(&self, o: &CsvObject, job: &Job) -> Result<Outcome, u32> {
        let mode = job.mode.ok_or(STATUS_BAD_MODE)?;
        let name = file_name(o, job)?;
        if job.rows < 0 || job.rows as u32 > o.rows || job.row < 0 {
            return Err(STATUS_BAD_ROWS);
        }
        self.check_folder()?;
        let path = self.dir.join(&name);
        let size = regular_file(&path)?;
        let rows = job.data.len() as u32 / o.stride;
        let head = if o.header { format::header(o) } else { String::new() };
        match mode {
            Mode::Create => {
                if size.is_some() {
                    return Err(STATUS_EXISTS);
                }
                self.create(&path, &head)?;
                Ok(Outcome::default())
            }
            Mode::Append => {
                let mut text = String::new();
                write_records(o, job, &mut text);
                match size {
                    Some(old) if old > 0 => self.append(&path, o, old, &text)?,
                    _ => {
                        // An empty file gives way to one with a header.
                        if size.is_some() {
                            std::fs::remove_file(&path).map_err(io)?;
                        }
                        self.create(&path, &(head + &text))?;
                    }
                }
                Ok(Outcome { rows, ..Outcome::default() })
            }
            Mode::Overwrite => {
                let mut text = head;
                write_records(o, job, &mut text);
                // What is replaced still takes its place until the new file is complete.
                self.check_room(0, text.len() as u64, size.is_none())?;
                self.replace(&path, &name, text.as_bytes())?;
                Ok(Outcome { rows, ..Outcome::default() })
            }
            Mode::Read => {
                if size.ok_or(STATUS_NOT_FOUND)? > self.max_file {
                    return Err(STATUS_FILE_TOO_BIG);
                }
                let mut bytes = Vec::new();
                let f = open(OpenOptions::new().read(true), &path)?;
                f.take(self.max_file + 1).read_to_end(&mut bytes).map_err(io)?;
                if bytes.len() as u64 > self.max_file {
                    return Err(STATUS_FILE_TOO_BIG);
                }
                Ok(parse_records(o, job, &bytes))
            }
            Mode::Delete => {
                size.ok_or(STATUS_NOT_FOUND)?;
                std::fs::remove_file(&path).map_err(io)?;
                Ok(Outcome::default())
            }
        }
    }

    /// Makes the folder. It must be a folder itself, not a link to one.
    fn check_folder(&self) -> Result<(), u32> {
        std::fs::create_dir_all(&self.dir).map_err(io)?;
        if std::fs::symlink_metadata(&self.dir).map_err(io)?.is_dir() { Ok(()) } else { Err(STATUS_NOT_A_FILE) }
    }

    /// Whether a file of `old` bytes may grow by `more`.
    fn check_room(&self, old: u64, more: u64, new_file: bool) -> Result<(), u32> {
        if old + more > self.max_file {
            return Err(STATUS_FILE_TOO_BIG);
        }
        let (mut total, mut files) = (0, 0);
        for e in std::fs::read_dir(&self.dir).map_err(io)?.flatten() {
            // Of a link, the link itself.
            if let Ok(m) = e.metadata() {
                total += m.len();
                files += 1;
            }
        }
        if total + more > self.max_total || (new_file && files >= MAX_FILES) {
            return Err(STATUS_FOLDER_FULL);
        }
        if free_space(&self.dir).is_some_and(|free| free < self.min_free + more) {
            return Err(STATUS_DISK_FULL);
        }
        Ok(())
    }

    /// Makes a file that isn't there yet.
    fn create(&self, path: &Path, text: &str) -> Result<(), u32> {
        self.check_room(0, text.len() as u64, true)?;
        let mut f = open(OpenOptions::new().write(true).create_new(true), path)?;
        f.write_all(text.as_bytes()).map_err(|e| {
            let _ = std::fs::remove_file(path);
            io(e)
        })
    }

    /// Adds rows to a file of `old` bytes.
    fn append(&self, path: &Path, o: &CsvObject, old: u64, text: &str) -> Result<(), u32> {
        let mut f = open(OpenOptions::new().read(true).write(true), path)?;
        if o.header {
            let mut first = Vec::new();
            (&f).take(256 * 1024).read_to_end(&mut first).map_err(io)?;
            if !format::same_header(o, &first) {
                return Err(STATUS_COLUMNS_DIFFER);
            }
        }
        // An editor, or a power cut, may have left the last row without its end.
        let mut last = [0];
        f.seek(SeekFrom::End(-1)).map_err(io)?;
        f.read_exact(&mut last).map_err(io)?;
        let mut out = String::from(if last[0] == b'\n' { "" } else { format::EOL });
        out.push_str(text);
        self.check_room(old, out.len() as u64, false)?;
        f.seek(SeekFrom::End(0)).map_err(io)?;
        f.write_all(out.as_bytes()).map_err(|e| {
            // Not half a row.
            let _ = f.set_len(old);
            io(e)
        })
    }

    /// Writes a new file beside the old one, then puts it in its place, so there is
    /// always a whole file.
    fn replace(&self, path: &Path, name: &str, text: &[u8]) -> Result<(), u32> {
        // Never a name the program can give: it starts with a point.
        let tmp = self.dir.join(format!(".{name}.tmp"));
        let _ = std::fs::remove_file(&tmp);
        let r = open(OpenOptions::new().write(true).create_new(true), &tmp)
            .and_then(|mut f| f.write_all(text).and_then(|()| f.sync_all()).map_err(io))
            .and_then(|()| std::fs::rename(&tmp, path).map_err(io));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r
    }
}

fn io(e: std::io::Error) -> u32 {
    match e.kind() {
        ErrorKind::NotFound => STATUS_NOT_FOUND,
        ErrorKind::AlreadyExists => STATUS_EXISTS,
        ErrorKind::StorageFull => STATUS_DISK_FULL,
        _ => STATUS_IO | (e.raw_os_error().unwrap_or(0) as u32 & 0xFFFF) << 16,
    }
}

/// The size of the file, None if there is none; an error if the name is a link, a
/// folder or a device.
fn regular_file(path: &Path) -> Result<Option<u64>, u32> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(m.len())),
        Ok(_) => Err(STATUS_NOT_A_FILE),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(e)),
    }
}

/// Opens a file, but doesn't follow a link put there since it was checked, nor waits on
/// a pipe.
fn open(how: &mut OpenOptions, path: &Path) -> Result<File, u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        how.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).mode(0o644);
    }
    let f = how.open(path).map_err(io)?;
    if f.metadata().map_err(io)?.is_file() { Ok(f) } else { Err(STATUS_NOT_A_FILE) }
}

/// Bytes free on the disk of `dir`, if the system says.
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)] // The fields' types differ between systems.
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` ends in a 0, and statvfs only fills in `s`.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs(path.as_ptr(), &mut s) } == 0;
    ok.then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_space(_: &Path) -> Option<u64> {
    None
}
