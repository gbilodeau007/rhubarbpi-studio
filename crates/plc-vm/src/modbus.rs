//! Modbus TCP: the TPO_ModbusServer (slave) and TPO_ModbusClient (master)
//! technology objects.
//!
//! The network runs outside the VM (the Raspberry Pi runtime and the IDE's
//! simulator use the plc-modbus crate). This module holds everything Modbus means
//! for the PLC, so it can be tested without a network:
//!
//! - the server answers a request PDU from the PLC memory ([`serve`]), between two
//!   cycles: coils are the outputs `%Q`, discrete inputs the inputs `%I`, input
//!   registers the input words `%IW`, holding registers a global DB (or `%MW`);
//! - the client builds the request PDUs of its jobs ([`client_plan`]) and puts the
//!   answers into memory ([`client_done`]), also between two cycles.
//!
//! Memory holds values little endian; a register is the 16-bit word at its place.
//! 32- and 64-bit values (DInt, Real, LReal…) span 2 or 4 registers, which most
//! devices send high word first: with WordOrder 0 the words of each such value
//! (as the compiler found them in the declarations, the "spans") are presented in
//! that order.

use crate::layout::{DB_START, I_SIZE, I_START, Q_SIZE, Q_START};
use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

// ---- The server block --------------------------------------------------------

pub const SERVER_FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Active", Ty::Bool, 1, Param::Out),
    ("Written", Ty::Bool, 2, Param::Out),
    ("Requests", Ty::I32, 4, Param::Out),
    ("Writes", Ty::I32, 8, Param::Out),
    ("Address", Ty::U32, 12, Param::Out),
    ("Port", Ty::I16, 16, Param::Config),
    ("HoldDB", Ty::I16, 18, Param::Config),
    ("WordOrder", Ty::I16, 20, Param::Config),
];
// Internal. The runtime: whether the server listens, the IPv4 address, the totals
// of requests answered and of writes. The block: the totals it has seen.
const S_NET_UP: u32 = 22;
const S_IP: u32 = 24;
const S_REQ_TOTAL: u32 = 28;
const S_WR_TOTAL: u32 = 32;
const S_SEEN_REQ: u32 = 36;
const S_SEEN_WR: u32 = 40;
pub const SERVER_SIZE: u32 = 48;

/// A run of registers holding one 32- or 64-bit value: (first register, registers).
pub type Span = (u16, u8);

/// The Modbus server of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModbusServer {
    /// Bit address of the TPO_ModbusServer instance.
    pub addr: u32,
    pub port: u16,
    /// Byte address and size in bytes of the holding registers' memory.
    pub hold: (u32, u32),
    /// 32- and 64-bit values sent high word first (WordOrder 0).
    pub high_first: bool,
    /// The 32- and 64-bit values among the holding registers, sorted.
    pub spans: Vec<Span>,
}

impl ModbusServer {
    pub fn holding_registers(&self) -> u32 {
        (self.hold.1 / 2).min(0x1_0000)
    }
}

/// The server block, called by the program.
pub fn server_execute(m: &mut impl InstanceMem, at: u32, _now: i64) {
    let enable = m.get_bool(at);
    let req = m.get_i32(at + S_REQ_TOTAL);
    let wr = m.get_i32(at + S_WR_TOTAL);
    let new_req = req.wrapping_sub(m.get_i32(at + S_SEEN_REQ));
    let new_wr = wr.wrapping_sub(m.get_i32(at + S_SEEN_WR));
    m.set_i32(at + S_SEEN_REQ, req);
    m.set_i32(at + S_SEEN_WR, wr);
    m.set_bool(at + 1, enable && m.get_bool(at + S_NET_UP));
    m.set_bool(at + 2, enable && new_wr != 0);
    m.set_i32(at + 4, m.get_i32(at + 4).wrapping_add(new_req));
    m.set_i32(at + 8, m.get_i32(at + 8).wrapping_add(new_wr));
    m.set_i32(at + 12, m.get_i32(at + S_IP));
}

/// Tells the server block whether the server listens, and the device's IPv4 address
/// (192.168.1.5 = 16#C0A80105; 0 when unknown).
pub fn server_network(mem: &mut [u8], s: &ModbusServer, up: bool, ip: u32) {
    let at = (s.addr / 8) as usize;
    if let Some(b) = mem.get_mut(at + S_NET_UP as usize) {
        *b = up as u8;
    }
    put(mem, at + S_IP as usize, &ip.to_le_bytes());
}

/// Whether the program takes writes from clients (Enable is TRUE).
pub fn server_enabled(mem: &[u8], s: &ModbusServer) -> bool {
    mem.get((s.addr / 8) as usize).is_some_and(|b| b & 1 != 0)
}

// ---- The protocol ------------------------------------------------------------

pub const READ_COILS: u8 = 1;
pub const READ_DISCRETE_INPUTS: u8 = 2;
pub const READ_HOLDING_REGISTERS: u8 = 3;
pub const READ_INPUT_REGISTERS: u8 = 4;
pub const WRITE_SINGLE_COIL: u8 = 5;
pub const WRITE_SINGLE_REGISTER: u8 = 6;
pub const WRITE_MULTIPLE_COILS: u8 = 15;
pub const WRITE_MULTIPLE_REGISTERS: u8 = 16;

