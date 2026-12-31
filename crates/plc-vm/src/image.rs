//! The program image: a compiled program plus its I/O configuration, in a compact,
//! versioned binary form that the IDE sends to a device and the device stores.
//!
//! Layout (little endian): `"PLCI"`, format version (u16), then the sections, then a
//! CRC-32 of everything before it. Optional sections added later follow the code,
//! each starting with a tag byte; runtimes that don't know them ignore them.

use crate::ops::*;
use crate::vm::{Function, Program, Task, TaskKind};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

pub const MAGIC: &[u8; 4] = b"PLCI";
pub const FORMAT_VERSION: u16 = 1;
/// Tag of the optional web server section.
const SECTION_WEB: u8 = 0x57;
/// A fixed IP address for the web server's network (after the web section; runtimes
/// before 0.4 stop reading at it, and use DHCP).
const SECTION_FIXED_IP: u8 = 0x49;
/// Tag of the optional OPC UA server section (runtimes before 0.5 stop reading at it).
const SECTION_OPCUA: u8 = 0x4F;
/// Tag of the optional Modbus server section (runtimes before 0.6 stop reading at it).
const SECTION_MODBUS_SERVER: u8 = 0x4D;
/// Tag of a Modbus client section, one per client.
const SECTION_MODBUS_CLIENT: u8 = 0x43;
/// Tag of the optional Profinet IO controller section (runtimes before 0.9 stop reading at it).
const SECTION_PROFINET: u8 = 0x50;
/// Marks an EtherNet/IP client for Logix tags. Written after those above: a runtime that
/// doesn't know a section ignores it and what follows.
const SECTION_LOGIX_CLIENT: u8 = 0x4C;
/// Tag of a CSV file object section, one per object (runtimes before 0.16 stop reading at it,
/// and refuse a program that calls the object).
const SECTION_CSV: u8 = 0x56;
/// Tags of a Modbus RTU master and slave section, one per object (also from 0.16 on).
const SECTION_RTU_MASTER: u8 = 0x52;
const SECTION_RTU_SLAVE: u8 = 0x53;
/// Tag of the EtherNet/IP adapter section (also from 0.16 on).
const SECTION_ENIP: u8 = 0x45;
/// Tag of the PROFINET device section (also from 0.16 on).
const SECTION_PNDEV: u8 = 0x44;

/// Which kind of device an image is built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    RaspberryPi,
    Pico,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pull {
    None,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoKind {
    DigitalIn { pull: Pull, inverted: bool },
    DigitalOut,
    /// Read as 0..27648 into a word.
    AnalogIn,
    /// Duty cycle 0..27648 from a word.
    PwmOut { freq_hz: u32 },
    /// 50 Hz servo pulses, width in µs from a word (0 = no pulses).
    ServoOut,
    /// Quadrature encoder: A on `gpio`, B on `b`; the count goes to a DInt at `addr`.
    Encoder { b: u8 },
    /// Stepper driver: STEP on `gpio`, DIR on `dir`. The target position (DInt) is at
    /// `addr` and the speed in steps/s (DInt) right after it; the position made so far
    /// is written to the DInt at `pos`.
    Stepper { dir: u8, pos: u32 },
    /// NeoPixel (WS2812) data line. `addr` is the pixel buffer of a TPO_NeoPixel
    /// instance: the LED count (u16), then 3 bytes per LED in wire order from byte 4.
    NeoPixel,
    /// Serial port (UART): TX on `gpio`, RX on `rx`. `addr` is the TPO_Serial instance
    /// that sends and receives the telegrams.
    Serial { rx: u8, line: crate::serial::Line },
}

impl IoKind {
    /// The second pin of a two-pin channel.
    pub fn second_pin(&self) -> Option<u8> {
        match *self {
            IoKind::Encoder { b } => Some(b),
            IoKind::Stepper { dir, .. } => Some(dir),
            IoKind::Serial { rx, .. } => Some(rx),
            _ => None,
        }
    }
}

/// One GPIO and the process-image location it is mapped to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IoPoint {
    pub gpio: u8,
    pub kind: IoKind,
    /// Bit address in VM memory (`%I0.3`, or the first bit of `%IW64`).
    pub addr: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// Project name, for display.
    pub name: String,
    pub family: Family,
    /// Device label, for display (e.g. "Raspberry Pi Pico (RP2040)").
    pub device: String,
    pub io: Vec<IoPoint>,
    pub program: Program,
    /// The program's web server (TPO_WebServer), if it has one.
    pub web: Option<crate::web::WebServer>,
    /// The program's OPC UA server (TPO_OPCUA), if it has one.
    pub opcua: Option<crate::opcua::OpcUaServer>,
    /// The program's Modbus server (TPO_ModbusServer), if it has one.
    pub modbus_server: Option<crate::modbus::ModbusServer>,
    /// The program's Modbus clients (TPO_ModbusClient).
    pub modbus_clients: Vec<crate::modbus::ModbusClient>,
    /// The program's EtherNet/IP clients (TPO_LogixClient).
    pub logix_clients: Vec<crate::logix::LogixClient>,
    /// The program's CSV file objects (TPO_CSV).
    pub csv: Vec<crate::csv::CsvObject>,
    /// The program's Modbus RTU masters and slaves.
    pub rtu_masters: Vec<crate::rtu::RtuMaster>,
    pub rtu_slaves: Vec<crate::rtu::RtuSlave>,
    /// The program's EtherNet/IP adapter (TPO_EtherNetIP), if it has one.
    pub enip: Option<crate::enip::Adapter>,
    /// The program's PROFINET device (TPO_Profinet), if it has one.
    pub pndev: Option<crate::pndev::Device>,
    /// The Profinet IO devices the program's Pi connects, if it has any.
    pub profinet: Option<crate::profinet::Profinet>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    BadMagic,
    UnsupportedVersion(u16),
    Truncated,
    BadChecksum,
    BadOpcode(u8),
    BadValue(&'static str),
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            ImageError::BadMagic => write!(f, "not a PLC program image"),
            ImageError::UnsupportedVersion(v) => write!(f, "image format {v} is not supported by this runtime"),
            ImageError::Truncated => write!(f, "image is truncated"),
            ImageError::BadChecksum => write!(f, "image checksum mismatch"),
            ImageError::BadOpcode(o) => write!(f, "unknown instruction {o}"),
            ImageError::BadValue(w) => write!(f, "invalid {w}"),
        }
    }
}

