//! EtherNet/IP: the TPO_LogixClient technology object, which reads and writes tags of
//! an Allen-Bradley Logix controller (ControlLogix, CompactLogix) by name.
//!
//! As with Modbus, the network runs outside the VM (the plc-logix crate). This module
//! builds the CIP requests of the object's jobs from the PLC memory ([`plan`]) and puts
//! the answers into it ([`done`]), between two cycles. Both sides are little endian, so
//! values are copied as they are; only Bools are packed on the wire.
//!
//! A Logix BOOL array is an array of 32-bit words to the outside: it is read and
//! written by word, and part of a word is changed with Read Modify Write, which leaves
//! its other bits alone.

use crate::layout::DB_START;
use crate::modbus::{self, bit_place, get_bit, mem_i16, mem_i32, put, set_bit, ClientSettings};
use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

// ---- The block ------------------------------------------------------------------

/// Laid out as the Modbus client's, whose bookkeeping this block shares, but for Port:
/// 44818 doesn't fit an Int.
pub const FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Req", Ty::Bool, 1, Param::In),
    ("Connected", Ty::Bool, 2, Param::Out),
    ("Done", Ty::Bool, 3, Param::Out),
    ("Error", Ty::Bool, 4, Param::Out),
    ("Status", Ty::U32, 8, Param::Out),
    ("Rounds", Ty::I32, 12, Param::Out),
    ("Errors", Ty::I32, 16, Param::Out),
    ("Port", Ty::I32, PORT, Param::Config),
    ("Slot", Ty::I16, 22, Param::Config),
    ("Interval", Ty::I32, 24, Param::Config),
    ("Timeout", Ty::I32, 28, Param::Config),
    ("FailedJob", Ty::I16, 32, Param::Out),
];
/// Internal: the job that failed in the last round, written by the runtime.
const FAILED: u32 = modbus::CLIENT_SIZE;
const PORT: u32 = modbus::CLIENT_SIZE + 4;
pub const SIZE: u32 = modbus::CLIENT_SIZE + 8;

pub const DEFAULT_PORT: u16 = 44818;
/// Most client objects in a program, and jobs in one.
pub const MAX_CLIENTS: usize = 8;
pub const MAX_JOBS: usize = 32;
/// Most bytes of values one job moves, so that request and answer each fit an
/// unconnected message.
pub const MAX_DATA: u32 = 400;
/// Longest request to a tag (service, path and values).
pub const MAX_REQUEST: usize = 480;

/// The block, called by the program.
pub fn execute(m: &mut impl InstanceMem, at: u32, now: i64) {
    modbus::client_execute(m, at, now);
    let failed = if m.get_bool(at + 4) { m.get_i16(at + FAILED) } else { 0 };
    m.set_i16(at + 32, failed);
}

// ---- Jobs -----------------------------------------------------------------------

/// Data types of a Logix tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagType {
    Bool,
    Sint,
    Int,
    Dint,
    Real,
}

/// CIP type code of the 32-bit words of a BOOL array.
const DWORD: u16 = 0xD3;

impl TagType {
    pub const ALL: [TagType; 5] = [TagType::Bool, TagType::Sint, TagType::Int, TagType::Dint, TagType::Real];

    /// The CIP type code.
    pub fn code(self) -> u16 {
        match self {
            TagType::Bool => 0xC1,
            TagType::Sint => 0xC2,
            TagType::Int => 0xC3,
            TagType::Dint => 0xC4,
            TagType::Real => 0xCA,
        }
    }

    pub fn from_code(c: u16) -> Option<TagType> {
        TagType::ALL.into_iter().find(|t| t.code() == c)
    }

    /// Size of a value in PLC memory, in bytes.
    pub fn size(self) -> u32 {
        match self {
            TagType::Bool | TagType::Sint => 1,
            TagType::Int => 2,
            TagType::Dint | TagType::Real => 4,
        }
    }

