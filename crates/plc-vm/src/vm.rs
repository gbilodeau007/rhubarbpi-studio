//! The interpreter.

use crate::ops::*;
use crate::profinet::IoFaults;
use crate::stdfb::{self, InstanceMem};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// A compiled function: an OB, FC or FB body.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Function {
    pub entry: u32,
    /// Size of the call frame in bytes (temps and FC parameters).
    pub frame_size: u32,
}

/// What a task is started by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum TaskKind {
    Startup,
    Cycle,
    Cyclic { interval_ms: u32, phase_ms: u32 },
}

/// An OB and when it runs.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Task {
    pub kind: TaskKind,
    pub func: u16,
    /// OB number, which orders tasks of the same kind.
    pub number: u16,
}

/// A program ready to run: code, functions, tasks and the initial memory image.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Program {
    pub code: Vec<Op>,
    pub functions: Vec<Function>,
    pub tasks: Vec<Task>,
    /// Initial values of everything below `stack_base` (I, Q, M and DBs).
    pub init_image: Vec<u8>,
    /// Byte ranges kept across a STOP→RUN transition (retentive data).
    pub retain: Vec<(u32, u32)>,
    /// First byte of the frame stack.
    pub stack_base: u32,
    /// Total memory size in bytes.
    pub mem_size: u32,
    /// Number of trace slots used for ladder power-flow display.
    pub trace_slots: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    DivisionByZero,
    IndexOutOfRange { index: i64, lo: i32, hi: i32 },
    /// A memory access outside the PLC's memory.
    BadAddress(u32),
    /// Too much nesting of calls or temps.
    StackOverflow,
    /// The cycle ran more instructions than its budget (an endless loop?).
    CycleTimeExceeded,
    /// Malformed program; a compiler bug.
    Internal,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::DivisionByZero => write!(f, "division by zero"),
            Fault::IndexOutOfRange { index, lo, hi } => write!(f, "array index {index} outside {lo}..{hi}"),
            Fault::BadAddress(a) => write!(f, "access to invalid address (byte {})", a / 8),
            Fault::StackOverflow => write!(f, "stack overflow (calls nested too deeply)"),
            Fault::CycleTimeExceeded => write!(f, "maximum cycle time exceeded (endless loop?)"),
            Fault::Internal => write!(f, "internal error in the program code"),
        }
    }
}

/// A fault and the instruction that caused it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultAt {
    pub fault: Fault,
    pub pc: u32,
}

#[derive(Debug, Clone, Copy)]
struct CallFrame {
    ret_pc: u32,
    fp: u32,
    inst: u32,
    mem_sp: u32,
}

const MAX_OPERAND_STACK: usize = 1024;
const MAX_CALL_DEPTH: usize = 64;

pub struct Vm {
    pub mem: Vec<u8>,
    stack: Vec<u64>,
    calls: Vec<CallFrame>,
    /// Frame pointer and instance base, as bit addresses.
    fp: u32,
    inst: u32,
    /// Next free byte of the frame stack.
    mem_sp: u32,
    /// PLC clock for timers, in milliseconds.
    pub now_ms: i64,
    /// Last power-flow values written by `Trace`.
    pub traces: Vec<u8>,
    /// Instance base (bit address) of the most recent call of each function,
    /// so monitoring can show an FB's last-called instance.
    pub last_instance: Vec<u32>,
    /// Unix time (UTC, ms) minus `now_ms`, once the owner knows the date and time.
    pub wall_offset: Option<i64>,
    /// The owner has the date and time from the network (NTP, or a synchronised
    /// system clock): SET_CLOCK then leaves the clock alone.
    pub network_time: bool,
    /// Set when SET_CLOCK changed `wall_offset`, for the owner to take it over.
    pub clock_set_by_program: bool,
    /// The input and output bytes of Profinet devices that aren't exchanging good data.
    pub io_faults: IoFaults,
}