// ---- CRC-32 (IEEE) ----------------------------------------------------------------

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

// ---- Primitive encoding -----------------------------------------------------------

pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Writer { buf: Vec::new() }
    }
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    pub fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend_from_slice(b);
    }
    pub fn str(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], ImageError> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.data.len()).ok_or(ImageError::Truncated)?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
    pub fn u8(&mut self) -> Result<u8, ImageError> {
        Ok(self.take(1)?[0])
    }
    pub fn u16(&mut self) -> Result<u16, ImageError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    pub fn u32(&mut self) -> Result<u32, ImageError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub fn i32(&mut self) -> Result<i32, ImageError> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub fn u64(&mut self) -> Result<u64, ImageError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn i64(&mut self) -> Result<i64, ImageError> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    pub fn bytes(&mut self) -> Result<&'a [u8], ImageError> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    pub fn str(&mut self) -> Result<String, ImageError> {
        let b = self.bytes()?;
        core::str::from_utf8(b).map(String::from).map_err(|_| ImageError::BadValue("text"))
    }
}

// ---- Small enums ------------------------------------------------------------------

/// Code of a value type in images and messages.
pub fn ty_code(t: Ty) -> u8 {
    TYS.iter().position(|x| *x == t).unwrap_or(0) as u8
}

pub fn ty_from_code(c: u8) -> Option<Ty> {
    TYS.get(c as usize).copied()
}

const TYS: [Ty; 11] = [Ty::Bool, Ty::I8, Ty::I16, Ty::I32, Ty::I64, Ty::U8, Ty::U16, Ty::U32, Ty::U64, Ty::F32, Ty::F64];
const BASES: [Base; 3] = [Base::Abs, Base::Inst, Base::Frame];
const CMPS: [Cmp; 6] = [Cmp::Eq, Cmp::Ne, Cmp::Lt, Cmp::Le, Cmp::Gt, Cmp::Ge];
const MATHS: [MathFn; 13] = [
    MathFn::Abs,
    MathFn::Sqrt,
    MathFn::Ln,
    MathFn::Log,
    MathFn::Exp,
    MathFn::Sin,
    MathFn::Cos,
    MathFn::Tan,
    MathFn::Asin,
    MathFn::Acos,
    MathFn::Atan,
    MathFn::Round,
    MathFn::Trunc,
];

fn idx<T: PartialEq>(all: &[T], v: &T) -> u8 {
    all.iter().position(|x| x == v).unwrap() as u8
}

fn pick<T: Copy>(all: &[T], i: u8, what: &'static str) -> Result<T, ImageError> {
    all.get(i as usize).copied().ok_or(ImageError::BadValue(what))
}

/// Instructions without operands, by opcode.
const SIMPLE: [Op; SIMPLE_COUNT as usize] = [
    Op::Nop,
    Op::Dup,
    Op::Over,
    Op::Swap,
    Op::Pop,
    Op::AddI,
    Op::SubI,
    Op::MulI,
    Op::DivI,
    Op::ModI,
    Op::DivU,
    Op::ModU,
    Op::NegI,
    Op::AbsI,
    Op::AddF,
    Op::SubF,
    Op::MulF,
    Op::DivF,
    Op::NegF,
    Op::PowF,
    Op::ToF32,
    Op::MinI,
    Op::MaxI,
    Op::MinF,
    Op::MaxF,
    Op::And,
    Op::Or,
    Op::Xor,
    Op::Not,
    Op::BitAnd,
    Op::BitOr,
    Op::BitXor,
    Op::I2F,
    Op::U2F,
    Op::F2I,
    Op::F2IRound,
    Op::Ret,
    // Runtime 0.7 and later.
    Op::SetClock,
    // Runtime 0.10 and later.
    Op::IoStatus,
];
const SIMPLE_COUNT: u8 = 39;

// Opcodes of instructions with operands.
const PUSH_I: u8 = 100;
const PUSH_F: u8 = 101;
const LOAD: u8 = 102;
const STORE: u8 = 103;
const ADDR: u8 = 104;
const LOAD_IND: u8 = 105;
const STORE_IND: u8 = 106;
const INDEX: u8 = 107;
const WRAP: u8 = 108;
const MATH: u8 = 109;
const CMP_I: u8 = 110;
const CMP_U: u8 = 111;
const CMP_F: u8 = 112;
const BIT_NOT: u8 = 113;
const SHL: u8 = 114;
const SHR: u8 = 115;
const ROL: u8 = 116;
const ROR: u8 = 117;
const JMP: u8 = 118;
const JZ: u8 = 119;
const JNZ: u8 = 120;
const CALL: u8 = 121;
const CALL_FB: u8 = 122;
const STD_FB: u8 = 123;
const TRACE: u8 = 124;