    /// Most values one job moves. Bools: whole words, wherever the first bit is.
    pub fn max_count(self) -> u16 {
        match self {
            TagType::Bool => (8 * MAX_DATA - 31) as u16,
            t => (MAX_DATA / t.size()) as u16,
        }
    }
}

/// One tag read or written every round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Written to the controller, rather than read from it.
    pub write: bool,
    pub ty: TagType,
    /// The tag as the user wrote it, for messages.
    pub tag: String,
    /// Its CIP path. For a BOOL array, that of the array.
    pub path: Vec<u8>,
    /// For a BOOL array: the first bit.
    pub first_bit: Option<u32>,
    pub count: u16,
    /// Bit address of the first local value.
    pub local: u32,
}

impl Job {
    /// The 32-bit words of a BOOL array the job touches: (first, words).
    fn words(&self, first: u32) -> (u32, u32) {
        (first / 32, (first + self.count as u32).div_ceil(32) - first / 32)
    }

    /// Whether the job can be sent, and stays within `end` bytes of memory.
    pub fn valid(&self, end: u32) -> bool {
        let bits = match self.ty {
            TagType::Bool if self.local / 8 < DB_START => self.count as u64,
            t => 8 * t.size() as u64 * self.count as u64,
        };
        let aligned = self.ty == TagType::Bool || self.local.is_multiple_of(8);
        let array = self.ty == TagType::Bool && (self.count == 1 || self.first_bit.is_some());
        (1..=self.ty.max_count()).contains(&self.count)
            && (array || self.ty != TagType::Bool && self.first_bit.is_none())
            && self.first_bit.is_none_or(|b| b < 1 << 30)
            && aligned
            && self.local as u64 + bits <= 8 * end as u64
            && !self.path.is_empty()
            && self.path.len().is_multiple_of(2)
            && self.longest_request() <= MAX_REQUEST
    }

    /// Bytes of its longest request.
    pub fn longest_request(&self) -> usize {
        let data = match (self.write, self.ty) {
            (false, _) => 0,
            (true, TagType::Bool) if self.first_bit.is_some() => 4 * (self.count as usize).div_ceil(32) + 4,
            (true, t) => (t.size() * self.count as u32) as usize,
        };
        // Service, path size and path with an index; type, count and data.
        2 + self.path.len() + 6 + 4 + data
    }
}

/// A client of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogixClient {
    /// Bit address of the TPO_LogixClient instance.
    pub addr: u32,
    /// The controller's host name or IPv4 address.
    pub host: String,
    pub jobs: Vec<Job>,
}

/// Appends a tag or member name to a CIP path.
pub fn push_name(path: &mut Vec<u8>, name: &str) {
    path.push(0x91);
    path.push(name.len() as u8);
    path.extend_from_slice(name.as_bytes());
    if !name.len().is_multiple_of(2) {
        path.push(0);
    }
}

/// Appends an array index to a CIP path.
pub fn push_index(path: &mut Vec<u8>, i: u32) {
    if let Ok(i) = u8::try_from(i) {
        path.extend_from_slice(&[0x28, i]);
    } else if let Ok(i) = u16::try_from(i) {
        path.extend_from_slice(&[0x29, 0]);
        path.extend_from_slice(&i.to_le_bytes());
    } else {
        path.extend_from_slice(&[0x2A, 0]);
        path.extend_from_slice(&i.to_le_bytes());
    }
}

// ---- Requests and answers --------------------------------------------------------

pub const READ_TAG: u8 = 0x4C;
pub const WRITE_TAG: u8 = 0x4D;
pub const READ_MODIFY_WRITE: u8 = 0x4E;

/// Statuses of our own; those of the controller have the CIP general status in the
/// low word (1 to 255) and its extended status in the high word.
pub use crate::modbus::{STATUS_BAD_ANSWER, STATUS_CLOSED, STATUS_CONNECT_FAILED, STATUS_HOST_NOT_FOUND, STATUS_TIMEOUT};
/// The device refused the session, or a message in it, at the EtherNet/IP level.
pub const STATUS_NO_SESSION: u32 = 0x8006;
/// The tag has another data type than the job.
pub const STATUS_WRONG_TYPE: u32 = 0x8007;