impl InstanceMem for Vm {
    fn wall_offset(&self) -> Option<i64> {
        self.wall_offset
    }
    fn get_bool(&self, byte: u32) -> bool {
        self.mem.get(byte as usize).is_some_and(|b| b & 1 != 0)
    }
    fn set_bool(&mut self, byte: u32, v: bool) {
        if let Some(b) = self.mem.get_mut(byte as usize) {
            *b = v as u8;
        }
    }
    fn get_i32(&self, byte: u32) -> i32 {
        self.read_int(byte, 4) as i32
    }
    fn set_i32(&mut self, byte: u32, v: i32) {
        self.write_int(byte, 4, v as u64);
    }
    fn get_i16(&self, byte: u32) -> i16 {
        self.read_int(byte, 2) as i16
    }
    fn get_u8(&self, byte: u32) -> u8 {
        self.read_int(byte, 1) as u8
    }
    fn set_u8(&mut self, byte: u32, v: u8) {
        self.write_int(byte, 1, v as u64);
    }
    fn set_i16(&mut self, byte: u32, v: i16) {
        self.write_int(byte, 2, v as u64);
    }
    fn get_i64(&self, byte: u32) -> i64 {
        self.read_int(byte, 8) as i64
    }
    fn set_i64(&mut self, byte: u32, v: i64) {
        self.write_int(byte, 8, v as u64);
    }
}

impl Vm {
    pub fn new(p: &Program) -> Self {
        let mut vm = Vm {
            mem: vec![0; p.mem_size as usize],
            stack: Vec::with_capacity(64),
            calls: Vec::with_capacity(16),
            fp: 0,
            inst: 0,
            mem_sp: p.stack_base,
            now_ms: 0,
            traces: vec![0; p.trace_slots as usize],
            last_instance: vec![0; p.functions.len()],
            wall_offset: None,
            network_time: false,
            clock_set_by_program: false,
            io_faults: IoFaults::default(),
        };
        vm.reset_memory(p, false);
        vm
    }

    /// Loads the initial memory image. With `keep_retain`, retentive ranges keep
    /// their current values (warm restart).
    pub fn reset_memory(&mut self, p: &Program, keep_retain: bool) {
        let saved: Vec<(u32, Vec<u8>)> = if keep_retain {
            p.retain.iter().map(|&(a, b)| (a, self.mem[a as usize..b as usize].to_vec())).collect()
        } else {
            Vec::new()
        };
        self.mem.fill(0);
        let n = p.init_image.len().min(self.mem.len());
        self.mem[..n].copy_from_slice(&p.init_image[..n]);
        for (a, bytes) in saved {
            self.mem[a as usize..a as usize + bytes.len()].copy_from_slice(&bytes);
        }
        self.traces.fill(0);
    }

    /// SET_CLOCK on the clock area at byte `at`: local date and time of day in.
    fn set_clock(&mut self, at: u32, date: u16, tod: u32) -> i16 {
        use stdfb::{CLOCK_DST, CLOCK_OFFSET};
        if self.network_time {
            return stdfb::SET_CLOCK_NETWORK;
        }
        let local = (date as i64 + 7305) * 86_400_000 + tod as i64;
        let (off, dst) = (self.get_i32(at + CLOCK_OFFSET), self.get_u8(at + CLOCK_DST));
        let utc = stdfb::utc_time(local, off, dst);
        if tod >= 86_400_000 || utc < stdfb::CLOCK_SET_AFTER_MS {
            return stdfb::SET_CLOCK_INVALID;
        }
        self.wall_offset = Some(utc - self.now_ms);
        self.clock_set_by_program = true;
        // The date and time tags show the new time at once.
        let now = self.now_ms;
        stdfb::execute(StdFb::Clock, self, at, now);
        stdfb::SET_CLOCK_DONE
    }