fn encode_op(w: &mut Writer, op: &Op) {
    if let Some(i) = SIMPLE.iter().position(|s| s == op) {
        w.u8(i as u8);
        return;
    }
    match *op {
        Op::PushI(v) => {
            w.u8(PUSH_I);
            w.i64(v);
        }
        Op::PushF(v) => {
            w.u8(PUSH_F);
            w.u64(v.to_bits());
        }
        Op::Load(t, b, o) | Op::Store(t, b, o) => {
            w.u8(if matches!(op, Op::Load(..)) { LOAD } else { STORE });
            w.u8(idx(&TYS, &t));
            w.u8(idx(&BASES, &b));
            w.u32(o);
        }
        Op::Addr(b, o) => {
            w.u8(ADDR);
            w.u8(idx(&BASES, &b));
            w.u32(o);
        }
        Op::Index { lo, hi, stride } => {
            w.u8(INDEX);
            w.i32(lo);
            w.i32(hi);
            w.u32(stride);
        }
        Op::LoadInd(t) | Op::StoreInd(t) | Op::Wrap(t) | Op::BitNot(t) | Op::Shl(t) | Op::Shr(t) | Op::Rol(t) | Op::Ror(t) => {
            w.u8(match op {
                Op::LoadInd(_) => LOAD_IND,
                Op::StoreInd(_) => STORE_IND,
                Op::Wrap(_) => WRAP,
                Op::BitNot(_) => BIT_NOT,
                Op::Shl(_) => SHL,
                Op::Shr(_) => SHR,
                Op::Rol(_) => ROL,
                _ => ROR,
            });
            w.u8(idx(&TYS, &t));
        }
        Op::Math(m) => {
            w.u8(MATH);
            w.u8(idx(&MATHS, &m));
        }
        Op::CmpI(c) | Op::CmpU(c) | Op::CmpF(c) => {
            w.u8(match op {
                Op::CmpI(_) => CMP_I,
                Op::CmpU(_) => CMP_U,
                _ => CMP_F,
            });
            w.u8(idx(&CMPS, &c));
        }
        Op::Jmp(t) | Op::Jz(t) | Op::Jnz(t) | Op::Trace(t) => {
            w.u8(match op {
                Op::Jmp(_) => JMP,
                Op::Jz(_) => JZ,
                Op::Jnz(_) => JNZ,
                _ => TRACE,
            });
            w.u32(t);
        }
        Op::Call(f) | Op::CallFb(f) => {
            w.u8(if matches!(op, Op::Call(_)) { CALL } else { CALL_FB });
            w.u16(f);
        }
        Op::StdFb(s) => {
            w.u8(STD_FB);
            w.u8(idx(&StdFb::ALL, &s));
        }
        _ => unreachable!("every simple op is in SIMPLE"),
    }
}

fn decode_op(r: &mut Reader) -> Result<Op, ImageError> {
    let code = r.u8()?;
    if code < SIMPLE_COUNT {
        return Ok(SIMPLE[code as usize]);
    }
    let ty = |r: &mut Reader| -> Result<Ty, ImageError> { pick(&TYS, r.u8()?, "type") };
    let base = |r: &mut Reader| -> Result<Base, ImageError> { pick(&BASES, r.u8()?, "base") };
    let cmp = |r: &mut Reader| -> Result<Cmp, ImageError> { pick(&CMPS, r.u8()?, "comparison") };
    Ok(match code {
        PUSH_I => Op::PushI(r.i64()?),
        PUSH_F => Op::PushF(f64::from_bits(r.u64()?)),
        LOAD => Op::Load(ty(r)?, base(r)?, r.u32()?),
        STORE => Op::Store(ty(r)?, base(r)?, r.u32()?),
        ADDR => Op::Addr(base(r)?, r.u32()?),
        INDEX => Op::Index { lo: r.i32()?, hi: r.i32()?, stride: r.u32()? },
        LOAD_IND => Op::LoadInd(ty(r)?),
        STORE_IND => Op::StoreInd(ty(r)?),
        WRAP => Op::Wrap(ty(r)?),
        BIT_NOT => Op::BitNot(ty(r)?),
        SHL => Op::Shl(ty(r)?),
        SHR => Op::Shr(ty(r)?),
        ROL => Op::Rol(ty(r)?),
        ROR => Op::Ror(ty(r)?),
        MATH => Op::Math(pick(&MATHS, r.u8()?, "math function")?),
        CMP_I => Op::CmpI(cmp(r)?),
        CMP_U => Op::CmpU(cmp(r)?),
        CMP_F => Op::CmpF(cmp(r)?),
        JMP => Op::Jmp(r.u32()?),
        JZ => Op::Jz(r.u32()?),
        JNZ => Op::Jnz(r.u32()?),
        TRACE => Op::Trace(r.u32()?),
        CALL => Op::Call(r.u16()?),
        CALL_FB => Op::CallFb(r.u16()?),
        STD_FB => Op::StdFb(pick(&StdFb::ALL, r.u8()?, "function block")?),
        c => return Err(ImageError::BadOpcode(c)),
    })
}

// ---- Image ------------------------------------------------------------------------

impl Image {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.buf.extend_from_slice(MAGIC);
        w.u16(FORMAT_VERSION);
        w.str(&self.name);
        w.u8(match self.family {
            Family::RaspberryPi => 0,
            Family::Pico => 1,
        });
        w.str(&self.device);