/// What a client should do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Enable is FALSE or the PLC is in STOP: disconnect.
    Off,
    /// Connected, but no round is due.
    Wait(ClientSettings, i16),
    /// Send these requests one by one, in this order.
    Round(ClientSettings, i16, Vec<Request>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The job it belongs to, from 0. One job may need several requests.
    pub job: usize,
    pub cip: Vec<u8>,
}

/// Between two cycles: what to do now, with the values to write taken now. `due`: the
/// interval has passed. The settings come with the controller's slot (-1: no route).
pub fn plan(mem: &mut [u8], c: &LogixClient, running: bool, due: bool) -> Plan {
    let at = c.addr / 8;
    let slot = mem_i16(mem, at + 22).clamp(-1, 255);
    let port = mem_i32(mem, at + PORT).clamp(1, 65535) as u16;
    let set = |s| ClientSettings { port, ..s };
    match modbus::round_due(mem, at, running, due) {
        modbus::Due::Off => Plan::Off,
        modbus::Due::Wait(s) => Plan::Wait(set(s), slot),
        modbus::Due::Now(s) => {
            let mut list = Vec::new();
            for (job, j) in c.jobs.iter().enumerate() {
                list.extend(requests(mem, j).into_iter().map(|cip| Request { job, cip }));
            }
            Plan::Round(set(s), slot, list)
        }
    }
}

fn header(service: u8, j: &Job, word: Option<u32>) -> Vec<u8> {
    let mut path = j.path.clone();
    if let Some(w) = word {
        push_index(&mut path, w);
    }
    let mut r = vec![service, (path.len() / 2) as u8];
    r.extend_from_slice(&path);
    r
}

fn requests(mem: &[u8], j: &Job) -> Vec<Vec<u8>> {
    let local = |i: u32| {
        let (byte, bit) = bit_place(j.local, i);
        get_bit(mem, byte, bit)
    };
    match (j.write, j.first_bit) {
        (false, first) => {
            let (word, n) = match first {
                Some(b) => {
                    let (w, n) = j.words(b);
                    (Some(w), n as u16)
                }
                None => (None, j.count),
            };
            let mut r = header(READ_TAG, j, word);
            r.extend_from_slice(&n.to_le_bytes());
            vec![r]
        }
        (true, Some(first)) => {
            let (start, n) = j.words(first);
            let end = first + j.count as u32;
            // The bits of word `w` to write: (which, their values).
            let word = |w: u32| {
                let (mut mask, mut value) = (0u32, 0u32);
                for b in (32 * w).max(first)..(32 * w + 32).min(end) {
                    mask |= 1 << (b % 32);
                    value |= (local(b - first) as u32) << (b % 32);
                }
                (mask, value)
            };
            let mut out: Vec<Vec<u8>> = Vec::new();
            let mut w = start;
            while w < start + n {
                let (mask, value) = word(w);
                if mask != u32::MAX {
                    let mut r = header(READ_MODIFY_WRITE, j, Some(w));
                    r.extend_from_slice(&4u16.to_le_bytes());
                    r.extend_from_slice(&value.to_le_bytes()); // OR: bits to set.
                    r.extend_from_slice(&(value | !mask).to_le_bytes()); // AND: 0 clears.
                    out.push(r);
                    w += 1;
                    continue;
                }
                let full: Vec<u32> = (w..start + n).map(word).take_while(|x| x.0 == u32::MAX).map(|x| x.1).collect();
                let mut r = header(WRITE_TAG, j, Some(w));
                r.extend_from_slice(&DWORD.to_le_bytes());
                r.extend_from_slice(&(full.len() as u16).to_le_bytes());
                full.iter().for_each(|v| r.extend_from_slice(&v.to_le_bytes()));
                out.push(r);
                w += full.len() as u32;
            }
            out
        }
        (true, None) => {
            let mut r = header(WRITE_TAG, j, None);
            r.extend_from_slice(&j.ty.code().to_le_bytes());
            r.extend_from_slice(&j.count.to_le_bytes());
            if j.ty == TagType::Bool {
                r.push(if local(0) { 0xFF } else { 0 });
            } else {
                let at = (j.local / 8) as usize;
                r.extend_from_slice(mem.get(at..at + (j.ty.size() * j.count as u32) as usize).unwrap_or(&[]));
            }
            vec![r]
        }
    }
}