    fn read_int(&self, byte: u32, n: u32) -> u64 {
        let mut v = 0u64;
        for i in (0..n).rev() {
            v = (v << 8) | *self.mem.get((byte + i) as usize).unwrap_or(&0) as u64;
        }
        v
    }

    fn write_int(&mut self, byte: u32, n: u32, v: u64) {
        for i in 0..n {
            if let Some(b) = self.mem.get_mut((byte + i) as usize) {
                *b = (v >> (8 * i)) as u8;
            }
        }
    }

    /// Reads a typed value at a bit address, as a stack slot.
    pub fn read(&self, ty: Ty, addr: u32) -> Result<u64, Fault> {
        read_value(&self.mem, ty, addr)
    }

    /// Writes a stack slot as a typed value at a bit address.
    pub fn write(&mut self, ty: Ty, addr: u32, v: u64) -> Result<(), Fault> {
        write_value(&mut self.mem, ty, addr, v)
    }

    fn base(&self, b: Base) -> u32 {
        match b {
            Base::Abs => 0,
            Base::Inst => self.inst,
            Base::Frame => self.fp,
        }
    }

    #[inline]
    fn pop(&mut self) -> Result<u64, Fault> {
        self.stack.pop().ok_or(Fault::Internal)
    }

    #[inline]
    fn push(&mut self, v: u64) -> Result<(), Fault> {
        if self.stack.len() >= MAX_OPERAND_STACK {
            return Err(Fault::StackOverflow);
        }
        self.stack.push(v);
        Ok(())
    }

    fn pop_i(&mut self) -> Result<i64, Fault> {
        self.pop().map(|v| v as i64)
    }

    fn pop_f(&mut self) -> Result<f64, Fault> {
        self.pop().map(f64::from_bits)
    }

    fn push_i(&mut self, v: i64) -> Result<(), Fault> {
        self.push(v as u64)
    }

    fn push_f(&mut self, v: f64) -> Result<(), Fault> {
        self.push(v.to_bits())
    }

    fn push_b(&mut self, v: bool) -> Result<(), Fault> {
        self.push(v as u64)
    }

    /// Opens a frame for `func`, zeroing its temps.
    fn enter(&mut self, p: &Program, func: u16, ret_pc: u32, inst: u32) -> Result<u32, Fault> {
        let f = p.functions.get(func as usize).ok_or(Fault::Internal)?;
        if self.calls.len() >= MAX_CALL_DEPTH {
            return Err(Fault::StackOverflow);
        }
        let frame_start = crate::layout::align_up(self.mem_sp, 8);
        let frame_end = frame_start + f.frame_size;
        if frame_end > p.mem_size {
            return Err(Fault::StackOverflow);
        }
        self.calls.push(CallFrame { ret_pc, fp: self.fp, inst: self.inst, mem_sp: self.mem_sp });
        self.mem[frame_start as usize..frame_end as usize].fill(0);
        self.fp = frame_start * 8;
        self.inst = inst;
        self.mem_sp = frame_end;
        if let Some(slot) = self.last_instance.get_mut(func as usize) {
            *slot = inst;
        }
        Ok(f.entry)
    }

    /// Runs function `func` (an OB) to completion. `budget` limits the number of
    /// instructions; returns how many were executed.
    pub fn run(&mut self, p: &Program, func: u16, budget: u64) -> Result<u64, FaultAt> {
        self.stack.clear();
        self.calls.clear();
        self.mem_sp = p.stack_base;
        self.fp = 0;
        self.inst = 0;
        let mut pc = self.enter(p, func, u32::MAX, 0).map_err(|fault| FaultAt { fault, pc: 0 })?;
        let mut steps = 0u64;
        loop {
            if steps >= budget {
                return Err(FaultAt { fault: Fault::CycleTimeExceeded, pc });
            }
            steps += 1;
            let op = *p.code.get(pc as usize).ok_or(FaultAt { fault: Fault::Internal, pc })?;
            match self.step(p, op, pc) {
                Ok(Some(next)) if next == u32::MAX => return Ok(steps),
                Ok(Some(next)) => pc = next,
                Ok(None) => pc += 1,
                Err(fault) => return Err(FaultAt { fault, pc }),
            }
        }
    }