        w.u32(self.io.len() as u32);
        for p in &self.io {
            w.u8(p.gpio);
            w.u32(p.addr);
            match p.kind {
                IoKind::DigitalIn { pull, inverted } => {
                    w.u8(0);
                    w.u8(match pull {
                        Pull::None => 0,
                        Pull::Up => 1,
                        Pull::Down => 2,
                    });
                    w.u8(inverted as u8);
                }
                IoKind::DigitalOut => w.u8(1),
                IoKind::AnalogIn => w.u8(2),
                IoKind::PwmOut { freq_hz } => {
                    w.u8(3);
                    w.u32(freq_hz);
                }
                IoKind::ServoOut => w.u8(4),
                IoKind::Encoder { b } => {
                    w.u8(5);
                    w.u8(b);
                }
                IoKind::Stepper { dir, pos } => {
                    w.u8(6);
                    w.u8(dir);
                    w.u32(pos);
                }
                IoKind::NeoPixel => w.u8(7),
                IoKind::Serial { rx, line } => {
                    w.u8(8);
                    w.u8(rx);
                    w.u32(line.baud);
                    for v in [line.data_bits, line.parity, line.stop_bits, line.words, line.check] {
                        w.u8(v);
                    }
                    w.u32(line.send);
                    w.u32(line.recv);
                }
            }
        }