/// Splits a CIP answer to `service`: its data, or a status.
fn answer_data(service: u8, a: &[u8]) -> Result<&[u8], u32> {
    let (&[reply, _, status, ext], rest) = a.split_first_chunk::<4>().ok_or(STATUS_BAD_ANSWER)?;
    let extended = rest.get(..2 * ext as usize).ok_or(STATUS_BAD_ANSWER)?;
    // An answer to another service comes from the route (Unconnected Send), with an error.
    if status != 0 {
        let e = extended.first_chunk::<2>().map_or(0, |b| u16::from_le_bytes(*b));
        return Err((e as u32) << 16 | status as u32);
    }
    if reply != service | 0x80 {
        return Err(STATUS_BAD_ANSWER);
    }
    Ok(&rest[extended.len()..])
}

/// Checks an answer and, for a read, puts its values into memory (only in RUN).
/// Returns the status.
fn take_answer(mem: &mut [u8], j: &Job, req: &[u8], answer: &[u8], running: bool) -> u32 {
    let data = match answer_data(req[0], answer) {
        Ok(d) => d,
        Err(s) => return s,
    };
    if j.write {
        return 0;
    }
    let Some((ty, data)) = data.split_first_chunk::<2>() else { return STATUS_BAD_ANSWER };
    let ty = u16::from_le_bytes(*ty);
    let (want, need) = match j.first_bit {
        Some(b) => (DWORD, 4 * j.words(b).1 as usize),
        None => (j.ty.code(), (j.ty.size() * j.count as u32) as usize),
    };
    if ty != want {
        return STATUS_WRONG_TYPE;
    }
    let Some(data) = data.get(..need) else { return STATUS_BAD_ANSWER };
    if !running {
        return 0;
    }
    match (j.ty, j.first_bit) {
        (TagType::Bool, first) => {
            for i in 0..j.count as u32 {
                let v = match first {
                    Some(b) => {
                        let b = (b % 32 + i) as usize;
                        data[b / 8] >> (b % 8) & 1 != 0
                    }
                    None => data[0] != 0,
                };
                let (byte, bit) = bit_place(j.local, i);
                set_bit(mem, byte, bit, v);
            }
        }
        _ => put(mem, (j.local / 8) as usize, data),
    }
    0
}

/// Between two cycles, after a round: takes the answers, in the order of the requests.
/// A round stops at its first failure, so there may be fewer answers than requests.
/// Returns the job that failed (from 0) and its status, if one did.
pub fn done(mem: &mut [u8], c: &LogixClient, running: bool, requests: &[Request], answers: &[Result<Vec<u8>, u32>], connected: bool) -> Option<(usize, u32)> {
    let mut failed = None;
    for (r, a) in requests.iter().zip(answers) {
        let Some(j) = c.jobs.get(r.job) else { continue };
        let status = match a {
            Ok(a) => take_answer(mem, j, &r.cip, a, running),
            Err(s) => *s,
        };
        if status != 0 {
            failed = Some((r.job, status));
            break;
        }
    }
    if failed.is_none() && answers.len() < requests.len() {
        failed = Some((requests[answers.len()].job, STATUS_CLOSED));
    }
    let at = c.addr / 8;
    // A lost connection is no job's fault.
    let job = failed.filter(|f| !is_connection(f.1)).map_or(0, |f| f.0 as i16 + 1);
    put(mem, (at + FAILED) as usize, &job.to_le_bytes());
    modbus::round_done(mem, at, failed.map_or(0, |f| f.1), connected);
    failed
}