    /// Executes one instruction. Returns the next pc if it is not pc + 1.
    fn step(&mut self, p: &Program, op: Op, pc: u32) -> Result<Option<u32>, Fault> {
        match op {
            Op::Nop => {}
            Op::PushI(v) => self.push_i(v)?,
            Op::PushF(v) => self.push_f(v)?,
            Op::Load(ty, b, off) => {
                let v = self.read(ty, self.base(b).wrapping_add(off))?;
                self.push(v)?;
            }
            Op::Store(ty, b, off) => {
                let v = self.pop()?;
                self.write(ty, self.base(b).wrapping_add(off), v)?;
            }
            Op::Addr(b, off) => self.push((self.base(b).wrapping_add(off)) as u64)?,
            Op::LoadInd(ty) => {
                let a = self.pop()? as u32;
                let v = self.read(ty, a)?;
                self.push(v)?;
            }
            Op::StoreInd(ty) => {
                let v = self.pop()?;
                let a = self.pop()? as u32;
                self.write(ty, a, v)?;
            }
            Op::Index { lo, hi, stride } => {
                let i = self.pop_i()?;
                let a = self.pop()? as u32;
                if i < lo as i64 || i > hi as i64 {
                    return Err(Fault::IndexOutOfRange { index: i, lo, hi });
                }
                self.push((a as u64).wrapping_add(((i - lo as i64) as u64) * stride as u64))?;
            }
            Op::Dup => {
                let v = *self.stack.last().ok_or(Fault::Internal)?;
                self.push(v)?;
            }
            Op::Over => {
                let n = self.stack.len();
                if n < 2 {
                    return Err(Fault::Internal);
                }
                let v = self.stack[n - 2];
                self.push(v)?;
            }
            Op::Swap => {
                let n = self.stack.len();
                if n < 2 {
                    return Err(Fault::Internal);
                }
                self.stack.swap(n - 1, n - 2);
            }
            Op::Pop => {
                self.pop()?;
            }
            Op::AddI | Op::SubI | Op::MulI | Op::DivI | Op::ModI | Op::DivU | Op::ModU | Op::MinI | Op::MaxI => {
                let b = self.pop_i()?;
                let a = self.pop_i()?;
                let r = match op {
                    Op::AddI => a.wrapping_add(b),
                    Op::SubI => a.wrapping_sub(b),
                    Op::MulI => a.wrapping_mul(b),
                    Op::DivI | Op::ModI | Op::DivU | Op::ModU if b == 0 => return Err(Fault::DivisionByZero),
                    Op::DivI => a.wrapping_div(b),
                    Op::ModI => a.wrapping_rem(b),
                    Op::DivU => ((a as u64) / (b as u64)) as i64,
                    Op::ModU => ((a as u64) % (b as u64)) as i64,
                    Op::MinI => a.min(b),
                    _ => a.max(b),
                };
                self.push_i(r)?;
            }
            Op::NegI => {
                let a = self.pop_i()?;
                self.push_i(a.wrapping_neg())?;
            }
            Op::AbsI => {
                let a = self.pop_i()?;
                self.push_i(a.wrapping_abs())?;
            }
            Op::Wrap(ty) => {
                let a = self.pop_i()?;
                self.push_i(ty.wrap(a))?;
            }
            Op::AddF | Op::SubF | Op::MulF | Op::DivF | Op::PowF | Op::MinF | Op::MaxF => {
                let b = self.pop_f()?;
                let a = self.pop_f()?;
                let r = match op {
                    Op::AddF => a + b,
                    Op::SubF => a - b,
                    Op::MulF => a * b,
                    Op::DivF => a / b,
                    Op::PowF => libm::pow(a, b),
                    Op::MinF => a.min(b),
                    _ => a.max(b),
                };
                self.push_f(r)?;
            }
            Op::NegF => {
                let a = self.pop_f()?;
                self.push_f(-a)?;
            }
            Op::ToF32 => {
                let a = self.pop_f()?;
                self.push_f(a as f32 as f64)?;
            }
            Op::Math(m) => {
                let a = self.pop_f()?;
                let r = match m {
                    MathFn::Abs => libm::fabs(a),
                    MathFn::Sqrt => libm::sqrt(a),
                    MathFn::Ln => libm::log(a),
                    MathFn::Log => libm::log10(a),
                    MathFn::Exp => libm::exp(a),
                    MathFn::Sin => libm::sin(a),
                    MathFn::Cos => libm::cos(a),
                    MathFn::Tan => libm::tan(a),
                    MathFn::Asin => libm::asin(a),
                    MathFn::Acos => libm::acos(a),
                    MathFn::Atan => libm::atan(a),
                    MathFn::Round => libm::round(a),
                    MathFn::Trunc => libm::trunc(a),
                };
                self.push_f(r)?;
            }
            Op::CmpI(c) => {
                let b = self.pop_i()?;
                let a = self.pop_i()?;
                self.push_b(c.eval(a, b))?;
            }
            Op::CmpU(c) => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push_b(c.eval(a, b))?;
            }
            Op::CmpF(c) => {
                let b = self.pop_f()?;
                let a = self.pop_f()?;
                self.push_b(c.eval(a, b))?;
            }
            Op::And | Op::Or | Op::Xor | Op::BitAnd | Op::BitOr | Op::BitXor => {
                let b = self.pop()?;
                let a = self.pop()?;
                self.push(match op {
                    Op::And | Op::BitAnd => a & b,
                    Op::Or | Op::BitOr => a | b,
                    _ => a ^ b,
                })?;
            }
            Op::Not => {
                let a = self.pop()?;
                self.push_b(a == 0)?;
            }
            Op::BitNot(ty) => {
                let a = self.pop()?;
                self.push_i(ty.wrap((!a & ty.mask()) as i64))?;
            }
            Op::Shl(ty) | Op::Shr(ty) | Op::Rol(ty) | Op::Ror(ty) => {
                let n = self.pop_i()?.clamp(0, 64) as u32;
                let v = self.pop()? & ty.mask();
                let w = ty.bytes() * 8;
                let r = match op {
                    Op::Shl(_) => if n >= 64 { 0 } else { v << n },
                    // Signed types keep their sign (as TIA Portal's SHR on Int and DInt).
                    Op::Shr(ty) if ty.is_signed() => (ty.wrap(v as i64) >> n.min(63)) as u64,
                    Op::Shr(_) => if n >= 64 { 0 } else { v >> n },
                    Op::Rol(_) => {
                        let n = n % w;
                        if n == 0 { v } else { (v << n) | (v >> (w - n)) }
                    }
                    _ => {
                        let n = n % w;
                        if n == 0 { v } else { (v >> n) | (v << (w - n)) }
                    }
                };
                self.push_i(ty.wrap((r & ty.mask()) as i64))?;
            }
            Op::I2F => {
                let a = self.pop_i()?;
                self.push_f(a as f64)?;
            }
            Op::U2F => {
                let a = self.pop()?;
                self.push_f(a as f64)?;
            }
            Op::F2I => {
                let a = self.pop_f()?;
                self.push_i(a as i64)?;
            }
            Op::F2IRound => {
                let a = self.pop_f()?;
                self.push_i(libm::round(a) as i64)?;
            }
            Op::Jmp(t) => return Ok(Some(t)),
            Op::Jz(t) => {
                if self.pop()? == 0 {
                    return Ok(Some(t));
                }
            }
            Op::Jnz(t) => {
                if self.pop()? != 0 {
                    return Ok(Some(t));
                }
            }
            Op::Call(f) => {
                let inst = self.inst;
                return self.enter(p, f, pc + 1, inst).map(Some);
            }
            Op::CallFb(f) => {
                let inst = self.pop()? as u32;
                return self.enter(p, f, pc + 1, inst).map(Some);
            }
            Op::Ret => {
                let fr = self.calls.pop().ok_or(Fault::Internal)?;
                self.fp = fr.fp;
                self.inst = fr.inst;
                self.mem_sp = fr.mem_sp;
                return Ok(Some(fr.ret_pc));
            }
            Op::StdFb(fb) => {
                let a = self.pop()? as u32;
                if !a.is_multiple_of(8) || (a / 8 + fb.size()) as usize > self.mem.len() {
                    return Err(Fault::BadAddress(a));
                }
                let now = self.now_ms;
                stdfb::execute(fb, self, a / 8, now);
            }
            Op::SetClock => {
                let tod = self.pop()? as u32;
                let date = self.pop()? as u16;
                let a = self.pop()? as u32;
                if !a.is_multiple_of(8) || (a / 8 + StdFb::Clock.size()) as usize > self.mem.len() {
                    return Err(Fault::BadAddress(a));
                }
                let status = self.set_clock(a / 8, date, tod);
                self.push(status as i64 as u64)?;
            }
            Op::IoStatus => {
                let len = self.pop()? as u32;
                let first = self.pop()? as u32;
                let status = self.io_faults.status(first, len);
                self.push(status as i64 as u64)?;
            }
            Op::Trace(slot) => {
                let v = *self.stack.last().ok_or(Fault::Internal)?;
                if let Some(t) = self.traces.get_mut(slot as usize) {
                    *t = (v != 0) as u8;
                }
            }
        }
        Ok(None)
    }
}