/// Exception codes.
pub const ILLEGAL_FUNCTION: u8 = 1;
pub const ILLEGAL_DATA_ADDRESS: u8 = 2;
pub const ILLEGAL_DATA_VALUE: u8 = 3;
/// Answered to writes while the PLC is in STOP or Enable is FALSE.
pub const SERVER_BUSY: u8 = 6;

/// Most coils or discrete inputs one request reads.
pub const MAX_READ_BITS: u16 = 2000;
/// Most registers one request reads.
pub const MAX_READ_REGISTERS: u16 = 125;
/// Most coils one request writes.
pub const MAX_WRITE_BITS: u16 = 1968;
/// Most registers one request writes.
pub const MAX_WRITE_REGISTERS: u16 = 123;

fn exception(function: u8, code: u8) -> Vec<u8> {
    vec![function | 0x80, code]
}

fn be16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

pub(crate) fn put(mem: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(m) = mem.get_mut(at..at + bytes.len()) {
        m.copy_from_slice(bytes);
    }
}

fn add_i32(mem: &mut [u8], at: usize, n: i32) {
    if let Some(b) = mem.get_mut(at..at + 4) {
        let v = i32::from_le_bytes([b[0], b[1], b[2], b[3]]).wrapping_add(n);
        b.copy_from_slice(&v.to_le_bytes());
    }
}

/// The byte address of the memory word that register `reg` of an area shows: the
/// area starts at byte `base`; with `high_first`, the words of a value in `spans`
/// come most significant first.
pub fn register_byte(base: u32, spans: &[Span], high_first: bool, reg: u32) -> u32 {
    let mut word = reg;
    if high_first {
        let i = spans.partition_point(|s| (s.0 as u32) <= reg);
        if let Some(&(start, n)) = i.checked_sub(1).and_then(|i| spans.get(i)) {
            let (start, n) = (start as u32, n as u32);
            if reg < start + n {
                word = start + (n - 1 - (reg - start));
            }
        }
    }
    base + 2 * word
}

pub(crate) fn get_bit(mem: &[u8], base: u32, bit: u32) -> bool {
    mem.get((base + bit / 8) as usize).is_some_and(|b| b >> (bit % 8) & 1 != 0)
}

pub(crate) fn set_bit(mem: &mut [u8], base: u32, bit: u32, on: bool) {
    if let Some(b) = mem.get_mut((base + bit / 8) as usize) {
        let m = 1u8 << (bit % 8);
        if on { *b |= m } else { *b &= !m }
    }
}

fn get_word(mem: &[u8], at: u32) -> u16 {
    let at = at as usize;
    match mem.get(at..at + 2) {
        Some(b) => u16::from_le_bytes([b[0], b[1]]),
        None => 0,
    }
}

fn pack_bits(n: u16, bit: impl Fn(u32) -> bool) -> Vec<u8> {
    let mut out = vec![0u8; n.div_ceil(8) as usize];
    for i in 0..n as u32 {
        if bit(i) {
            out[(i / 8) as usize] |= 1 << (i % 8);
        }
    }
    out
}