        let p = &self.program;
        w.u32(p.stack_base);
        w.u32(p.mem_size);
        w.u32(p.trace_slots);
        w.u32(p.functions.len() as u32);
        for f in &p.functions {
            w.u32(f.entry);
            w.u32(f.frame_size);
        }
        w.u32(p.tasks.len() as u32);
        for t in &p.tasks {
            w.u16(t.func);
            w.u16(t.number);
            match t.kind {
                TaskKind::Startup => w.u8(0),
                TaskKind::Cycle => w.u8(1),
                TaskKind::Cyclic { interval_ms, phase_ms } => {
                    w.u8(2);
                    w.u32(interval_ms);
                    w.u32(phase_ms);
                }
            }
        }
        w.bytes(&p.init_image);
        w.u32(p.retain.len() as u32);
        for &(a, b) in &p.retain {
            w.u32(a);
            w.u32(b);
        }
        w.u32(p.code.len() as u32);
        for op in &p.code {
            encode_op(&mut w, op);
        }
        if let Some(web) = &self.web {
            w.u8(SECTION_WEB);
            w.u32(web.addr);
            w.u16(web.port);
            w.u32(web.pin);
            w.str(&web.ssid);
            w.str(&web.password);
            w.u32(web.tags.len() as u32);
            for t in &web.tags {
                w.str(&t.name);
                w.str(&t.type_name);
                w.u8(ty_code(t.ty));
                w.u32(t.addr);
                w.u8(t.writable as u8);
            }
            if let Some(f) = &web.fixed_ip {
                w.u8(SECTION_FIXED_IP);
                w.u32(f.address);
                w.u8(f.prefix);
                w.u32(f.gateway);
                w.u32(f.dns);
            }
        }
        if let Some(o) = &self.opcua {
            w.u8(SECTION_OPCUA);
            w.u32(o.addr);
            w.u16(o.port);
            w.u8(o.security);
            w.str(&o.user);
            w.str(&o.password);
            w.u32(o.tags.len() as u32);
            for t in &o.tags {
                w.str(&t.name);
                w.str(&t.type_name);
                w.u8(ty_code(t.ty));
                w.u32(t.addr);
                w.u8(t.writable as u8);
            }
        }
        if let Some(s) = &self.modbus_server {
            w.u8(SECTION_MODBUS_SERVER);
            w.u32(s.addr);
            w.u16(s.port);
            w.u32(s.hold.0);
            w.u32(s.hold.1);
            w.u8(s.high_first as u8);
            put_spans(&mut w, &s.spans);
        }
        for c in &self.modbus_clients {
            w.u8(SECTION_MODBUS_CLIENT);
            w.u32(c.addr);
            w.str(&c.host);
            w.u8(c.high_first as u8);
            w.u32(c.jobs.len() as u32);
            for j in &c.jobs {
                put_job(&mut w, j);
            }
        }
        if let Some(pn) = &self.profinet {
            w.u8(SECTION_PROFINET);
            w.str(&pn.interface);
            w.str(&pn.station_name);
            w.u32(pn.devices.len() as u32);
            for d in &pn.devices {
                w.str(&d.station_name);
                w.u32(d.ip);
                w.u32(d.netmask);
                w.u32(d.gateway);
                w.u16(d.vendor_id);
                w.u16(d.device_id);
                w.str(&d.type_name);
                w.u16(d.send_clock_factor);
                w.u16(d.reduction_ratio);
                w.u16(d.watchdog_factor);
                w.u8(d.rt_class);
                w.u32(d.slots.len() as u32);
                for s in &d.slots {
                    w.u16(s.slot);
                    w.u32(s.module_ident);
                    w.str(&s.name);
                    w.u32(s.subslots.len() as u32);
                    for ss in &s.subslots {
                        w.u16(ss.subslot);
                        w.u32(ss.api);
                        w.u32(ss.ident);
                        w.str(&ss.name);
                        w.u16(ss.input_len);
                        w.u16(ss.output_len);
                        w.u16(ss.i_addr);
                        w.u16(ss.q_addr);
                        w.u32(ss.records.len() as u32);
                        for (index, data) in &ss.records {
                            w.u16(*index);
                            w.bytes(data);
                        }
                        for spans in [&ss.in_swap, &ss.out_swap] {
                            w.u32(spans.len() as u32);
                            for &(o, n) in spans {
                                w.u16(o);
                                w.u8(n);
                            }
                        }
                    }
                }
            }
        }
        for c in &self.logix_clients {
            w.u8(SECTION_LOGIX_CLIENT);
            w.u32(c.addr);
            w.str(&c.host);
            w.u32(c.jobs.len() as u32);
            for j in &c.jobs {
                w.u8(j.write as u8);
                w.u16(j.ty.code());
                w.str(&j.tag);
                w.bytes(&j.path);
                w.u32(j.first_bit.unwrap_or(u32::MAX));
                w.u16(j.count);
                w.u32(j.local);
            }
        }
        for o in &self.csv {
            encode_csv(&mut w, o);
        }
        for m in &self.rtu_masters {
            w.u8(SECTION_RTU_MASTER);
            w.u32(m.addr);
            w.str(&m.port);
            w.u8(m.high_first as u8);
            w.u32(m.jobs.len() as u32);
            for j in &m.jobs {
                w.u8(j.unit);
                put_job(&mut w, &j.job);
            }
        }
        if let Some(a) = &self.enip {
            w.u8(SECTION_ENIP);
            for v in [a.addr, a.send.0, a.send.1, a.recv.0, a.recv.1] {
                w.u32(v);
            }
        }
        if let Some(d) = &self.pndev {
            w.u8(SECTION_PNDEV);
            w.u32(d.addr);
            w.str(&d.interface);
            w.str(&d.station_name);
            w.str(&d.product);
            w.u16(d.vendor_id);
            w.u16(d.device_id);
            for a in [&d.send, &d.recv] {
                w.u32(a.at);
                w.u32(a.len);
                w.u32(a.swap.len() as u32);
                for &(o, n) in &a.swap {
                    w.u16(o);
                    w.u8(n);
                }
            }
        }
        for s in &self.rtu_slaves {
            w.u8(SECTION_RTU_SLAVE);
            w.u32(s.server.addr);
            w.str(&s.port);
            w.u32(s.server.hold.0);
            w.u32(s.server.hold.1);
            w.u8(s.server.high_first as u8);
            put_spans(&mut w, &s.server.spans);
        }
        let crc = crc32(&w.buf);
        w.u32(crc);
        w.buf
    }

    /// Reads only the header: name, family and device, and the checksum (the image's id).
    pub fn peek(data: &[u8]) -> Result<(String, Family, String, u32), ImageError> {
        let mut r = Reader::new(data);
        Self::header(&mut r).map(|(n, f, d)| (n, f, d, checksum(data)))
    }

    fn header(r: &mut Reader) -> Result<(String, Family, String), ImageError> {
        if r.take(4)? != MAGIC {
            return Err(ImageError::BadMagic);
        }
        let v = r.u16()?;
        if v != FORMAT_VERSION {
            return Err(ImageError::UnsupportedVersion(v));
        }
        let name = r.str()?;
        let family = match r.u8()? {
            0 => Family::RaspberryPi,
            1 => Family::Pico,
            _ => return Err(ImageError::BadValue("device family")),
        };
        Ok((name, family, r.str()?))
    }

    pub fn decode(data: &[u8]) -> Result<Image, ImageError> {
        if data.len() < 10 {
            return Err(ImageError::Truncated);
        }
        let (body, tail) = data.split_at(data.len() - 4);
        if crc32(body) != u32::from_le_bytes(tail.try_into().unwrap()) {
            // Report a bad magic before a bad checksum: it says more.
            if &data[..4] != MAGIC {
                return Err(ImageError::BadMagic);
            }
            return Err(ImageError::BadChecksum);
        }
        let mut r = Reader::new(body);
        let (name, family, device) = Self::header(&mut r)?;

        let n = r.u32()? as usize;
        let mut io = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            let gpio = r.u8()?;
            let addr = r.u32()?;
            let kind = match r.u8()? {
                0 => {
                    let pull = match r.u8()? {
                        0 => Pull::None,
                        1 => Pull::Up,
                        2 => Pull::Down,
                        _ => return Err(ImageError::BadValue("pull")),
                    };
                    IoKind::DigitalIn { pull, inverted: r.u8()? != 0 }
                }
                1 => IoKind::DigitalOut,
                2 => IoKind::AnalogIn,
                3 => IoKind::PwmOut { freq_hz: r.u32()? },
                4 => IoKind::ServoOut,
                5 => IoKind::Encoder { b: r.u8()? },
                6 => IoKind::Stepper { dir: r.u8()?, pos: r.u32()? },
                7 => IoKind::NeoPixel,
                8 => IoKind::Serial {
                    rx: r.u8()?,
                    line: crate::serial::Line {
                        baud: r.u32()?,
                        data_bits: r.u8()?,
                        parity: r.u8()?,
                        stop_bits: r.u8()?,
                        words: r.u8()?,
                        check: r.u8()?,
                        send: r.u32()?,
                        recv: r.u32()?,
                    },
                },
                _ => return Err(ImageError::BadValue("I/O mode")),
            };
            io.push(IoPoint { gpio, kind, addr });
        }

        let stack_base = r.u32()?;
        let mem_size = r.u32()?;
        let trace_slots = r.u32()?;
        let n = r.u32()? as usize;
        let mut functions = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            functions.push(Function { entry: r.u32()?, frame_size: r.u32()? });
        }
        let n = r.u32()? as usize;
        let mut tasks = Vec::with_capacity(n.min(64));
        for _ in 0..n {
            let func = r.u16()?;
            let number = r.u16()?;
            let kind = match r.u8()? {
                0 => TaskKind::Startup,
                1 => TaskKind::Cycle,
                2 => TaskKind::Cyclic { interval_ms: r.u32()?, phase_ms: r.u32()? },
                _ => return Err(ImageError::BadValue("task kind")),
            };
            if func as usize >= functions.len() {
                return Err(ImageError::BadValue("task function"));
            }
            tasks.push(Task { kind, func, number });
        }
        let init_image = r.bytes()?.to_vec();
        let n = r.u32()? as usize;
        let mut retain = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            let (a, b) = (r.u32()?, r.u32()?);
            if a > b || b > stack_base {
                return Err(ImageError::BadValue("retain range"));
            }
            retain.push((a, b));
        }
        let n = r.u32()? as usize;
        let mut code = Vec::with_capacity(n.min(r.remaining()));
        for _ in 0..n {
            code.push(decode_op(&mut r)?);
        }
        if init_image.len() as u32 != stack_base || stack_base > mem_size || functions.iter().any(|f| f.entry as usize >= code.len()) {
            return Err(ImageError::BadValue("memory layout"));
        }
        let mut web = None;
        let mut opcua = None;
        let mut modbus_server = None;
        let mut modbus_clients = Vec::new();
        let mut logix_clients = Vec::new();
        let mut csv = Vec::new();
        let mut rtu_masters = Vec::new();
        let mut rtu_slaves = Vec::new();
        let mut enip = None;
        let mut pndev = None;
        let mut profinet = None;
        while r.remaining() > 0 {
            match r.u8()? {
                SECTION_WEB => {
                    let addr = r.u32()?;
                    let port = r.u16()?;
                    let pin = r.u32()?;
                    let (ssid, password) = (r.str()?, r.str()?);
                    let n = r.u32()? as usize;
                    let mut tags = Vec::with_capacity(n.min(crate::web::MAX_TAGS));
                    for _ in 0..n {
                        let name = r.str()?;
                        let type_name = r.str()?;
                        let ty = ty_from_code(r.u8()?).ok_or(ImageError::BadValue("web tag type"))?;
                        let (addr, writable) = (r.u32()?, r.u8()? != 0);
                        if addr / 8 + ty.bytes() > stack_base {
                            return Err(ImageError::BadValue("web tag address"));
                        }
                        tags.push(crate::web::WebTag { name, type_name, ty, addr, writable });
                    }
                    if addr / 8 + crate::web::SIZE > stack_base {
                        return Err(ImageError::BadValue("web server address"));
                    }
                    web = Some(crate::web::WebServer { addr, port, pin, ssid, password, tags, fixed_ip: None });
                }
                SECTION_FIXED_IP => {
                    let f = crate::web::FixedIp { address: r.u32()?, prefix: r.u8()?, gateway: r.u32()?, dns: r.u32()? };
                    if !(1..=30).contains(&f.prefix) {
                        return Err(ImageError::BadValue("fixed IP prefix"));
                    }
                    if let Some(w) = &mut web {
                        w.fixed_ip = Some(f);
                    }
                }
                SECTION_OPCUA => {
                    let addr = r.u32()?;
                    let port = r.u16()?;
                    let security = r.u8()?;
                    let (user, password) = (r.str()?, r.str()?);
                    let n = r.u32()? as usize;
                    let mut tags = Vec::with_capacity(n.min(crate::opcua::MAX_TAGS));
                    for _ in 0..n {
                        let name = r.str()?;
                        let type_name = r.str()?;
                        let ty = ty_from_code(r.u8()?).ok_or(ImageError::BadValue("OPC UA tag type"))?;
                        let (addr, writable) = (r.u32()?, r.u8()? != 0);
                        if addr / 8 + ty.bytes() > stack_base {
                            return Err(ImageError::BadValue("OPC UA tag address"));
                        }
                        tags.push(crate::web::WebTag { name, type_name, ty, addr, writable });
                    }
                    if addr / 8 + crate::opcua::SIZE > stack_base {
                        return Err(ImageError::BadValue("OPC UA server address"));
                    }
                    opcua = Some(crate::opcua::OpcUaServer { addr, port, security, user, password, tags });
                }
                SECTION_MODBUS_SERVER => {
                    let addr = r.u32()?;
                    let port = r.u16()?;
                    let hold = (r.u32()?, r.u32()?);
                    let high_first = r.u8()? != 0;
                    let spans = get_spans(&mut r)?;
                    if addr / 8 + crate::modbus::SERVER_SIZE > stack_base || hold.0.saturating_add(hold.1) > stack_base {
                        return Err(ImageError::BadValue("Modbus server address"));
                    }
                    modbus_server = Some(crate::modbus::ModbusServer { addr, port, hold, high_first, spans });
                }
                SECTION_MODBUS_CLIENT => {
                    let addr = r.u32()?;
                    let host = r.str()?;
                    let high_first = r.u8()? != 0;
                    let n = r.u32()? as usize;
                    let mut jobs = Vec::with_capacity(n.min(crate::modbus::MAX_JOBS));
                    for _ in 0..n {
                        jobs.push(get_job(&mut r, stack_base)?);
                    }
                    if addr / 8 + crate::modbus::CLIENT_SIZE > stack_base || modbus_clients.len() >= crate::modbus::MAX_CLIENTS {
                        return Err(ImageError::BadValue("Modbus client"));
                    }
                    modbus_clients.push(crate::modbus::ModbusClient { addr, host, high_first, jobs });
                }
                SECTION_LOGIX_CLIENT => {
                    use crate::logix::{Job, LogixClient, TagType, MAX_CLIENTS, MAX_JOBS, SIZE};
                    let bad = Err(ImageError::BadValue("EtherNet/IP client"));
                    let addr = r.u32()?;
                    let host = r.str()?;
                    let n = r.u32()? as usize;
                    if n > MAX_JOBS || logix_clients.len() >= MAX_CLIENTS || addr / 8 + SIZE > stack_base {
                        return bad;
                    }
                    let mut jobs = Vec::with_capacity(n);
                    for _ in 0..n {
                        let write = r.u8()? != 0;
                        let Some(ty) = TagType::from_code(r.u16()?) else { return bad };
                        let tag = r.str()?;
                        let path = r.bytes()?.to_vec();
                        let first_bit = Some(r.u32()?).filter(|b| *b != u32::MAX);
                        let job = Job { write, ty, tag, path, first_bit, count: r.u16()?, local: r.u32()? };
                        if !job.valid(stack_base) {
                            return bad;
                        }
                        jobs.push(job);
                    }
                    logix_clients.push(LogixClient { addr, host, jobs });
                }
                SECTION_PROFINET => profinet = Some(decode_profinet(&mut r)?),
                SECTION_CSV => {
                    let o = decode_csv(&mut r)?;
                    if !o.valid(stack_base) || csv.len() >= crate::csv::MAX_OBJECTS {
                        return Err(ImageError::BadValue("CSV file object"));
                    }
                    csv.push(o);
                }
                SECTION_RTU_MASTER => {
                    use crate::rtu::{RtuJob, RtuMaster, MASTER_SIZE, MAX_PORTS, MAX_UNIT};
                    let bad = Err(ImageError::BadValue("Modbus RTU master"));
                    let (addr, port, high_first) = (r.u32()?, r.str()?, r.u8()? != 0);
                    let n = r.u32()? as usize;
                    if n > crate::modbus::MAX_JOBS || rtu_masters.len() >= MAX_PORTS || (addr / 8).saturating_add(MASTER_SIZE) > stack_base {
                        return bad;
                    }
                    let mut jobs = Vec::with_capacity(n);
                    for _ in 0..n {
                        let unit = r.u8()?;
                        let job = get_job(&mut r, stack_base)?;
                        if unit > MAX_UNIT || (unit == 0 && !job.kind.writes()) {
                            return bad;
                        }
                        jobs.push(RtuJob { unit, job });
                    }
                    rtu_masters.push(RtuMaster { addr, port, high_first, jobs });
                }
                SECTION_RTU_SLAVE => {
                    use crate::rtu::{RtuSlave, MAX_PORTS, SLAVE_SIZE};
                    let (addr, port, hold, high_first) = (r.u32()?, r.str()?, (r.u32()?, r.u32()?), r.u8()? != 0);
                    let spans = get_spans(&mut r)?;
                    if rtu_slaves.len() >= MAX_PORTS || (addr / 8).saturating_add(SLAVE_SIZE) > stack_base || hold.0.saturating_add(hold.1) > stack_base {
                        return Err(ImageError::BadValue("Modbus RTU slave"));
                    }
                    rtu_slaves.push(RtuSlave { server: crate::modbus::ModbusServer { addr, port: 0, hold, high_first, spans }, port });
                }
                SECTION_ENIP => {
                    let a = crate::enip::Adapter { addr: r.u32()?, send: (r.u32()?, r.u32()?), recv: (r.u32()?, r.u32()?) };
                    if !a.valid(stack_base) {
                        return Err(ImageError::BadValue("EtherNet/IP adapter"));
                    }
                    enip = Some(a);
                }
                SECTION_PNDEV => {
                    let bad = Err(ImageError::BadValue("PROFINET device"));
                    let (addr, interface, station_name, product, vendor_id, device_id) = (r.u32()?, r.str()?, r.str()?, r.str()?, r.u16()?, r.u16()?);
                    let mut data = || -> Result<Option<crate::pndev::Data>, ImageError> {
                        let (at, len, n) = (r.u32()?, r.u32()?, r.u32()?);
                        if n > crate::pndev::MAX_BYTES {
                            return Ok(None);
                        }
                        let mut swap = Vec::new();
                        for _ in 0..n {
                            swap.push((r.u16()?, r.u8()?));
                        }
                        Ok(Some(crate::pndev::Data { at, len, swap }))
                    };
                    let (Some(send), Some(recv)) = (data()?, data()?) else { return bad };
                    let d = crate::pndev::Device { addr, interface, station_name, product, vendor_id, device_id, send, recv };
                    if !d.valid(stack_base) {
                        return bad;
                    }
                    pndev = Some(d);
                }
                // A later section this runtime doesn't know: the rest is ignored.
                _ => break,
            }
        }
        let program = Program { code, functions, tasks, init_image, retain, stack_base, mem_size, trace_slots };
        Ok(Image { name, family, device, io, program, web, opcua, modbus_server, modbus_clients, logix_clients, csv, rtu_masters, rtu_slaves, enip, pndev, profinet })
    }
}