/// Reads a typed value at a bit address of a memory image, as a stack slot (signed
/// integers sign-extended, REAL widened to an LReal bit pattern).
pub fn read_value(mem: &[u8], ty: Ty, addr: u32) -> Result<u64, Fault> {
    let byte = addr / 8;
    let end = byte + ty.bytes();
    if end as usize > mem.len() || (ty != Ty::Bool && !addr.is_multiple_of(8)) {
        return Err(Fault::BadAddress(addr));
    }
    let mut raw = 0u64;
    for i in (0..ty.bytes()).rev() {
        raw = (raw << 8) | mem[(byte + i) as usize] as u64;
    }
    Ok(match ty {
        Ty::Bool => ((mem[byte as usize] >> (addr % 8)) & 1) as u64,
        Ty::I8 => raw as i8 as i64 as u64,
        Ty::I16 => raw as i16 as i64 as u64,
        Ty::I32 => raw as i32 as i64 as u64,
        Ty::F32 => (f32::from_bits(raw as u32) as f64).to_bits(),
        _ => raw,
    })
}

/// Writes a stack slot as a typed value at a bit address of a memory image.
pub fn write_value(mem: &mut [u8], ty: Ty, addr: u32, v: u64) -> Result<(), Fault> {
    let byte = addr / 8;
    let end = byte + ty.bytes();
    if end as usize > mem.len() || (ty != Ty::Bool && !addr.is_multiple_of(8)) {
        return Err(Fault::BadAddress(addr));
    }
    let v = match ty {
        Ty::Bool => {
            let bit = 1u8 << (addr % 8);
            let b = &mut mem[byte as usize];
            if v != 0 { *b |= bit } else { *b &= !bit }
            return Ok(());
        }
        Ty::F32 => (f64::from_bits(v) as f32).to_bits() as u64,
        _ => v,
    };
    for i in 0..ty.bytes() {
        mem[(byte + i) as usize] = (v >> (8 * i)) as u8;
    }
    Ok(())
}
