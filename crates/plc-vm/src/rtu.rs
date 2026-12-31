//! Modbus RTU: the TPO_ModbusRTUMaster and TPO_ModbusRTUSlave technology objects.
//!
//! Requests and answers mean the same as over TCP, so [`crate::modbus`] builds and
//! answers them. This module holds what is different on a serial line: the frames
//! (unit, PDU, CRC-16), finding them in the bytes received, and a master that asks
//! several slaves, where one that doesn't answer must not stop the others.
//!
//! The serial port itself is outside the VM (the plc-modbus crate).

use crate::modbus::{self as mb, ClientSettings, Due, Job, ModbusServer};
use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param};
use alloc::string::String;
use alloc::vec::Vec;

/// Most serial ports (masters and slaves) of a program.
pub const MAX_PORTS: usize = 8;
/// Highest unit (slave address) on a line; 0 is a broadcast.
pub const MAX_UNIT: u8 = 247;

/// The first 64 bytes are laid out as the TCP client's, whose code runs this block too.
pub const MASTER_FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Req", Ty::Bool, 1, Param::In),
    ("PortOpen", Ty::Bool, 2, Param::Out),
    ("Done", Ty::Bool, 3, Param::Out),
    ("Error", Ty::Bool, 4, Param::Out),
    ("Status", Ty::U32, 8, Param::Out),
    ("Rounds", Ty::I32, 12, Param::Out),
    ("Errors", Ty::I32, 16, Param::Out),
    ("FailedJob", Ty::I16, 20, Param::Out),
    ("Interval", Ty::I32, 24, Param::Config),
    ("Timeout", Ty::I32, 28, Param::Config),
    ("WordOrder", Ty::I16, 32, Param::Config),
    ("Baud", Ty::I32, 64, Param::Config),
    ("Parity", Ty::I16, 68, Param::Config),
    ("StopBits", Ty::I16, 70, Param::Config),
];
/// Internal: the job that failed in the last round, from the runtime.
const M_FAILED: u32 = 72;
pub const MASTER_SIZE: u32 = 80;

/// The first 48 bytes are laid out as the TCP server's; Errors is its Address.
pub const SLAVE_FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Active", Ty::Bool, 1, Param::Out),
    ("Written", Ty::Bool, 2, Param::Out),
    ("Requests", Ty::I32, 4, Param::Out),
    ("Writes", Ty::I32, 8, Param::Out),
    ("Errors", Ty::I32, 12, Param::Out),
    ("UnitId", Ty::I16, 16, Param::Config),
    ("HoldDB", Ty::I16, 18, Param::Config),
    ("WordOrder", Ty::I16, 20, Param::Config),
    ("Baud", Ty::I32, 48, Param::Config),
    ("Parity", Ty::I16, 52, Param::Config),
    ("StopBits", Ty::I16, 54, Param::Config),
];
pub const SLAVE_SIZE: u32 = 56;

/// Status codes of the master, besides the slaves' exception codes and the TCP
/// client's STATUS_TIMEOUT and STATUS_BAD_ANSWER.
pub const STATUS_PORT: u32 = 0x8006;
pub const STATUS_CHECKSUM: u32 = 0x8007;

/// How a serial port is set: always 8 data bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub baud: u32,
    /// 0 none, 1 odd, 2 even.
    pub parity: u8,
    pub stop_bits: u8,
}

impl Line {
    fn read(mem: &[u8], at: u32) -> Line {
        Line {
            baud: mb::mem_i32(mem, at).clamp(300, 921_600) as u32,
            parity: mb::mem_i16(mem, at + 4).clamp(0, 2) as u8,
            stop_bits: mb::mem_i16(mem, at + 6).clamp(1, 2) as u8,
        }
    }

    /// Time `n` characters take on the line, in µs.
    pub fn chars_us(&self, n: usize) -> u64 {
        let bits = 9 + (self.parity != 0) as u64 + self.stop_bits as u64;
        (n as u64 * bits * 1_000_000).div_ceil(self.baud.max(1) as u64)
    }

    /// The silence between two frames: 3.5 characters, and at least 1.75 ms.
    pub fn silence_us(&self) -> u64 {
        (self.chars_us(7) / 2).max(1750)
    }
}