/// Answers a request PDU (function code and data, without the MBAP header) from the
/// PLC memory: the answer PDU, or an exception. `running`: the PLC is in RUN.
pub fn serve(mem: &mut [u8], s: &ModbusServer, running: bool, pdu: &[u8]) -> Vec<u8> {
    let at = (s.addr / 8) as usize;
    add_i32(mem, at + S_REQ_TOTAL as usize, 1);
    let Some(&f) = pdu.first() else { return exception(0, ILLEGAL_FUNCTION) };
    let (a, n) = (be16(pdu, 1), be16(pdu, 3));
    let coils = Q_SIZE * 8;
    let inputs = I_SIZE * 8;
    let input_regs = I_SIZE / 2;
    let hold_regs = s.holding_registers();
    let in_range = |a: u16, n: u16, size: u32| a as u32 + n as u32 <= size;
    let writable = running && server_enabled(mem, s);
    let answer = match f {
        READ_COILS | READ_DISCRETE_INPUTS => {
            let (Some(a), Some(n)) = (a, n) else { return exception(f, ILLEGAL_DATA_VALUE) };
            if n == 0 || n > MAX_READ_BITS {
                return exception(f, ILLEGAL_DATA_VALUE);
            }
            let (base, size) = if f == READ_COILS { (Q_START, coils) } else { (I_START, inputs) };
            if !in_range(a, n, size) {
                return exception(f, ILLEGAL_DATA_ADDRESS);
            }
            let bytes = pack_bits(n, |i| get_bit(mem, base, a as u32 + i));
            let mut r = vec![f, bytes.len() as u8];
            r.extend_from_slice(&bytes);
            r
        }
        READ_HOLDING_REGISTERS | READ_INPUT_REGISTERS => {
            let (Some(a), Some(n)) = (a, n) else { return exception(f, ILLEGAL_DATA_VALUE) };
            if n == 0 || n > MAX_READ_REGISTERS {
                return exception(f, ILLEGAL_DATA_VALUE);
            }
            let size = if f == READ_HOLDING_REGISTERS { hold_regs } else { input_regs };
            if !in_range(a, n, size) {
                return exception(f, ILLEGAL_DATA_ADDRESS);
            }
            let mut r = vec![f, (2 * n) as u8];
            for i in 0..n as u32 {
                let b = if f == READ_HOLDING_REGISTERS {
                    register_byte(s.hold.0, &s.spans, s.high_first, a as u32 + i)
                } else {
                    I_START + 2 * (a as u32 + i)
                };
                r.extend_from_slice(&get_word(mem, b).to_be_bytes());
            }
            r
        }
        WRITE_SINGLE_COIL => {
            let (Some(a), Some(v)) = (a, n) else { return exception(f, ILLEGAL_DATA_VALUE) };
            if v != 0xFF00 && v != 0 {
                return exception(f, ILLEGAL_DATA_VALUE);
            }
            if !in_range(a, 1, coils) {
                return exception(f, ILLEGAL_DATA_ADDRESS);
            }
            if !writable {
                return exception(f, SERVER_BUSY);
            }
            set_bit(mem, Q_START, a as u32, v == 0xFF00);
            pdu[..5].to_vec()
        }
        WRITE_SINGLE_REGISTER => {
            let (Some(a), Some(v)) = (a, n) else { return exception(f, ILLEGAL_DATA_VALUE) };
            if !in_range(a, 1, hold_regs) {
                return exception(f, ILLEGAL_DATA_ADDRESS);
            }
            if !writable {
                return exception(f, SERVER_BUSY);
            }
            let b = register_byte(s.hold.0, &s.spans, s.high_first, a as u32);
            put(mem, b as usize, &v.to_le_bytes());
            pdu[..5].to_vec()
        }
        WRITE_MULTIPLE_COILS | WRITE_MULTIPLE_REGISTERS => {
            let (Some(a), Some(n)) = (a, n) else { return exception(f, ILLEGAL_DATA_VALUE) };
            let count = pdu.get(5).copied().unwrap_or(0) as usize;
            let data = pdu.get(6..).unwrap_or(&[]);
            let coils_req = f == WRITE_MULTIPLE_COILS;
            let (max, need) = if coils_req { (MAX_WRITE_BITS, n.div_ceil(8) as usize) } else { (MAX_WRITE_REGISTERS, 2 * n as usize) };
            if n == 0 || n > max || count != need || data.len() < need {
                return exception(f, ILLEGAL_DATA_VALUE);
            }
            if !in_range(a, n, if coils_req { coils } else { hold_regs }) {
                return exception(f, ILLEGAL_DATA_ADDRESS);
            }
            if !writable {
                return exception(f, SERVER_BUSY);
            }
            for i in 0..n as u32 {
                if coils_req {
                    set_bit(mem, Q_START, a as u32 + i, data[(i / 8) as usize] >> (i % 8) & 1 != 0);
                } else {
                    let v = u16::from_be_bytes([data[2 * i as usize], data[2 * i as usize + 1]]);
                    let b = register_byte(s.hold.0, &s.spans, s.high_first, a as u32 + i);
                    put(mem, b as usize, &v.to_le_bytes());
                }
            }
            pdu[..5].to_vec()
        }
        _ => return exception(f, ILLEGAL_FUNCTION),
    };
    if matches!(f, WRITE_SINGLE_COIL | WRITE_SINGLE_REGISTER | WRITE_MULTIPLE_COILS | WRITE_MULTIPLE_REGISTERS) {
        add_i32(mem, at + S_WR_TOTAL as usize, 1);
    }
    answer
}

// ---- The client block --------------------------------------------------------

pub const CLIENT_FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Req", Ty::Bool, 1, Param::In),
    ("Connected", Ty::Bool, 2, Param::Out),
    ("Done", Ty::Bool, 3, Param::Out),
    ("Error", Ty::Bool, 4, Param::Out),
    ("Status", Ty::U32, 8, Param::Out),
    ("Rounds", Ty::I32, 12, Param::Out),
    ("Errors", Ty::I32, 16, Param::Out),
    ("Port", Ty::I16, 20, Param::Config),
    ("UnitId", Ty::I16, 22, Param::Config),
    ("Interval", Ty::I32, 24, Param::Config),
    ("Timeout", Ty::I32, 28, Param::Config),
    ("WordOrder", Ty::I16, 32, Param::Config),
];
// Internal. The block: Req of the previous call, rising edges of Req counted, the
// totals it has seen. The runtime: whether it is connected, the edges it has taken,
// the totals of good and failed rounds, the status of the last round.
const C_REQ_PREV: u32 = 34;
const C_CONNECTED: u32 = 35;
const C_REQ_COUNT: u32 = 36;
const C_REQ_TAKEN: u32 = 40;
const C_OK_TOTAL: u32 = 44;
const C_ERR_TOTAL: u32 = 48;
const C_LAST: u32 = 52;
const C_SEEN_OK: u32 = 56;
const C_SEEN_ERR: u32 = 60;
pub const CLIENT_SIZE: u32 = 64;

/// Most client objects in a program.
pub const MAX_CLIENTS: usize = 8;
/// Most jobs of one client.
pub const MAX_JOBS: usize = 32;

/// Status codes of the client, besides the server's exception codes (1..255).
pub const STATUS_CONNECT_FAILED: u32 = 0x8001;
pub const STATUS_TIMEOUT: u32 = 0x8002;
pub const STATUS_CLOSED: u32 = 0x8003;
pub const STATUS_BAD_ANSWER: u32 = 0x8004;
pub const STATUS_HOST_NOT_FOUND: u32 = 0x8005;

/// What a job does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    ReadCoils,
    ReadDiscreteInputs,
    ReadHoldingRegisters,
    ReadInputRegisters,
    WriteCoils,
    WriteHoldingRegisters,
}