/// Whether a status is about the connection, not about a job.
pub fn is_connection(s: u32) -> bool {
    matches!(s, STATUS_CONNECT_FAILED | STATUS_CLOSED | STATUS_HOST_NOT_FOUND | STATUS_NO_SESSION | STATUS_TIMEOUT)
}

/// Whether an answer is good (its values may still have the wrong type).
pub fn accepted(service: u8, answer: &[u8]) -> bool {
    answer_data(service, answer).is_ok()
}

/// Tells the block whether it is connected.
pub fn set_connected(mem: &mut [u8], c: &LogixClient, connected: bool) {
    modbus::set_connected(mem, c.addr / 8, connected);
}

/// A short text for a status code.
pub fn status_text(s: u32) -> &'static str {
    match (s & 0xFFFF, s >> 16) {
        (0, _) => "OK",
        (STATUS_CONNECT_FAILED, _) => "cannot connect to the controller",
        (STATUS_TIMEOUT, _) => "no answer within Timeout",
        (STATUS_CLOSED, _) => "connection closed",
        (STATUS_BAD_ANSWER, _) => "bad answer",
        (STATUS_HOST_NOT_FOUND, _) => "host name not found",
        (STATUS_NO_SESSION, _) => "the device refused the EtherNet/IP message or session",
        (STATUS_WRONG_TYPE, _) => "the tag has another data type than the job",
        (0x01, 0x0204) => "no answer from the controller's slot (check Slot)",
        (0x01, 0x0311 | 0x0312 | 0x0315) => "no controller in that slot (check Slot)",
        (0x01, _) => "cannot reach the controller through its rack (check Slot)",
        (0x02, _) => "the controller is out of resources; it will be asked again",
        (0x04 | 0x05, _) => "tag not found (check its name and index, and that External Access is not None)",
        (0x06 | 0x11, _) => "the answer is too long; read fewer values",
        (0x08, _) => "the device doesn't support tag access",
        (0x0F, _) => "no permission (check the tag's External Access, or the controller's security)",
        (0x10, _) => "the controller can't do this in its present mode",
        (0x0E, _) => "the tag can't be written",
        (0x13 | 0x15, _) => "wrong amount of data",
        (0x26, _) => "wrong path (check the tag name)",
        (0xFF, 0x2101) => "the controller's key switch doesn't allow it",
        (0xFF, 0x2104 | 0x2105) => "past the end of the array",
        (0xFF, 0x2107) => "the tag has another data type than the job",
        _ => "refused by the controller",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::M_START;

    const AT: u32 = M_START + 512;

    fn job(write: bool, ty: TagType, tag: &str, first_bit: Option<u32>, count: u16, local: u32) -> Job {
        let mut path = Vec::new();
        push_name(&mut path, tag);
        Job { write, ty, tag: tag.into(), path, first_bit, count, local }
    }

    fn cips(mem: &[u8], j: &Job) -> Vec<Vec<u8>> {
        assert!(j.valid(mem.len() as u32), "{j:?}");
        let r = requests(mem, j);
        assert!(r.iter().all(|r| r.len() <= j.longest_request()));
        r
    }

    fn mem() -> Vec<u8> {
        vec![0; DB_START as usize + 512]
    }

    #[test]
    fn paths() {
        let mut p = Vec::new();
        push_name(&mut p, "abc");
        push_index(&mut p, 255);
        push_index(&mut p, 256);
        push_index(&mut p, 0x1_0000);
        assert_eq!(p, [0x91, 3, b'a', b'b', b'c', 0, 0x28, 255, 0x29, 0, 0, 1, 0x2A, 0, 0, 0, 1, 0]);
    }

    #[test]
    fn values_are_copied() {
        let mut m = mem();
        let at = DB_START as usize;
        m[at..at + 8].copy_from_slice(&[14, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]);
        let w = job(true, TagType::Dint, "Size", None, 2, 8 * DB_START);
        assert_eq!(cips(&m, &w), [[&[0x4D, 3, 0x91, 4][..], b"Size", &[0xC4, 0, 2, 0, 14, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]].concat()]);
        let r = job(false, TagType::Real, "Rate", None, 1, 8 * (DB_START + 16));
        let q = cips(&m, &r).remove(0);
        assert_eq!(q, [&[0x4C, 3, 0x91, 4][..], b"Rate", &[1, 0]].concat());
        let good = [0xCC, 0, 0, 0, 0xCA, 0, 0, 0, 0x20, 0x41];
        // In STOP the value is left alone.
        assert_eq!(take_answer(&mut m, &r, &q, &good, false), 0);
        assert_eq!(m[at + 16..at + 20], [0; 4]);
        assert_eq!(take_answer(&mut m, &r, &q, &good, true), 0);
        assert_eq!(m[at + 16..at + 20], 10.0f32.to_le_bytes());
        for (a, want) in [
            (&[0xCC, 0, 0, 0, 0xC4, 0, 1, 0, 0, 0][..], STATUS_WRONG_TYPE),
            (&[0xCC, 0, 0, 0, 0xCA, 0, 1], STATUS_BAD_ANSWER),
            (&[0xCC, 0, 5, 0], 5),
            (&[0xCC, 0, 0xFF, 1, 5, 0x21], 0x2105_00FF),
            // The route failed: the Unconnected Send answers.
            (&[0xD2, 0, 1, 1, 0x12, 3], 0x0312_0001),
            (&[0xCD, 0, 0, 0], STATUS_BAD_ANSWER),
            (&[0xCC, 0, 1, 9], STATUS_BAD_ANSWER),
            (&[], STATUS_BAD_ANSWER),
        ] {
            assert_eq!(take_answer(&mut m, &r, &q, a, true), want, "{a:02X?}");
        }
    }

    #[test]
    fn single_bools() {
        let mut m = mem();
        // %M10.3, a bit; the others of its byte stay.
        let local = 8 * (M_START + 10) + 3;
        m[(M_START + 10) as usize] = 0b0000_1000;
        let w = job(true, TagType::Bool, "Go", None, 1, local);
        assert_eq!(cips(&m, &w), [[&[0x4D, 2, 0x91, 2][..], b"Go", &[0xC1, 0, 1, 0, 0xFF]].concat()]);
        let r = job(false, TagType::Bool, "Go", None, 1, local + 1);
        let q = cips(&m, &r).remove(0);
        assert_eq!(take_answer(&mut m, &r, &q, &[0xCC, 0, 0, 0, 0xC1, 0, 0xFF], true), 0);
        assert_eq!(m[(M_START + 10) as usize], 0b0001_1000);
    }

    #[test]
    fn bool_arrays_go_by_word() {
        let mut m = mem();
        // Bits 30 to 99: two of word 0, words 1 and 2 whole, four of word 3.
        let db = DB_START as usize;
        for i in [0, 2, 69] {
            m[db + i] = 1;
        }
        let w = job(true, TagType::Bool, "Fl", Some(30), 70, 8 * DB_START);
        let head = |service: u8, word: u8| [&[service, 3, 0x91, 2][..], b"Fl", &[0x28, word]].concat();
        let masks = |or: u32, and: u32| [&4u16.to_le_bytes()[..], &or.to_le_bytes(), &and.to_le_bytes()].concat();
        assert_eq!(
            cips(&m, &w),
            [
                [head(0x4E, 0), masks(1 << 30, 0x7FFF_FFFF)].concat(),
                [head(0x4D, 1), vec![0xD3, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0]].concat(),
                [head(0x4E, 3), masks(1 << 3, 0xFFFF_FFF8)].concat(),
            ]
        );
        let r = job(false, TagType::Bool, "Fl", Some(30), 5, 8 * (DB_START + 100));
        let q = cips(&m, &r).remove(0);
        assert_eq!(q, [head(0x4C, 0), vec![2, 0]].concat());
        assert_eq!(take_answer(&mut m, &r, &q, &[0xCC, 0, 0, 0, 0xD3, 0, 0, 0, 0, 0x80, 0b101, 0, 0, 0], true), 0);
        assert_eq!(m[db + 100..db + 105], [0, 1, 1, 0, 1]);
        // The largest jobs fit.
        for write in [false, true] {
            let j = job(write, TagType::Bool, "Fl", Some(31), TagType::Bool.max_count(), 8 * M_START);
            cips(&m, &j);
            assert_eq!(j.words(31).1, 100);
        }
        assert!(!job(false, TagType::Bool, "Fl", None, 2, 0).valid(1000));
    }

    #[test]
    fn rounds_and_their_failures() {
        let mut m = mem();
        let c = LogixClient {
            addr: 8 * AT,
            host: "x".into(),
            jobs: vec![job(false, TagType::Int, "A", None, 1, 8 * M_START), job(true, TagType::Bool, "F", Some(31), 2, 8 * M_START)],
        };
        assert_eq!(plan(&mut m, &c, true, true), Plan::Off);
        m[AT as usize] = 1;
        put(&mut m, (AT + 24) as usize, &50i32.to_le_bytes());
        put(&mut m, (AT + 22) as usize, &(-1i16).to_le_bytes());
        assert!(matches!(plan(&mut m, &c, true, false), Plan::Wait(_, -1)));
        let Plan::Round(s, -1, reqs) = plan(&mut m, &c, true, true) else { panic!() };
        assert_eq!(s.interval_ms, 50);
        assert_eq!(reqs.iter().map(|r| r.job).collect::<Vec<_>>(), [0, 1, 1]);
        let read = |m: &[u8], o: u32| mem_i32(m, AT + o);
        let ok = Ok(vec![0xCC, 0, 0, 0, 0xC3, 0, 7, 0]);
        let answers = [ok.clone(), Ok(vec![0xCE, 0, 5, 0])];
        assert_eq!(done(&mut m, &c, true, &reqs, &answers, true), Some((1, 5)));
        assert_eq!(m[M_START as usize], 7);
        struct Mem<'a>(&'a mut [u8]);
        impl InstanceMem for Mem<'_> {
            fn get_bool(&self, b: u32) -> bool {
                self.0[b as usize] != 0
            }
            fn set_bool(&mut self, b: u32, v: bool) {
                self.0[b as usize] = v as u8;
            }
            fn get_i32(&self, b: u32) -> i32 {
                mem_i32(self.0, b)
            }
            fn set_i32(&mut self, b: u32, v: i32) {
                put(self.0, b as usize, &v.to_le_bytes());
            }
            fn get_i16(&self, b: u32) -> i16 {
                mem_i16(self.0, b)
            }
            fn set_i16(&mut self, b: u32, v: i16) {
                put(self.0, b as usize, &v.to_le_bytes());
            }
            fn get_i64(&self, _: u32) -> i64 {
                0
            }
            fn set_i64(&mut self, _: u32, _: i64) {}
        }
        execute(&mut Mem(&mut m), AT, 0);
        assert_eq!((m[AT as usize + 2], m[AT as usize + 4], read(&m, 8), mem_i16(&m, AT + 32)), (1, 1, 5, 2));
        // A lost connection names no job; a good round clears it all.
        assert_eq!(done(&mut m, &c, true, &reqs, &[ok.clone(), Err(STATUS_TIMEOUT)], false), Some((1, STATUS_TIMEOUT)));
        execute(&mut Mem(&mut m), AT, 0);
        assert_eq!((m[AT as usize + 2], mem_i16(&m, AT + 32)), (0, 0));
        assert_eq!(done(&mut m, &c, true, &reqs, &[ok, Ok(vec![0xCE, 0, 0, 0]), Ok(vec![0xCE, 0, 0, 0])], true), None);
        execute(&mut Mem(&mut m), AT, 0);
        assert_eq!((m[AT as usize + 3], m[AT as usize + 4], read(&m, 8), read(&m, 12), read(&m, 16)), (1, 0, 0, 1, 2));
    }
}