/// One request of a master: a job, and the slave it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtuJob {
    pub unit: u8,
    pub job: Job,
}

/// A Modbus RTU master of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtuMaster {
    /// Bit address of the TPO_ModbusRTUMaster instance.
    pub addr: u32,
    /// The serial port: /dev/ttyUSB0.
    pub port: String,
    pub high_first: bool,
    pub jobs: Vec<RtuJob>,
}

/// A Modbus RTU slave of a program: what it answers from, and its serial port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RtuSlave {
    /// `port` is 0: there is no TCP port.
    pub server: ModbusServer,
    pub port: String,
}

/// The master block, called by the program.
pub fn master_execute(m: &mut impl InstanceMem, at: u32, now: i64) {
    mb::client_execute(m, at, now);
    m.set_i16(at + 20, m.get_i16(at + M_FAILED));
}

/// The slave block, called by the program.
pub fn slave_execute(m: &mut impl InstanceMem, at: u32, now: i64) {
    mb::server_execute(m, at, now);
}

// ---- Frames --------------------------------------------------------------------

/// CRC-16/Modbus.
pub fn crc16(bytes: &[u8]) -> u16 {
    crate::serial::checksum(2, bytes)
}

/// A frame: unit, PDU and CRC (low byte first).
pub fn frame(unit: u8, pdu: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(pdu.len() + 3);
    f.push(unit);
    f.extend_from_slice(pdu);
    f.extend_from_slice(&crc16(&f).to_le_bytes());
    f
}

/// Whether these bytes are one whole frame.
fn good(f: &[u8]) -> bool {
    f.len() >= 4 && crc16(&f[..f.len() - 2]).to_le_bytes() == f[f.len() - 2..]
}

/// The length of the request frame that starts with these bytes; None: not known (yet).
fn request_len(b: &[u8]) -> Option<usize> {
    match *b.get(1)? {
        1..=6 => Some(8),
        15 | 16 => Some(9 + *b.get(6)? as usize),
        _ => None,
    }
}

/// Finds the answer of `unit` to a request with function `f` in the bytes received,
/// after any stray ones (line drivers often add one when they switch direction).
pub fn find_answer(b: &[u8], unit: u8, f: u8) -> Option<Vec<u8>> {
    for (k, w) in b.windows(4).enumerate() {
        if w[0] != unit || w[1] & 0x7F != f {
            continue;
        }
        let len = match w[1] {
            x if x & 0x80 != 0 => 5,
            1..=4 => 5 + w[2] as usize,
            _ => 8,
        };
        if let Some(a) = b.get(k..k + len).filter(|a| good(a)) {
            return Some(a[1..len - 2].to_vec());
        }
    }
    None
}

/// Longest frame.
pub const MAX_FRAME: usize = 256;

/// Finds the requests for one slave among the traffic of its line: other slaves'
/// requests and answers pass by too.
#[derive(Debug, Default)]
pub struct Receiver {
    buf: Vec<u8>,
    /// Frames that failed their checksum.
    pub errors: i32,
}

impl Receiver {
    /// Takes bytes received. Some: a request (unit and PDU) to carry out now.
    pub fn push(&mut self, bytes: &[u8], unit: u8) -> Option<(u8, Vec<u8>)> {
        self.buf.extend_from_slice(bytes);
        while let Some(len) = request_len(&self.buf).filter(|n| *n <= self.buf.len()) {
            if !good(&self.buf[..len]) {
                break;
            }
            let f: Vec<u8> = self.buf.drain(..len).collect();
            // Much after it: the master has gone on without an answer, and one now
            // would disturb the line. A stray byte or two may follow, though.
            if (f[0] == unit || f[0] == 0) && self.buf.len() < 4 {
                self.buf.clear();
                return Some((f[0], f[1..len - 2].to_vec()));
            }
        }
        // Never a frame: noise, or a line without pauses.
        if self.buf.len() > 4 * MAX_FRAME {
            self.buf.clear();
            self.errors = self.errors.wrapping_add(1);
        }
        None
    }