impl JobKind {
    pub const ALL: [JobKind; 6] = [
        JobKind::ReadCoils,
        JobKind::ReadDiscreteInputs,
        JobKind::ReadHoldingRegisters,
        JobKind::ReadInputRegisters,
        JobKind::WriteCoils,
        JobKind::WriteHoldingRegisters,
    ];

    pub fn code(self) -> u8 {
        JobKind::ALL.iter().position(|k| *k == self).unwrap_or(0) as u8
    }

    pub fn from_code(c: u8) -> Option<JobKind> {
        JobKind::ALL.get(c as usize).copied()
    }

    /// Coils or discrete inputs (bits), rather than registers.
    pub fn bits(self) -> bool {
        matches!(self, JobKind::ReadCoils | JobKind::ReadDiscreteInputs | JobKind::WriteCoils)
    }

    pub fn writes(self) -> bool {
        matches!(self, JobKind::WriteCoils | JobKind::WriteHoldingRegisters)
    }

    /// Most items (bits or registers) one job moves.
    pub fn max_count(self) -> u16 {
        match self {
            JobKind::ReadCoils | JobKind::ReadDiscreteInputs => MAX_READ_BITS,
            JobKind::ReadHoldingRegisters | JobKind::ReadInputRegisters => MAX_READ_REGISTERS,
            JobKind::WriteCoils => MAX_WRITE_BITS,
            JobKind::WriteHoldingRegisters => MAX_WRITE_REGISTERS,
        }
    }
}

/// One request of a client, repeated every round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub kind: JobKind,
    /// The first coil or register on the server, 0-based.
    pub remote: u16,
    /// Coils or registers.
    pub count: u16,
    /// Bit address of the first local bit or word.
    pub local: u32,
    /// The 32- and 64-bit values among the local words, sorted (registers counted
    /// from `local`).
    pub spans: Vec<Span>,
}

impl Job {
    /// Where local item `i` of a coil or discrete input job is, as (byte, bit): in
    /// the I/Q/M areas consecutive bits; in a DB, where a Bool takes a byte,
    /// consecutive bytes.
    pub fn bit_place(&self, i: u32) -> (u32, u32) {
        bit_place(self.local, i)
    }
}

/// Where Bool `i` from the bit address `local` on is, as (byte, bit).
pub(crate) fn bit_place(local: u32, i: u32) -> (u32, u32) {
    if local / 8 >= DB_START {
        (local / 8 + i, 0)
    } else {
        let b = local + i;
        (b / 8, b % 8)
    }
}

/// A Modbus client of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModbusClient {
    /// Bit address of the TPO_ModbusClient instance.
    pub addr: u32,
    /// The server's host name or IPv4 address.
    pub host: String,
    pub high_first: bool,
    pub jobs: Vec<Job>,
}

/// The client block, called by the program.
pub fn client_execute(m: &mut impl InstanceMem, at: u32, _now: i64) {
    let enable = m.get_bool(at);
    let req = m.get_bool(at + 1);
    let prev = m.get_bool(at + C_REQ_PREV);
    m.set_bool(at + C_REQ_PREV, req);
    if enable && req && !prev {
        m.set_i32(at + C_REQ_COUNT, m.get_i32(at + C_REQ_COUNT).wrapping_add(1));
    }
    let ok = m.get_i32(at + C_OK_TOTAL);
    let err = m.get_i32(at + C_ERR_TOTAL);
    let new_ok = ok.wrapping_sub(m.get_i32(at + C_SEEN_OK));
    let new_err = err.wrapping_sub(m.get_i32(at + C_SEEN_ERR));
    m.set_i32(at + C_SEEN_OK, ok);
    m.set_i32(at + C_SEEN_ERR, err);
    let last = m.get_i32(at + C_LAST);
    m.set_bool(at + 2, enable && m.get_bool(at + C_CONNECTED));
    m.set_bool(at + 3, enable && new_ok != 0 && last == 0);
    m.set_bool(at + 4, enable && last != 0);
    m.set_i32(at + 8, last);
    m.set_i32(at + 12, m.get_i32(at + 12).wrapping_add(new_ok));
    m.set_i32(at + 16, m.get_i32(at + 16).wrapping_add(new_err));
}

pub(crate) fn mem_i16(mem: &[u8], at: u32) -> i16 {
    let at = at as usize;
    mem.get(at..at + 2).map_or(0, |b| i16::from_le_bytes([b[0], b[1]]))
}

