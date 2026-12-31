//! CSV files: the TPO_CSV technology object, which writes records of a DB to CSV files
//! on the device and reads them back.
//!
//! The files are handled outside the VM and outside the scan (the plc-csv crate). The
//! block only counts the rising edges of Req. After the cycle [`take`] turns a new
//! request into a [`Job`], with a copy of the records as that cycle left them; when the
//! file work is over, [`finish`] puts the result into memory, between two cycles.

use crate::modbus::{mem_i16, mem_i32, put};
use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param, CLOCK_SET_AFTER_MS};
use alloc::string::String;
use alloc::vec::Vec;

// ---- The block ------------------------------------------------------------------

pub const FIELDS: &[Field] = &[
    ("Req", Ty::Bool, 0, Param::In),
    ("Mode", Ty::I16, MODE, Param::In),
    ("FileNo", Ty::I32, FILE_NO, Param::In),
    ("Row", Ty::I32, ROW, Param::In),
    ("Rows", Ty::I32, ROWS, Param::In),
    ("Busy", Ty::Bool, BUSY, Param::Out),
    ("Done", Ty::Bool, DONE, Param::Out),
    ("Error", Ty::Bool, ERROR, Param::Out),
    ("Status", Ty::U32, STATUS, Param::Out),
    ("RowsDone", Ty::I32, ROWS_DONE, Param::Out),
    ("FileRows", Ty::I32, FILE_ROWS, Param::Out),
    ("ErrorRow", Ty::I32, ERROR_ROW, Param::Out),
    ("Missed", Ty::I32, MISSED, Param::Out),
];
const BUSY: u32 = 1;
const DONE: u32 = 2;
const ERROR: u32 = 3;
const MODE: u32 = 4;
// Internal, like everything after MISSED: Req of the previous call.
const REQ_PREV: u32 = 6;
const FILE_NO: u32 = 8;
const ROW: u32 = 12;
const ROWS: u32 = 16;
const STATUS: u32 = 20;
const ROWS_DONE: u32 = 24;
const FILE_ROWS: u32 = 28;
const ERROR_ROW: u32 = 32;
const MISSED: u32 = 36;
// Requests made by the block, taken after the cycle, finished by the file work, and
// finished ones the block has seen. Never more than one is under way.
const REQUESTS: u32 = 40;
const TAKEN: u32 = 44;
const FINISHED: u32 = 48;
const SEEN: u32 = 52;
// The result: status, records done, records in the file, record with the error.
const RESULT: u32 = 56;
// Unix time (UTC, ms) of the request; 0: the device doesn't know the time.
const TIME: u32 = 72;
pub const SIZE: u32 = 80;

/// The values of Mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A new file with the header row only; an existing file is an error.
    Create,
    /// Adds records at the end; makes the file if there is none.
    Append,
    /// Replaces the file, or makes it.
    Overwrite,
    Read,
    Delete,
}

impl Mode {
    pub fn from_code(c: i16) -> Option<Mode> {
        Some(match c {
            1 => Mode::Create,
            2 => Mode::Append,
            3 => Mode::Overwrite,
            4 => Mode::Read,
            5 => Mode::Delete,
            _ => return None,
        })
    }
}

pub const STATUS_BAD_MODE: u32 = 0x8001;
pub const STATUS_BAD_NAME: u32 = 0x8002;
pub const STATUS_NOT_FOUND: u32 = 0x8003;
pub const STATUS_EXISTS: u32 = 0x8004;
pub const STATUS_FILE_TOO_BIG: u32 = 0x8005;
pub const STATUS_FOLDER_FULL: u32 = 0x8006;
pub const STATUS_DISK_FULL: u32 = 0x8007;
pub const STATUS_COLUMNS_DIFFER: u32 = 0x8008;
pub const STATUS_BAD_VALUE: u32 = 0x8009;
pub const STATUS_BAD_ROWS: u32 = 0x800A;
pub const STATUS_NO_CLOCK: u32 = 0x800B;
/// The system refused; the high word is its error number.
pub const STATUS_IO: u32 = 0x800C;
/// The name belongs to a folder, a link or a device, not to a file.
pub const STATUS_NOT_A_FILE: u32 = 0x800D;

pub fn status_text(s: u32) -> &'static str {
    match s & 0xFFFF {
        0 => "OK",
        STATUS_BAD_MODE => "Mode is not 1 to 5",
        STATUS_BAD_NAME => "not a valid file name",
        STATUS_NOT_FOUND => "there is no such file",
        STATUS_EXISTS => "the file exists already",
        STATUS_FILE_TOO_BIG => "the file is or would become too big",
        STATUS_FOLDER_FULL => "the CSV folder is full",
        STATUS_DISK_FULL => "the disk is nearly full",
        STATUS_COLUMNS_DIFFER => "the file has other columns",
        STATUS_BAD_VALUE => "a value of the file does not fit its member",
        STATUS_BAD_ROWS => "Row or Rows is out of range",
        STATUS_NO_CLOCK => "the file name needs the date, which the device does not know",
        STATUS_IO => "the system refused",
        STATUS_NOT_A_FILE => "not a regular file",
        _ => "unknown status",
    }
}

