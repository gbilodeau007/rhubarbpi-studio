//! Instruction set.
//!
//! The VM is a stack machine. Every stack slot is 64 bits: integers are held as `i64`
//! (unsigned 64-bit values as their bit pattern), floats as `f64` bits, and booleans
//! as 0/1. Integer results are narrowed to their PLC type with [`Op::Wrap`] by the
//! compiler, so overflow behaves as on a real PLC (Int 32767 + 1 = -32768).
//!
//! Memory addresses are *bit* addresses (byte * 8 + bit), so `%M0.3` and a Bool in a
//! DB use the same instructions. Loads and stores of non-Bool types must be
//! byte-aligned.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// The type of a value in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Ty {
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
}

impl Ty {
    /// Size in bytes in memory. A Bool variable occupies one byte (bit 0), except in
    /// the I/Q/M areas where it is addressed by bit.
    pub const fn bytes(self) -> u32 {
        match self {
            Ty::Bool | Ty::I8 | Ty::U8 => 1,
            Ty::I16 | Ty::U16 => 2,
            Ty::I32 | Ty::U32 | Ty::F32 => 4,
            Ty::I64 | Ty::U64 | Ty::F64 => 8,
        }
    }

    pub const fn is_float(self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }

    pub const fn is_signed(self) -> bool {
        matches!(self, Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64)
    }

    /// Narrows an integer to this type's range, wrapping like two's complement.
    pub fn wrap(self, v: i64) -> i64 {
        match self {
            Ty::Bool => (v != 0) as i64,
            Ty::I8 => v as i8 as i64,
            Ty::I16 => v as i16 as i64,
            Ty::I32 => v as i32 as i64,
            Ty::U8 => v as u8 as i64,
            Ty::U16 => v as u16 as i64,
            Ty::U32 => v as u32 as i64,
            Ty::I64 | Ty::U64 | Ty::F32 | Ty::F64 => v,
        }
    }

    /// Bit mask of the type's width (for bitwise NOT and rotations).
    pub const fn mask(self) -> u64 {
        match self.bytes() {
            1 => 0xFF,
            2 => 0xFFFF,
            4 => 0xFFFF_FFFF,
            _ => u64::MAX,
        }
    }
}

/// What a memory offset is relative to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Base {
    /// Absolute address.
    Abs,
    /// Relative to the current FB instance.
    Inst,
    /// Relative to the current call frame (temps, FC parameters).
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Cmp {
    pub fn eval<T: PartialOrd>(self, a: T, b: T) -> bool {
        match self {
            Cmp::Eq => a == b,
            Cmp::Ne => a != b,
            Cmp::Lt => a < b,
            Cmp::Le => a <= b,
            Cmp::Gt => a > b,
            Cmp::Ge => a >= b,
        }
    }
}

/// One-argument float functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum MathFn {
    Abs,
    Sqrt,
    Ln,
    Log,
    Exp,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    /// Round half away from zero, result stays float.
    Round,
    Trunc,
}

