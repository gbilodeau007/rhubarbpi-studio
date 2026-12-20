//! Modbus requests, answers and their descriptions for the traffic log.

use plc_vm::modbus as mb;
use serde::{Deserialize, Serialize};

/// The four tables that can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Table {
    Coils,
    DiscreteInputs,
    #[default]
    HoldingRegisters,
    InputRegisters,
}

impl Table {
    pub const ALL: [Table; 4] = [Table::Coils, Table::DiscreteInputs, Table::HoldingRegisters, Table::InputRegisters];

    pub fn label(self) -> &'static str {
        match self {
            Table::Coils => "Coils (FC 1)",
            Table::DiscreteInputs => "Discrete inputs (FC 2)",
            Table::HoldingRegisters => "Holding registers (FC 3)",
            Table::InputRegisters => "Input registers (FC 4)",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Table::Coils => "Coils",
            Table::DiscreteInputs => "Inputs",
            Table::HoldingRegisters => "Holding",
            Table::InputRegisters => "Input regs",
        }
    }

    pub fn read_code(self) -> u8 {
        match self {
            Table::Coils => mb::READ_COILS,
            Table::DiscreteInputs => mb::READ_DISCRETE_INPUTS,
            Table::HoldingRegisters => mb::READ_HOLDING_REGISTERS,
            Table::InputRegisters => mb::READ_INPUT_REGISTERS,
        }
    }

    pub fn bits(self) -> bool {
        matches!(self, Table::Coils | Table::DiscreteInputs)
    }

    /// Whether clients can write this table.
    pub fn writable(self) -> bool {
        matches!(self, Table::Coils | Table::HoldingRegisters)
    }

    pub fn max_read(self) -> u16 {
        if self.bits() { mb::MAX_READ_BITS } else { mb::MAX_READ_REGISTERS }
    }

    /// The number device manuals give address `addr`: 00001, 10001, 30001, 40001
    /// (six digits past 9999).
    pub fn number(self, addr: u16) -> String {
        let lead = match self {
            Table::Coils => 0,
            Table::DiscreteInputs => 1,
            Table::InputRegisters => 3,
            Table::HoldingRegisters => 4,
        };
        let n = addr as u32 + 1;
        if n <= 9999 { format!("{lead}{n:04}") } else { format!("{lead}{n:05}") }
    }
}

pub fn read(table: Table, addr: u16, count: u16) -> Vec<u8> {
    let mut p = vec![table.read_code()];
    p.extend(addr.to_be_bytes());
    p.extend(count.to_be_bytes());
    p
}

pub fn write_coil(addr: u16, on: bool) -> Vec<u8> {
    let mut p = vec![mb::WRITE_SINGLE_COIL];
    p.extend(addr.to_be_bytes());
    p.extend(if on { [0xFF, 0x00] } else { [0, 0] });
    p
}

pub fn write_register(addr: u16, value: u16) -> Vec<u8> {
    let mut p = vec![mb::WRITE_SINGLE_REGISTER];
    p.extend(addr.to_be_bytes());
    p.extend(value.to_be_bytes());
    p
}

pub fn write_coils(addr: u16, bits: &[bool]) -> Vec<u8> {
    let mut p = vec![mb::WRITE_MULTIPLE_COILS];
    p.extend(addr.to_be_bytes());
    p.extend((bits.len() as u16).to_be_bytes());
    let mut data = vec![0u8; bits.len().div_ceil(8)];
    for (i, b) in bits.iter().enumerate() {
        if *b {
            data[i / 8] |= 1 << (i % 8);
        }
    }
    p.push(data.len() as u8);
    p.extend(data);
    p
}

pub fn write_registers(addr: u16, regs: &[u16]) -> Vec<u8> {
    let mut p = vec![mb::WRITE_MULTIPLE_REGISTERS];
    p.extend(addr.to_be_bytes());
    p.extend((regs.len() as u16).to_be_bytes());
    p.push((regs.len() * 2) as u8);
    for r in regs {
        p.extend(r.to_be_bytes());
    }
    p
}

pub fn exception_name(code: u8) -> &'static str {
    match code {
        1 => "illegal function",
        2 => "illegal data address",
        3 => "illegal data value",
        4 => "server device failure",
        5 => "acknowledge",
        6 => "server device busy",
        8 => "memory parity error",
        10 => "gateway path unavailable",
        11 => "gateway target device failed to respond",
        _ => "unknown exception",
    }
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The server answered with an exception code.
    Exception(u8),
    /// No usable answer: a client status (STATUS_TIMEOUT, ...).
    Status(u32),
    /// The answer doesn't fit the request.
    BadAnswer(String),
}

impl Failure {
    pub fn text(&self) -> String {
        match self {
            Failure::Exception(c) => format!("exception {c}: {}", exception_name(*c)),
            Failure::Status(s) => status_text(*s).into(),
            Failure::BadAnswer(m) => format!("bad answer: {m}"),
        }
    }
}

pub fn status_text(s: u32) -> &'static str {
    match s {
        mb::STATUS_CONNECT_FAILED => "cannot connect",
        mb::STATUS_TIMEOUT => "no answer (timeout)",
        mb::STATUS_CLOSED => "connection closed",
        mb::STATUS_BAD_ANSWER => "not a Modbus TCP answer",
        mb::STATUS_HOST_NOT_FOUND => "host not found",
        _ => "error",
    }
}