    /// The line is silent: what is left was no request, or one after something else.
    pub fn silence(&mut self, unit: u8) -> Option<(u8, Vec<u8>)> {
        if self.buf.is_empty() {
            return None;
        }
        let b = core::mem::take(&mut self.buf);
        let mine = |u: u8| u == unit || u == 0;
        // A whole frame: another slave's answer, or a function this one doesn't know.
        if good(&b) {
            return (b[0] == unit).then(|| (b[0], b[1..b.len() - 2].to_vec()));
        }
        // A request at the end, after an answer or stray bytes.
        for k in 1..b.len() {
            let f = &b[k..];
            if mine(f[0]) && request_len(f) == Some(f.len()) && good(f) {
                return Some((f[0], f[1..f.len() - 2].to_vec()));
            }
        }
        // Answers and requests of others run together are no error.
        if !(4..b.len() - 3.min(b.len())).any(|k| good(&b[..k])) {
            self.errors = self.errors.wrapping_add(1);
        }
        None
    }
}

// ---- Between two cycles ----------------------------------------------------------

/// What a master should do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Enable is FALSE or the PLC is in STOP: close the port.
    Off,
    /// No round is due.
    Wait(Line, ClientSettings),
    /// Run the jobs: see [`master_step`].
    Round(Line, ClientSettings),
}

pub fn master_plan(mem: &mut [u8], m: &RtuMaster, running: bool, due: bool) -> Plan {
    let at = m.addr / 8;
    match mb::round_due(mem, at, running, due) {
        Due::Off => Plan::Off,
        Due::Wait(c) => Plan::Wait(Line::read(mem, at + 64), c),
        Due::Now(c) => Plan::Round(Line::read(mem, at + 64), c),
    }
}

/// The request PDU of job `i`, with the local values as they are now. None: the
/// master was stopped meanwhile.
pub fn master_request(mem: &[u8], m: &RtuMaster, i: usize, running: bool) -> Option<Vec<u8>> {
    let on = running && mem.get((m.addr / 8) as usize).is_some_and(|b| b & 1 != 0);
    on.then(|| mb::request(mem, m.high_first, &m.jobs[i].job))
}

/// Takes the answer to job `i`. Returns its status, 0 if all is well.
pub fn master_answer(mem: &mut [u8], m: &RtuMaster, i: usize, req: &[u8], answer: &[u8], running: bool) -> u32 {
    mb::take_answer(mem, m.high_first, &m.jobs[i].job, req, answer, running)
}

/// Records a round: the first job that failed (counted from 0) and its status, if any.
/// A round without the port has no job to blame.
pub fn master_done(mem: &mut [u8], m: &RtuMaster, status: u32, job: Option<usize>, open: bool) {
    let at = m.addr / 8;
    let n = job.map_or(0, |j| j as i16 + 1);
    mb::put(mem, (at + M_FAILED) as usize, &n.to_le_bytes());
    mb::round_done(mem, at, status, open);
}

pub fn master_open(mem: &mut [u8], m: &RtuMaster, open: bool) {
    mb::set_connected(mem, m.addr / 8, open);
}

/// The settings of a slave: its line and its unit.
pub fn slave_settings(mem: &[u8], s: &RtuSlave) -> (Line, u8) {
    let at = s.server.addr / 8;
    (Line::read(mem, at + 48), mb::mem_i16(mem, at + 16).clamp(1, MAX_UNIT as i16) as u8)
}

/// Tells the slave block whether its port is open, and how many bad frames came.
pub fn slave_status(mem: &mut [u8], s: &RtuSlave, open: bool, errors: i32) {
    mb::server_network(mem, &s.server, open, errors as u32);
}