fn encode_csv(w: &mut Writer, o: &crate::csv::CsvObject) {
    use crate::csv::NamePart;
    w.u8(SECTION_CSV);
    w.u32(o.addr);
    w.u32(o.name.len() as u32);
    for p in &o.name {
        match p {
            NamePart::Text(t) => {
                w.u8(0);
                w.str(t);
            }
            NamePart::No(digits) => {
                w.u8(1);
                w.u8(*digits);
            }
            NamePart::Date => w.u8(2),
            NamePart::Time => w.u8(3),
            NamePart::Name => w.u8(4),
        }
    }
    w.u32(o.name_chars.0);
    w.u16(o.name_chars.1);
    w.u8(o.separator);
    w.u8(o.decimal_comma as u8 | (o.header as u8) << 1 | (o.timestamp as u8) << 2);
    w.i32(o.utc_offset_min);
    w.u8(o.dst);
    w.u32(o.base);
    w.u32(o.stride);
    w.u32(o.rows);
    w.u32(o.columns.len() as u32);
    for c in &o.columns {
        w.str(&c.name);
        w.u32(c.ty.code());
        w.u32(c.offset);
    }
}

fn decode_csv(r: &mut Reader) -> Result<crate::csv::CsvObject, ImageError> {
    use crate::csv::*;
    let bad = || ImageError::BadValue("CSV file object");
    let addr = r.u32()?;
    let n = r.u32()? as usize;
    let mut name = Vec::with_capacity(n.min(16));
    for _ in 0..n {
        name.push(match r.u8()? {
            0 => NamePart::Text(r.str()?),
            1 => NamePart::No(r.u8()?),
            2 => NamePart::Date,
            3 => NamePart::Time,
            4 => NamePart::Name,
            _ => return Err(bad()),
        });
    }
    let name_chars = (r.u32()?, r.u16()?);
    let (separator, flags) = (r.u8()?, r.u8()?);
    let (utc_offset_min, dst) = (r.i32()?, r.u8()?);
    let (base, stride, rows) = (r.u32()?, r.u32()?, r.u32()?);
    let n = r.u32()? as usize;
    if n > MAX_COLUMNS {
        return Err(bad());
    }
    let mut columns = Vec::with_capacity(n);
    for _ in 0..n {
        let name = r.str()?;
        let ty = ColType::from_code(r.u32()?).ok_or_else(bad)?;
        columns.push(Column { name, ty, offset: r.u32()? });
    }
    let (decimal_comma, header, timestamp) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
    Ok(CsvObject { addr, name, name_chars, separator, decimal_comma, header, timestamp, utc_offset_min, dst, base, stride, rows, columns })
}