pub(crate) fn mem_i32(mem: &[u8], at: u32) -> i32 {
    let at = at as usize;
    mem.get(at..at + 4).map_or(0, |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The connection settings of a client, read from its instance (they can be
/// changed online).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientSettings {
    pub port: u16,
    pub unit: u8,
    /// Time between rounds, in ms; 0: one round per rising edge of Req.
    pub interval_ms: u32,
    /// How long to wait for an answer, in ms.
    pub timeout_ms: u32,
}

/// What a client should do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Enable is FALSE or the PLC is in STOP: disconnect.
    Off,
    /// Connected, but no round is due (Interval 0 and no new Req edge).
    Wait(ClientSettings),
    /// Send these request PDUs, one by one, in this order.
    Round(ClientSettings, Vec<Vec<u8>>),
}

pub fn client_settings(mem: &[u8], c: &ModbusClient) -> ClientSettings {
    settings_at(mem, c.addr / 8)
}

fn settings_at(mem: &[u8], at: u32) -> ClientSettings {
    ClientSettings {
        port: (mem_i16(mem, at + 20) as u16).max(1),
        unit: mem_i16(mem, at + 22).clamp(0, 255) as u8,
        interval_ms: mem_i32(mem, at + 24).clamp(0, 3_600_000) as u32,
        timeout_ms: mem_i32(mem, at + 28).clamp(10, 60_000) as u32,
    }
}

/// Between two cycles: decides whether a round is due (`due`: the interval has
/// passed, for Interval > 0) and builds its requests, taking the local values of
/// the write jobs now. With Interval 0 it takes the rising edges of Req counted so
/// far.
pub fn client_plan(mem: &mut [u8], c: &ModbusClient, running: bool, due: bool) -> Plan {
    match round_due(mem, c.addr / 8, running, due) {
        Due::Off => Plan::Off,
        Due::Wait(cfg) => Plan::Wait(cfg),
        Due::Now(cfg) => Plan::Round(cfg, c.jobs.iter().map(|j| request(mem, c.high_first, j)).collect()),
    }
}

/// Whether a client's round is due.
pub(crate) enum Due {
    Off,
    Wait(ClientSettings),
    Now(ClientSettings),
}

/// Decides it for the client instance at byte `at`, as [`client_plan`] says.
pub(crate) fn round_due(mem: &mut [u8], at: u32, running: bool, due: bool) -> Due {
    if !running || mem.get(at as usize).is_none_or(|b| b & 1 == 0) {
        return Due::Off;
    }
    let cfg = settings_at(mem, at);
    if cfg.interval_ms == 0 {
        let count = mem_i32(mem, at + C_REQ_COUNT);
        if count == mem_i32(mem, at + C_REQ_TAKEN) {
            return Due::Wait(cfg);
        }
        put(mem, (at + C_REQ_TAKEN) as usize, &count.to_le_bytes());
    } else if !due {
        return Due::Wait(cfg);
    }
    Due::Now(cfg)
}

/// The request PDU of a job.
pub(crate) fn request(mem: &[u8], high_first: bool, j: &Job) -> Vec<u8> {
    let f = match j.kind {
        JobKind::ReadCoils => READ_COILS,
        JobKind::ReadDiscreteInputs => READ_DISCRETE_INPUTS,
        JobKind::ReadHoldingRegisters => READ_HOLDING_REGISTERS,
        JobKind::ReadInputRegisters => READ_INPUT_REGISTERS,
        JobKind::WriteCoils if j.count == 1 => WRITE_SINGLE_COIL,
        JobKind::WriteCoils => WRITE_MULTIPLE_COILS,
        JobKind::WriteHoldingRegisters if j.count == 1 => WRITE_SINGLE_REGISTER,
        JobKind::WriteHoldingRegisters => WRITE_MULTIPLE_REGISTERS,
    };
    let mut r = vec![f];
    r.extend_from_slice(&j.remote.to_be_bytes());
    let word = |i: u32| get_word(mem, register_byte(j.local / 8, &j.spans, high_first, i));
    let bit = |i: u32| {
        let (byte, bit) = j.bit_place(i);
        get_bit(mem, byte, bit)
    };
    match f {
        WRITE_SINGLE_COIL => r.extend_from_slice(&(if bit(0) { 0xFF00u16 } else { 0 }).to_be_bytes()),
        WRITE_SINGLE_REGISTER => r.extend_from_slice(&word(0).to_be_bytes()),
        WRITE_MULTIPLE_COILS => {
            let bytes = pack_bits(j.count, bit);
            r.extend_from_slice(&j.count.to_be_bytes());
            r.push(bytes.len() as u8);
            r.extend_from_slice(&bytes);
        }
        WRITE_MULTIPLE_REGISTERS => {
            r.extend_from_slice(&j.count.to_be_bytes());
            r.push((2 * j.count) as u8);
            for i in 0..j.count as u32 {
                r.extend_from_slice(&word(i).to_be_bytes());
            }
        }
        _ => r.extend_from_slice(&j.count.to_be_bytes()),
    }
    r
}

/// Checks an answer to a job and, for a read, puts its values into memory (only
/// in RUN). Returns the status: 0, an exception code, or STATUS_BAD_ANSWER.
pub(crate) fn take_answer(mem: &mut [u8], high_first: bool, j: &Job, req: &[u8], answer: &[u8], running: bool) -> u32 {
    let Some(&f) = answer.first() else { return STATUS_BAD_ANSWER };
    if f == req[0] | 0x80 {
        return answer.get(1).map_or(STATUS_BAD_ANSWER, |&e| e as u32);
    }
    if f != req[0] {
        return STATUS_BAD_ANSWER;
    }
    if j.kind.writes() {
        return if answer.len() >= 5 && answer[1..5] == req[1..5] { 0 } else { STATUS_BAD_ANSWER };
    }
    let n = j.count as usize;
    let need = if j.kind.bits() { n.div_ceil(8) } else { 2 * n };
    if answer.len() < 2 + need || answer[1] as usize != need {
        return STATUS_BAD_ANSWER;
    }
    if !running {
        return 0;
    }
    let data = &answer[2..];
    for i in 0..n {
        if j.kind.bits() {
            let (byte, bit) = j.bit_place(i as u32);
            set_bit(mem, byte, bit, data[i / 8] >> (i % 8) & 1 != 0);
        } else {
            let v = u16::from_be_bytes([data[2 * i], data[2 * i + 1]]);
            let b = register_byte(j.local / 8, &j.spans, high_first, i as u32);
            put(mem, b as usize, &v.to_le_bytes());
        }
    }
    0
}

/// Between two cycles, after a round: takes the answers (`Ok`: the answer PDU;
/// `Err`: a status such as STATUS_TIMEOUT), in the order of the requests. A round
/// stops at its first failed job, so there may be fewer answers than jobs.
pub fn client_done(mem: &mut [u8], c: &ModbusClient, running: bool, requests: &[Vec<u8>], answers: &[Result<Vec<u8>, u32>], connected: bool) {
    let mut status = 0;
    for ((j, req), a) in c.jobs.iter().zip(requests).zip(answers) {
        status = match a {
            Ok(answer) => take_answer(mem, c.high_first, j, req, answer, running),
            Err(s) => *s,
        };
        if status != 0 {
            break;
        }
    }
    if status == 0 && answers.len() < c.jobs.len() {
        status = STATUS_CLOSED;
    }
    round_done(mem, c.addr / 8, status, connected);
}

/// Records the outcome of a round in the client instance at byte `at`.
pub(crate) fn round_done(mem: &mut [u8], at: u32, status: u32, connected: bool) {
    put(mem, (at + C_LAST) as usize, &status.to_le_bytes());
    add_i32(mem, (at + if status == 0 { C_OK_TOTAL } else { C_ERR_TOTAL }) as usize, 1);
    set_connected(mem, at, connected);
}

/// Tells the client block whether it is connected to its server.
pub fn client_connected(mem: &mut [u8], c: &ModbusClient, connected: bool) {
    set_connected(mem, c.addr / 8, connected);
}

pub(crate) fn set_connected(mem: &mut [u8], at: u32, connected: bool) {
    if let Some(b) = mem.get_mut((at + C_CONNECTED) as usize) {
        *b = connected as u8;
    }
}

/// A short text for a status code.
pub fn status_text(s: u32) -> &'static str {
    match s {
        0 => "OK",
        1 => "illegal function (the server doesn't support it)",
        2 => "illegal data address (not on the server)",
        3 => "illegal data value",
        4 => "server device failure",
        5 => "acknowledge",
        6 => "server busy",
        10 => "gateway path unavailable",
        11 => "gateway target did not respond",
        STATUS_CONNECT_FAILED => "cannot connect to the server",
        STATUS_TIMEOUT => "no answer within Timeout",
        STATUS_CLOSED => "connection closed",
        STATUS_BAD_ANSWER => "bad answer",
        STATUS_HOST_NOT_FOUND => "host name not found",
        _ => "exception from the server",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{DB_START, M_START};

    struct Mem<'a>(&'a mut [u8]);
    impl InstanceMem for Mem<'_> {
        fn get_bool(&self, b: u32) -> bool {
            self.0[b as usize] & 1 != 0
        }
        fn set_bool(&mut self, b: u32, v: bool) {
            self.0[b as usize] = v as u8;
        }
        fn get_i32(&self, b: u32) -> i32 {
            i32::from_le_bytes(self.0[b as usize..b as usize + 4].try_into().unwrap())
        }
        fn set_i32(&mut self, b: u32, v: i32) {
            self.0[b as usize..b as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        fn get_i16(&self, b: u32) -> i16 {
            i16::from_le_bytes([self.0[b as usize], self.0[b as usize + 1]])
        }
        fn set_i16(&mut self, b: u32, v: i16) {
            self.0[b as usize..b as usize + 2].copy_from_slice(&v.to_le_bytes());
        }
        fn get_i64(&self, b: u32) -> i64 {
            i64::from_le_bytes(self.0[b as usize..b as usize + 8].try_into().unwrap())
        }
        fn set_i64(&mut self, b: u32, v: i64) {
            self.0[b as usize..b as usize + 8].copy_from_slice(&v.to_le_bytes());
        }
    }

    const INST: u32 = M_START + 1024;
    const DB: u32 = DB_START;

    /// Holding registers in a 16-byte DB: an Int at 0, a Real at 4, an LReal at 8.
    fn server() -> ModbusServer {
        ModbusServer { addr: 8 * INST, port: 502, hold: (DB, 16), high_first: true, spans: vec![(2, 2), (4, 4)] }
    }

    fn mem() -> Vec<u8> {
        vec![0u8; (DB + 64) as usize]
    }

    #[test]
    fn reads_the_areas() {
        let s = server();
        let mut m = mem();
        m[(Q_START + 1) as usize] = 0b1000_0001; // %Q1.0, %Q1.7
        m[I_START as usize] = 0b0000_0100; // %I0.2
        m[(I_START + 2) as usize..(I_START + 4) as usize].copy_from_slice(&0x1234u16.to_le_bytes()); // %IW2
        m[DB as usize..DB as usize + 2].copy_from_slice(&(-2i16).to_le_bytes());
        m[(DB + 4) as usize..(DB + 8) as usize].copy_from_slice(&1.5f32.to_le_bytes());
        m[(DB + 8) as usize..(DB + 16) as usize].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        // Coils 8..16: bits 0 and 7.
        assert_eq!(serve(&mut m, &s, true, &[1, 0, 8, 0, 9]), vec![1, 2, 0x81, 0]);
        assert_eq!(serve(&mut m, &s, true, &[2, 0, 0, 0, 3]), vec![2, 1, 0b100]);
        assert_eq!(serve(&mut m, &s, true, &[4, 0, 1, 0, 1]), vec![4, 2, 0x12, 0x34]);
        // The Int, then the Real 1.5 = 16#3FC00000 high word first.
        assert_eq!(serve(&mut m, &s, true, &[3, 0, 0, 0, 4]), vec![3, 8, 0xFF, 0xFE, 0, 0, 0x3F, 0xC0, 0, 0]);
        assert_eq!(serve(&mut m, &s, true, &[3, 0, 4, 0, 4]), vec![3, 8, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        // Low word first: as in memory.
        let low = ModbusServer { high_first: false, ..s.clone() };
        assert_eq!(serve(&mut m, &low, true, &[3, 0, 2, 0, 2]), vec![3, 4, 0, 0, 0x3F, 0xC0]);
        // Out of range, too many, unknown function, short request.
        assert_eq!(serve(&mut m, &s, true, &[3, 0, 7, 0, 2]), vec![0x83, 2]);
        assert_eq!(serve(&mut m, &s, true, &[3, 0, 0, 0, 126]), vec![0x83, 3]);
        assert_eq!(serve(&mut m, &s, true, &[1, 0x07, 0xFF, 0, 2]), vec![0x81, 2], "past %Q255.7");
        assert_eq!(serve(&mut m, &s, true, &[43, 14, 1, 0]), vec![0xAB, 1]);
        assert_eq!(serve(&mut m, &s, true, &[3, 0]), vec![0x83, 3]);
    }

    #[test]
    fn writes_in_run_with_enable() {
        let s = server();
        let mut m = mem();
        assert_eq!(serve(&mut m, &s, true, &[6, 0, 0, 0x12, 0x34]), vec![0x86, SERVER_BUSY], "Enable is FALSE");
        m[INST as usize] = 1;
        assert_eq!(serve(&mut m, &s, false, &[5, 0, 3, 0xFF, 0]), vec![0x85, SERVER_BUSY], "STOP");
        assert_eq!(serve(&mut m, &s, true, &[5, 0, 3, 0xFF, 0]), vec![5, 0, 3, 0xFF, 0]);
        assert_eq!(m[Q_START as usize], 0b1000);
        assert_eq!(serve(&mut m, &s, true, &[5, 0, 3, 0x12, 0]), vec![0x85, 3], "a coil is FF00 or 0000");
        assert_eq!(serve(&mut m, &s, true, &[6, 0, 0, 0x12, 0x34]), vec![6, 0, 0, 0x12, 0x34]);
        assert_eq!(&m[DB as usize..DB as usize + 2], &0x1234u16.to_le_bytes());
        // A Real written high word first lands as one value.
        assert_eq!(serve(&mut m, &s, true, &[16, 0, 2, 0, 2, 4, 0x40, 0x49, 0x0F, 0xDB]), vec![16, 0, 2, 0, 2]);
        let pi = f32::from_le_bytes(m[(DB + 4) as usize..(DB + 8) as usize].try_into().unwrap());
        assert!((pi - core::f32::consts::PI).abs() < 1e-6, "{pi}");
        // Coils 9, 10 on and 8 off, as %Q1.0..%Q1.2.
        assert_eq!(serve(&mut m, &s, true, &[15, 0, 8, 0, 3, 1, 0b110]), vec![15, 0, 8, 0, 3]);
        assert_eq!(m[(Q_START + 1) as usize], 0b110);
        assert_eq!(serve(&mut m, &s, true, &[15, 0, 8, 0, 3, 2, 0b110, 0]), vec![0x8F, 3], "byte count");
        assert_eq!(serve(&mut m, &s, true, &[16, 0, 7, 0, 2, 4, 0, 0, 0, 0]), vec![0x90, 2]);
        // The block counts requests and writes.
        server_network(&mut m, &s, true, 0x0A00_0060);
        let mut b = Mem(&mut m);
        server_execute(&mut b, INST, 0);
        assert!(b.get_bool(INST + 1), "active");
        assert!(b.get_bool(INST + 2), "written");
        assert_eq!(b.get_i32(INST + 4), 9);
        assert_eq!(b.get_i32(INST + 8), 4);
        assert_eq!(b.get_i32(INST + 12) as u32, 0x0A00_0060);
        server_execute(&mut b, INST, 0);
        assert!(!b.get_bool(INST + 2));
        assert_eq!(b.get_i32(INST + 4), 9);
    }

    fn client() -> ModbusClient {
        ModbusClient {
            addr: 8 * INST,
            host: "10.0.0.96".into(),
            high_first: true,
            jobs: vec![
                // Read 3 registers (an Int, then a Real) into DB 0..6.
                Job { kind: JobKind::ReadHoldingRegisters, remote: 100, count: 3, local: 8 * DB, spans: vec![(1, 2)] },
                // Write 10 coils from %M4.0.
                Job { kind: JobKind::WriteCoils, remote: 0, count: 10, local: 8 * (M_START + 4), spans: vec![] },
                // Write one register from DB 8.
                Job { kind: JobKind::WriteHoldingRegisters, remote: 7, count: 1, local: 8 * (DB + 8), spans: vec![] },
            ],
        }
    }

    fn settings(m: &mut [u8], interval: i32) {
        m[(INST + 20) as usize..(INST + 22) as usize].copy_from_slice(&502i16.to_le_bytes());
        m[(INST + 22) as usize..(INST + 24) as usize].copy_from_slice(&1i16.to_le_bytes());
        m[(INST + 24) as usize..(INST + 28) as usize].copy_from_slice(&interval.to_le_bytes());
        m[(INST + 28) as usize..(INST + 32) as usize].copy_from_slice(&1000i32.to_le_bytes());
    }

    #[test]
    fn client_rounds() {
        let c = client();
        let mut m = mem();
        settings(&mut m, 100);
        assert_eq!(client_plan(&mut m, &c, true, true), Plan::Off, "Enable is FALSE");
        m[INST as usize] = 1;
        assert_eq!(client_plan(&mut m, &c, false, true), Plan::Off, "STOP");
        let cfg = ClientSettings { port: 502, unit: 1, interval_ms: 100, timeout_ms: 1000 };
        assert_eq!(client_plan(&mut m, &c, true, false), Plan::Wait(cfg));
        m[(M_START + 4) as usize] = 0b0000_0101;
        m[(M_START + 5) as usize] = 0b10;
        m[(DB + 8) as usize..(DB + 10) as usize].copy_from_slice(&500u16.to_le_bytes());
        let Plan::Round(got, reqs) = client_plan(&mut m, &c, true, true) else { panic!() };
        assert_eq!(got, cfg);
        assert_eq!(reqs[0], vec![3, 0, 100, 0, 3]);
        assert_eq!(reqs[1], vec![15, 0, 0, 0, 10, 2, 0b101, 0b10]);
        assert_eq!(reqs[2], vec![6, 0, 7, 0x01, 0xF4]);
        // The answers: an Int 7 and a Real 2.5 = 16#40200000, high word first.
        let answers = vec![Ok(vec![3, 6, 0, 7, 0x40, 0x20, 0, 0]), Ok(reqs[1][..5].to_vec()), Ok(reqs[2].clone())];
        client_done(&mut m, &c, true, &reqs, &answers, true);
        assert_eq!(i16::from_le_bytes([m[DB as usize], m[DB as usize + 1]]), 7);
        assert_eq!(f32::from_le_bytes(m[(DB + 2) as usize..(DB + 6) as usize].try_into().unwrap()), 2.5);
        let mut b = Mem(&mut m);
        client_execute(&mut b, INST, 0);
        assert!(b.get_bool(INST + 2) && b.get_bool(INST + 3) && !b.get_bool(INST + 4), "connected, done, no error");
        assert_eq!(b.get_i32(INST + 12), 1);
        client_execute(&mut b, INST, 0);
        assert!(!b.get_bool(INST + 3), "Done lasts one call");
        // An exception from the server, then a timeout: Error and Status, data kept.
        client_done(&mut m, &c, true, &reqs, &[Ok(vec![0x83, 2])], true);
        let mut b = Mem(&mut m);
        client_execute(&mut b, INST, 0);
        assert!(b.get_bool(INST + 4) && !b.get_bool(INST + 3));
        assert_eq!(b.get_i32(INST + 8), 2);
        assert_eq!(b.get_i32(INST + 16), 1);
        client_done(&mut m, &c, true, &reqs, &[Err(STATUS_TIMEOUT)], false);
        let mut b = Mem(&mut m);
        client_execute(&mut b, INST, 0);
        assert_eq!(b.get_i32(INST + 8) as u32, STATUS_TIMEOUT);
        assert!(!b.get_bool(INST + 2), "not connected");
        assert_eq!(i16::from_le_bytes([m[DB as usize], m[DB as usize + 1]]), 7);
        // A short answer is a bad answer.
        client_done(&mut m, &c, true, &reqs, &[Ok(vec![3, 4, 0, 7, 0, 0])], true);
        assert_eq!(mem_i32(&m, INST + C_LAST) as u32, STATUS_BAD_ANSWER);
    }

    #[test]
    fn client_on_request() {
        let c = client();
        let mut m = mem();
        settings(&mut m, 0);
        m[INST as usize] = 1;
        assert!(matches!(client_plan(&mut m, &c, true, true), Plan::Wait(_)), "no Req edge yet");
        let mut b = Mem(&mut m);
        b.set_bool(INST + 1, true);
        client_execute(&mut b, INST, 0);
        client_execute(&mut b, INST, 0);
        assert!(matches!(client_plan(&mut m, &c, true, false), Plan::Round(..)), "one edge, one round");
        assert!(matches!(client_plan(&mut m, &c, true, false), Plan::Wait(_)));
        let mut b = Mem(&mut m);
        b.set_bool(INST + 1, false);
        client_execute(&mut b, INST, 0);
        b.set_bool(INST + 1, true);
        client_execute(&mut b, INST, 0);
        assert!(matches!(client_plan(&mut m, &c, true, false), Plan::Round(..)));
    }

    #[test]
    fn register_order() {
        let spans = [(2u16, 2u8), (6, 4)];
        let order: Vec<u32> = (0..12).map(|r| (register_byte(0, &spans, true, r)) / 2).collect();
        assert_eq!(order, vec![0, 1, 3, 2, 4, 5, 9, 8, 7, 6, 10, 11]);
        let raw: Vec<u32> = (0..4).map(|r| register_byte(100, &spans, false, r)).collect();
        assert_eq!(raw, vec![100, 102, 104, 106]);
    }
}