/// The exception in an answer, if it is one.
fn check(request: &[u8], answer: &[u8]) -> Result<(), Failure> {
    let f = request[0];
    match answer.first() {
        Some(a) if *a == f | 0x80 => Err(Failure::Exception(answer.get(1).copied().unwrap_or(0))),
        Some(a) if *a == f => Ok(()),
        Some(a) => Err(Failure::BadAnswer(format!("function {a} answered to {f}"))),
        None => Err(Failure::BadAnswer("empty".into())),
    }
}

/// The values a read request got back: bits as 0/1.
pub fn read_answer(request: &[u8], answer: &[u8]) -> Result<Vec<u16>, Failure> {
    check(request, answer)?;
    let count = u16::from_be_bytes([request[3], request[4]]) as usize;
    let bits = matches!(request[0], mb::READ_COILS | mb::READ_DISCRETE_INPUTS);
    let want = if bits { count.div_ceil(8) } else { count * 2 };
    let n = *answer.get(1).ok_or_else(|| Failure::BadAnswer("too short".into()))? as usize;
    if n != want || answer.len() != 2 + n {
        return Err(Failure::BadAnswer(format!("{} data bytes, {want} expected", answer.len().saturating_sub(2))));
    }
    let data = &answer[2..];
    Ok(if bits {
        (0..count).map(|i| ((data[i / 8] >> (i % 8)) & 1) as u16).collect()
    } else {
        data.chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect()
    })
}

/// Checks a write's answer (an echo of address and value or count).
pub fn write_answer(request: &[u8], answer: &[u8]) -> Result<(), Failure> {
    check(request, answer)?;
    if answer.len() != 5 || answer[1..5] != request[1..5] {
        return Err(Failure::BadAnswer("does not echo the request".into()));
    }
    Ok(())
}

/// A request PDU in words, for the log.
pub fn describe_request(p: &[u8]) -> String {
    let word = |i: usize| p.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let (Some(f), Some(a)) = (p.first(), word(1)) else { return "?".into() };
    let n = word(3).unwrap_or(0);
    match *f {
        mb::READ_COILS => format!("FC1 read {n} coil(s) from {a}"),
        mb::READ_DISCRETE_INPUTS => format!("FC2 read {n} discrete input(s) from {a}"),
        mb::READ_HOLDING_REGISTERS => format!("FC3 read {n} holding register(s) from {a}"),
        mb::READ_INPUT_REGISTERS => format!("FC4 read {n} input register(s) from {a}"),
        mb::WRITE_SINGLE_COIL => format!("FC5 write coil {a} {}", if n == 0xFF00 { "ON" } else { "OFF" }),
        mb::WRITE_SINGLE_REGISTER => format!("FC6 write register {a} = {n} (16#{n:04X})"),
        mb::WRITE_MULTIPLE_COILS => format!("FC15 write {n} coil(s) from {a}"),
        mb::WRITE_MULTIPLE_REGISTERS => format!("FC16 write {n} register(s) from {a}"),
        f => format!("FC{f}"),
    }
}

/// An answer PDU in words, for the log.
pub fn describe_answer(p: &[u8]) -> String {
    match p.first() {
        Some(f) if f & 0x80 != 0 => {
            let c = p.get(1).copied().unwrap_or(0);
            format!("FC{} exception {c}: {}", f & 0x7F, exception_name(c))
        }
        Some(f @ 1..=4) => format!("FC{f} {} data byte(s)", p.get(1).copied().unwrap_or(0)),
        Some(f) => format!("FC{f} OK"),
        None => "empty".into(),
    }
}

/// Bytes as "01 03 00 00".
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&format!("{b:02X}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_answers() {
        let r = read(Table::HoldingRegisters, 0, 2);
        assert_eq!(r, vec![3, 0, 0, 0, 2]);
        assert_eq!(read_answer(&r, &[3, 4, 0x41, 0x48, 0, 0]), Ok(vec![0x4148, 0]));
        assert_eq!(read_answer(&r, &[0x83, 2]), Err(Failure::Exception(2)));
        assert!(matches!(read_answer(&r, &[3, 2, 0, 1]), Err(Failure::BadAnswer(_))));
        let c = read(Table::Coils, 8, 10);
        assert_eq!(read_answer(&c, &[1, 2, 0b0000_0101, 0b10]), Ok(vec![1, 0, 1, 0, 0, 0, 0, 0, 0, 1]));
        let w = write_coils(0, &[true, false, true, true, false, false, false, false, true]);
        assert_eq!(w, vec![15, 0, 0, 0, 9, 2, 0b0000_1101, 1]);
        assert_eq!(write_answer(&w, &[15, 0, 0, 0, 9]), Ok(()));
        let w = write_registers(10, &[1, 0xFFFF]);
        assert_eq!(w, vec![16, 0, 10, 0, 2, 4, 0, 1, 0xFF, 0xFF]);
        assert_eq!(write_answer(&w, &[0x90, 3]), Err(Failure::Exception(3)));
        assert_eq!(write_coil(5, true), vec![5, 0, 5, 0xFF, 0]);
        assert_eq!(write_answer(&write_register(1, 7), &[6, 0, 1, 0, 7]), Ok(()));
    }

    #[test]
    fn words() {
        assert_eq!(Table::HoldingRegisters.number(0), "40001");
        assert_eq!(Table::Coils.number(7), "00008");
        assert_eq!(Table::InputRegisters.number(10000), "310001");
        assert_eq!(describe_request(&write_coil(3, true)), "FC5 write coil 3 ON");
        assert_eq!(describe_answer(&[0x83, 2]), "FC3 exception 2: illegal data address");
        assert_eq!(hex(&[0, 0xAB, 1]), "00 AB 01");
    }
}