fn decode_profinet(r: &mut Reader) -> Result<crate::profinet::Profinet, ImageError> {
    use crate::profinet::*;
    let bad = ImageError::BadValue("Profinet configuration");
    let (interface, station_name) = (r.str()?, r.str()?);
    let n = r.u32()? as usize;
    if n > MAX_DEVICES {
        return Err(bad);
    }
    let mut devices = Vec::with_capacity(n);
    for _ in 0..n {
        let station_name = r.str()?;
        let (ip, netmask, gateway) = (r.u32()?, r.u32()?, r.u32()?);
        let (vendor_id, device_id) = (r.u16()?, r.u16()?);
        let type_name = r.str()?;
        let (send_clock_factor, reduction_ratio, watchdog_factor) = (r.u16()?, r.u16()?, r.u16()?);
        let rt_class = r.u8()?;
        let ns = r.u32()? as usize;
        let mut slots = Vec::with_capacity(ns.min(MAX_SUBSLOTS));
        let mut total = 0;
        for _ in 0..ns {
            let (slot, module_ident) = (r.u16()?, r.u32()?);
            let name = r.str()?;
            let nss = r.u32()? as usize;
            total += nss;
            if total > MAX_SUBSLOTS {
                return Err(bad);
            }
            let mut subslots = Vec::with_capacity(nss);
            for _ in 0..nss {
                let (subslot, api, ident) = (r.u16()?, r.u32()?, r.u32()?);
                let name = r.str()?;
                let (input_len, output_len, i_addr, q_addr) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
                let nr = r.u32()? as usize;
                let mut records = Vec::with_capacity(nr.min(64));
                for _ in 0..nr {
                    let index = r.u16()?;
                    records.push((index, r.bytes()?.to_vec()));
                }
                let mut spans = || -> Result<Vec<(u16, u8)>, ImageError> {
                    let n = r.u32()? as usize;
                    let mut v = Vec::with_capacity(n.min(256));
                    for _ in 0..n {
                        v.push((r.u16()?, r.u8()?));
                    }
                    Ok(v)
                };
                let (in_swap, out_swap) = (spans()?, spans()?);
                let s = Subslot { subslot, api, ident, name, input_len, output_len, i_addr, q_addr, records, in_swap, out_swap };
                if !s.fits() {
                    return Err(ImageError::BadValue("Profinet address"));
                }
                subslots.push(s);
            }
            slots.push(Slot { slot, module_ident, name, subslots });
        }
        devices.push(Device {
            station_name,
            ip,
            netmask,
            gateway,
            vendor_id,
            device_id,
            type_name,
            send_clock_factor,
            reduction_ratio,
            watchdog_factor,
            rt_class,
            slots,
        });
    }
    Ok(Profinet { interface, station_name, devices })
}