/// The block, called by the program.
pub fn execute(m: &mut impl InstanceMem, at: u32, now: i64) {
    let finished = m.get_i32(at + FINISHED);
    let new = finished != m.get_i32(at + SEEN);
    if new {
        m.set_i32(at + SEEN, finished);
        for i in 0..3 {
            m.set_i32(at + ROWS_DONE + 4 * i, m.get_i32(at + RESULT + 4 + 4 * i));
        }
    }
    let req = m.get_bool(at);
    let edge = req && !m.get_bool(at + REQ_PREV);
    m.set_bool(at + REQ_PREV, req);
    let mut busy = m.get_i32(at + REQUESTS) != finished;
    if edge && busy {
        m.set_i32(at + MISSED, m.get_i32(at + MISSED).wrapping_add(1));
    } else if edge {
        m.set_i32(at + REQUESTS, finished.wrapping_add(1));
        let time = m.wall_offset().map_or(0, |o| now + o);
        m.set_i64(at + TIME, if time >= CLOCK_SET_AFTER_MS { time } else { 0 });
        busy = true;
    }
    // A result shows for at least one call, even if the next request starts in it.
    let status = if new || !busy { m.get_i32(at + RESULT) } else { 0 };
    m.set_bool(at + BUSY, busy);
    m.set_bool(at + DONE, new && status == 0);
    m.set_bool(at + ERROR, status != 0);
    m.set_i32(at + STATUS, status);
}

// ---- The object in the image ------------------------------------------------------

/// Most CSV objects in a program.
pub const MAX_OBJECTS: usize = 16;
pub const MAX_COLUMNS: usize = 256;
/// Most records and bytes of records of one object.
pub const MAX_ROWS: u32 = 10_000;
pub const MAX_DATA: u32 = 256 * 1024;
/// Most characters the program can give for `{name}`.
pub const MAX_NAME_CHARS: u16 = 64;

/// A piece of the file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamePart {
    Text(String),
    /// FileNo, with leading zeros up to this many digits.
    No(u8),
    /// Local date and time of the request: 2026-01-31, 235959.
    Date,
    Time,
    /// The characters the program supplies.
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColType {
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    /// Days since 1990-01-01 in a word.
    Date,
    /// Time of day, ms since midnight.
    Tod,
    /// Text in an array of this many characters, ended by a 0 if shorter.
    Text(u16),
}

impl ColType {
    const PLAIN: [ColType; 13] = [
        ColType::Bool,
        ColType::I8,
        ColType::I16,
        ColType::I32,
        ColType::I64,
        ColType::U8,
        ColType::U16,
        ColType::U32,
        ColType::U64,
        ColType::F32,
        ColType::F64,
        ColType::Date,
        ColType::Tod,
    ];

    /// Its number in images: 0 to 12, or 0x10000 + the length of a text.
    pub fn code(self) -> u32 {
        match self {
            ColType::Text(n) => 0x1_0000 + n as u32,
            _ => ColType::PLAIN.iter().position(|t| *t == self).unwrap_or(0) as u32,
        }
    }

    pub fn from_code(c: u32) -> Option<ColType> {
        match c {
            0x1_0001..=0x1_FFFF => Some(ColType::Text(c as u16)),
            _ => ColType::PLAIN.get(c as usize).copied(),
        }
    }