/// A short text for a status of a master.
pub fn status_text(s: u32) -> &'static str {
    match s {
        1 => "illegal function (the slave doesn't support it)",
        2 => "illegal data address (not in the slave)",
        4 => "slave device failure",
        6 => "slave busy",
        STATUS_PORT => "the serial port cannot be opened, or was lost",
        STATUS_CHECKSUM => "bad checksum: noise, or another baud rate or parity",
        7..=255 => "exception from the slave",
        s => mb::status_text(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn frames_and_crc() {
        // From the Modbus over serial line specification, and a common example.
        assert_eq!(frame(2, &[7]), vec![0x02, 0x07, 0x41, 0x12]);
        assert_eq!(frame(1, &[3, 0, 0, 0, 10]), vec![1, 3, 0, 0, 0, 10, 0xC5, 0xCD]);
        let l = Line { baud: 9600, parity: 0, stop_bits: 1 };
        assert_eq!(l.chars_us(96), 100_000);
        assert_eq!(l.silence_us(), 3646);
        assert_eq!(Line { baud: 115_200, ..l }.silence_us(), 1750);
    }

    #[test]
    fn answers_are_found() {
        let a = frame(5, &[3, 4, 1, 2, 3, 4]);
        assert_eq!(find_answer(&a, 5, 3), Some(vec![3, 4, 1, 2, 3, 4]));
        assert_eq!(find_answer(&a[..a.len() - 1], 5, 3), None, "not whole yet");
        assert_eq!(find_answer(&a, 6, 3), None, "another slave");
        assert_eq!(find_answer(&a, 5, 4), None, "another function");
        let mut stray = vec![0, 0xFF];
        stray.extend_from_slice(&a);
        stray.push(0);
        assert_eq!(find_answer(&stray, 5, 3), Some(vec![3, 4, 1, 2, 3, 4]));
        assert_eq!(find_answer(&frame(5, &[0x83, 2]), 5, 3), Some(vec![0x83, 2]));
        assert_eq!(find_answer(&frame(5, &[16, 0, 1, 0, 2]), 5, 16), Some(vec![16, 0, 1, 0, 2]));
        let mut bad = a.clone();
        bad[3] ^= 1;
        assert_eq!(find_answer(&bad, 5, 3), None);
    }

    #[test]
    fn a_slave_picks_out_its_requests() {
        let mut r = Receiver::default();
        let read = frame(7, &[3, 0, 0, 0, 2]);
        // Byte by byte.
        for b in &read[..7] {
            assert_eq!(r.push(&[*b], 7), None);
        }
        assert_eq!(r.push(&read[7..], 7), Some((7, vec![3, 0, 0, 0, 2])));
        // Another slave's request, its answer, then one for this slave, with and
        // without the pause between them being seen.
        let (ask, answer) = (frame(8, &[3, 0, 0, 0, 2]), frame(8, &[3, 4, 9, 9, 9, 9]));
        assert_eq!(r.push(&ask, 7), None);
        assert_eq!(r.push(&answer, 7), None);
        assert_eq!(r.silence(7), None);
        assert_eq!(r.push(&read, 7), Some((7, vec![3, 0, 0, 0, 2])));
        let all: Vec<u8> = [&ask[..], &answer, &read].concat();
        assert_eq!(r.push(&all, 7), None);
        assert_eq!(r.silence(7), Some((7, vec![3, 0, 0, 0, 2])));
        assert_eq!(r.errors, 0);
        // A write of several registers, a broadcast, a stray byte before and after.
        let write = frame(7, &[16, 0, 0, 0, 1, 2, 0x12, 0x34]);
        assert_eq!(r.push(&write, 7).unwrap().1.len(), 8);
        assert_eq!(r.push(&frame(0, &[6, 0, 1, 0, 5]), 7), Some((0, vec![6, 0, 1, 0, 5])));
        assert_eq!(r.push(&[&[0][..], &read].concat(), 7), None);
        assert!(r.silence(7).is_some());
        assert!(r.push(&[&read[..], &[0]].concat(), 7).is_some());
        // Too late: the master already asks someone else.
        assert_eq!(r.push(&[&read[..], &ask].concat(), 7), None);
        assert_eq!(r.silence(7), None);
        assert_eq!(r.errors, 0);
        // An unknown function is passed on, to be refused; bad frames are counted.
        assert_eq!(r.push(&frame(7, &[43, 14, 1, 0]), 7), None);
        assert_eq!(r.silence(7), Some((7, vec![43, 14, 1, 0])));
        let mut bad = read.clone();
        bad[4] ^= 0x10;
        assert_eq!(r.push(&bad, 7), None);
        assert_eq!(r.silence(7), None);
        assert_eq!(r.errors, 1);
        r.push(&[1, 2], 7);
        assert_eq!(r.silence(7), None);
        assert_eq!(r.errors, 2);
        // Endless noise doesn't fill the memory.
        for _ in 0..100 {
            r.push(&[0x55; 64], 7);
        }
        assert!(r.buf.len() <= 4 * MAX_FRAME);
    }
}