/// Built-in function blocks, implemented natively. Their instance layout is in
/// [`crate::stdfb`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum StdFb {
    Ton,
    Tof,
    Tp,
    Ctu,
    Ctd,
    Ctud,
    RTrig,
    FTrig,
    /// Technology object: ramp function generator.
    Rfg,
    /// Technology object: RC servo.
    RcServo,
    /// Technology object: stepper motor on a step/direction driver.
    Stepper,
    /// Technology object: encoder used as a dial (a knob that sets a value).
    EncDial,
    /// Technology object: encoder measuring a motor or machine position.
    EncPos,
    /// Technology object: NeoPixel (WS2812) LED string.
    NeoPixel,
    /// Refreshes the system tags (always on/off, clocks); the compiler calls it at
    /// the start of every OB. Not callable from programs.
    System,
    /// Technology object: serial (RS232) telegrams.
    Serial,
    /// Technology object: web server showing and changing tags.
    WebServer,
    /// Refreshes the date and time system tags (_TOD, _Date…) from the device's
    /// wall clock; called at the start of every OB like `System`. Not callable.
    Clock,
    /// Technology object: OPC UA server (Raspberry Pi).
    OpcUa,
    /// Technology object: Modbus TCP server (Raspberry Pi).
    ModbusServer,
    /// Technology object: Modbus TCP client (Raspberry Pi).
    ModbusClient,
    /// Technology object: EtherNet/IP client for Allen-Bradley Logix tags (Raspberry Pi).
    LogixClient,
    /// Technology object: CSV files on the device (Raspberry Pi).
    Csv,
    /// Technology objects: Modbus on a serial line (Raspberry Pi).
    RtuMaster,
    RtuSlave,
    /// Technology object: EtherNet/IP adapter, I/O of a Logix controller (Raspberry Pi).
    EtherNetIp,
    /// Technology object: PROFINET device, I/O of another controller (Raspberry Pi).
    Profinet,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Op {
    Nop,
    /// Push an integer or bool (0/1).
    PushI(i64),
    PushF(f64),

    /// Push the value at base + offset (bit offset).
    Load(Ty, Base, u32),
    /// Pop a value and store it at base + offset.
    Store(Ty, Base, u32),
    /// Push the absolute bit address base + offset.
    Addr(Base, u32),
    /// Pop an address, push the value there.
    LoadInd(Ty),
    /// Pop a value, then an address, and store the value there.
    StoreInd(Ty),
    /// Pop an index, then an address; push address + (index - lo) * stride.
    /// Faults if the index is outside lo..=hi.
    Index { lo: i32, hi: i32, stride: u32 },

    Dup,
    /// Copy the second value to the top.
    Over,
    Swap,
    Pop,

    AddI,
    SubI,
    MulI,
    /// Signed division, truncating toward zero. Faults on division by zero.
    DivI,
    ModI,
    /// Unsigned division and modulo (for 64-bit unsigned values).
    DivU,
    ModU,
    NegI,
    AbsI,
    /// Narrow the integer on top of the stack to a type.
    Wrap(Ty),

    AddF,
    SubF,
    MulF,
    DivF,
    NegF,
    PowF,
    /// Round the float on top to f32 precision (after Real arithmetic).
    ToF32,
    Math(MathFn),

    CmpI(Cmp),
    CmpU(Cmp),
    CmpF(Cmp),
    MinI,
    MaxI,
    MinF,
    MaxF,

    And,
    Or,
    Xor,
    Not,
    BitAnd,
    BitOr,
    BitXor,
    /// Bitwise NOT within the type's width.
    BitNot(Ty),
    /// Pop count n, then value; shift/rotate within the type's width.
    Shl(Ty),
    Shr(Ty),
    Rol(Ty),
    Ror(Ty),

    /// Signed integer to float.
    I2F,
    /// Unsigned integer to float.
    U2F,
    /// Float to integer, truncating.
    F2I,
    /// Float to integer, rounding half away from zero (as REAL_TO_INT).
    F2IRound,
    /// SET_CLOCK: pop a Time_Of_Day, a Date (both local time), then the bit address of
    /// the clock area (for the time zone); set the device's clock unless it has network
    /// time, and push the status (see `stdfb::SET_CLOCK_*`).
    SetClock,
    /// Status of COM_Read and COM_Write: pop a number of bytes, then the first byte (as
    /// a memory address in the I or Q area), and push 0, or `profinet::COM_READ_FAULT` /
    /// `COM_WRITE_FAULT` when one of the bytes belongs to a Profinet device that isn't
    /// exchanging good data.
    IoStatus,

    Jmp(u32),
    /// Pop a bool; jump if it is false.
    Jz(u32),
    /// Pop a bool; jump if it is true.
    Jnz(u32),
    /// Call function `n` (an FC or OB): arguments are on the stack, the callee's
    /// prologue stores them.
    Call(u16),
    /// Pop an instance address and call function `n` (an FB) with it.
    CallFb(u16),
    Ret,
    /// Pop an instance address and run a built-in FB on it.
    StdFb(StdFb),
    /// Copy the bool on top of the stack (without popping) into trace slot `n`,
    /// for live display of ladder power flow.
    Trace(u32),
}