    /// Bytes in memory.
    pub fn size(self) -> u32 {
        match self {
            ColType::Bool | ColType::I8 | ColType::U8 => 1,
            ColType::I16 | ColType::U16 | ColType::Date => 2,
            ColType::I32 | ColType::U32 | ColType::F32 | ColType::Tod => 4,
            ColType::I64 | ColType::U64 | ColType::F64 => 8,
            ColType::Text(n) => n as u32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub ty: ColType,
    /// Bytes from the start of the record.
    pub offset: u32,
}

/// A TPO_CSV of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvObject {
    /// Bit address of the instance.
    pub addr: u32,
    pub name: Vec<NamePart>,
    /// The bytes with the characters of [`NamePart::Name`]: first byte, length.
    pub name_chars: (u32, u16),
    /// Between two values: `,` `;` or a tab.
    pub separator: u8,
    pub decimal_comma: bool,
    /// The first row holds the column names.
    pub header: bool,
    /// A first column with the time of the request.
    pub timestamp: bool,
    /// The device's time zone: minutes from UTC and the summer time rule, as
    /// [`crate::stdfb::local_time`] takes them.
    pub utc_offset_min: i32,
    pub dst: u8,
    /// The records in memory: first byte, bytes from one to the next, how many.
    pub base: u32,
    pub stride: u32,
    pub rows: u32,
    pub columns: Vec<Column>,
}

impl CsvObject {
    /// Whether everything lies in the first `end` bytes of memory and within the limits.
    pub fn valid(&self, end: u32) -> bool {
        let fits = |at: u32, n: u64| at as u64 + n <= end as u64;
        let data = self.stride as u64 * self.rows as u64;
        fits(self.addr / 8, SIZE as u64)
            && fits(self.name_chars.0, self.name_chars.1 as u64)
            && self.name_chars.1 <= MAX_NAME_CHARS
            && matches!(self.separator, b',' | b';' | b'\t')
            && (1..=MAX_ROWS).contains(&self.rows)
            && data <= MAX_DATA as u64
            && fits(self.base, data)
            && (1..=MAX_COLUMNS).contains(&self.columns.len())
            && self.columns.iter().all(|c| c.offset as u64 + c.ty.size() as u64 <= self.stride as u64)
    }
}

// ---- Requests and results -----------------------------------------------------------

/// A request of the program, with what it needs from memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Which of the program's CSV objects asks.
    pub object: usize,
    /// The number of its request, for [`finish`].
    pub request: i32,
    /// None: Mode has no meaning.
    pub mode: Option<Mode>,
    pub file_no: i32,
    /// First record of the file to read, from 1 (0 is taken as 1).
    pub row: i32,
    /// Records to write or read; 0: all the DB holds.
    pub rows: i32,
    /// Unix time (UTC, ms), if the device knows it.
    pub time: Option<i64>,
    pub name_chars: Vec<u8>,
    /// The records to write, as they are in memory.
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub status: u32,
    /// Records written or read.
    pub rows: u32,
    /// Records in the file, known after a read.
    pub file_rows: u32,
    /// The record of the file with a value that doesn't fit.
    pub error_row: u32,
    /// The records read, laid out as in memory.
    pub data: Vec<u8>,
}

impl Outcome {
    pub fn error(status: u32) -> Outcome {
        Outcome { status, ..Outcome::default() }
    }
}

/// After a cycle: the request an object made in it, if any.
pub fn take(mem: &mut [u8], objects: &[CsvObject], object: usize) -> Option<Job> {
    let o = &objects[object];
    let at = o.addr / 8;
    let request = mem_i32(mem, at + REQUESTS);
    if request == mem_i32(mem, at + TAKEN) {
        return None;
    }
    put(mem, (at + TAKEN) as usize, &request.to_le_bytes());
    let bytes = |from: u32, n: u32| mem.get(from as usize..(from + n) as usize).map(<[u8]>::to_vec).unwrap_or_default();
    let mode = Mode::from_code(mem_i16(mem, at + MODE));
    let rows = mem_i32(mem, at + ROWS);
    let time = mem.get((at + TIME) as usize..(at + TIME + 8) as usize).map_or(0, |b| i64::from_le_bytes(b.try_into().unwrap()));
    let n = match mode {
        // Too many or too few is for the file work to refuse.
        Some(Mode::Append | Mode::Overwrite) => match rows {
            0 => o.rows,
            _ => (rows.max(0) as u32).min(o.rows),
        },
        _ => 0,
    };
    Some(Job {
        object,
        request,
        mode,
        file_no: mem_i32(mem, at + FILE_NO),
        row: mem_i32(mem, at + ROW),
        rows,
        time: (time != 0).then_some(time),
        name_chars: bytes(o.name_chars.0, o.name_chars.1 as u32),
        data: bytes(o.base, n * o.stride),
    })
}

/// Between two cycles: puts a result into memory, unless the object has been reset
/// since. Records read go in first, only their columns.
pub fn finish(mem: &mut [u8], o: &CsvObject, request: i32, r: &Outcome) {
    let at = o.addr / 8;
    if mem_i32(mem, at + TAKEN) != request || mem_i32(mem, at + FINISHED) == request {
        return;
    }
    if r.status == 0 {
        for (i, rec) in r.data.chunks_exact(o.stride as usize).take(o.rows as usize).enumerate() {
            for c in &o.columns {
                let from = c.offset as usize;
                let to = (o.base + i as u32 * o.stride + c.offset) as usize;
                put(mem, to, &rec[from..from + c.ty.size() as usize]);
            }
        }
    }
    for (i, v) in [r.status, r.rows, r.file_rows, r.error_row].into_iter().enumerate() {
        put(mem, (at + RESULT) as usize + 4 * i, &v.to_le_bytes());
    }
    put(mem, (at + FINISHED) as usize, &request.to_le_bytes());
}