fn put_spans(w: &mut Writer, spans: &[crate::modbus::Span]) {
    w.u32(spans.len() as u32);
    for &(start, n) in spans {
        w.u16(start);
        w.u8(n);
    }
}

fn put_job(w: &mut Writer, j: &crate::modbus::Job) {
    w.u8(j.kind.code());
    w.u16(j.remote);
    w.u16(j.count);
    w.u32(j.local);
    put_spans(w, &j.spans);
}

fn get_job(r: &mut Reader, stack_base: u32) -> Result<crate::modbus::Job, ImageError> {
    use crate::modbus::{Job, JobKind};
    let kind = JobKind::from_code(r.u8()?).ok_or(ImageError::BadValue("Modbus job"))?;
    let (remote, count, local) = (r.u16()?, r.u16()?, r.u32()?);
    let spans = get_spans(r)?;
    let end = match () {
        _ if !kind.bits() => local as u64 + 16 * count as u64,
        _ if local / 8 >= crate::layout::DB_START => local as u64 + 8 * count as u64,
        _ => local as u64 + count as u64,
    };
    if count == 0 || count > kind.max_count() || end > 8 * stack_base as u64 || (!kind.bits() && local % 8 != 0) {
        return Err(ImageError::BadValue("Modbus job"));
    }
    Ok(Job { kind, remote, count, local, spans })
}

fn get_spans(r: &mut Reader) -> Result<Vec<crate::modbus::Span>, ImageError> {
    let n = r.u32()? as usize;
    let mut spans = Vec::with_capacity(n.min(r.remaining() / 3));
    for _ in 0..n {
        let s = (r.u16()?, r.u8()?);
        if !matches!(s.1, 2 | 4) || spans.last().is_some_and(|l: &crate::modbus::Span| l.0 as u32 + l.1 as u32 > s.0 as u32) {
            return Err(ImageError::BadValue("Modbus word order"));
        }
        spans.push(s);
    }
    Ok(spans)
}

/// The checksum stored at the end of an encoded image; identifies the program.
pub fn checksum(data: &[u8]) -> u32 {
    if data.len() < 4 {
        return 0;
    }
    u32::from_le_bytes(data[data.len() - 4..].try_into().unwrap())
}
