//! Serial (RS232) telegrams for the TPO_Serial technology object.
//!
//! A telegram carries a fixed number of 16-bit words (1..50) and a checksum. With 8
//! data bits it is binary:
//!
//! ```text
//! STX (0x02) | N | word 1 high, low | … | word N high, low | checksum | ETX (0x03)
//! ```
//!
//! With 7 data bits, bytes above 127 can't be sent, so the same values go as
//! uppercase hex characters:
//!
//! ```text
//! ':' | N as 2 hex | each word as 4 hex | checksum as hex | CR LF
//! ```
//!
//! The checksum covers N and the data bytes (high byte first, as on the wire):
//! an 8-bit sum, an 8-bit XOR, or a CRC-16/Modbus (2 bytes, low byte first; 4 hex
//! characters, low byte first, in the text form).
//!
//! The block ([`execute`]) runs in the program. Between cycles the runtime feeds the
//! bytes it received to [`receive`], which checks whole telegrams and copies their
//! words into the receive DB, and sends what [`telegram`] gives when the program
//! asked for it. The state they share lives in the instance DB.

use crate::image::{IoKind, IoPoint};
use crate::stdfb::{Field, InstanceMem, Param};
use crate::ops::Ty;
use alloc::vec::Vec;

/// Most words in a telegram.
pub const MAX_WORDS: usize = 50;
/// No DB connected (send or receive).
pub const NO_DB: u32 = u32::MAX;

pub const FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Send", Ty::Bool, 1, Param::In),
    ("Reset", Ty::Bool, 2, Param::In),
    ("Valid", Ty::Bool, 3, Param::Out),
    ("NewData", Ty::Bool, 4, Param::Out),
    ("GoodCount", Ty::I32, 8, Param::Out),
    ("BadCount", Ty::I32, 12, Param::Out),
    ("SentCount", Ty::I32, 16, Param::Out),
    ("Baud", Ty::I32, 20, Param::Config),
    ("DataBits", Ty::I16, 24, Param::Config),
    ("Parity", Ty::I16, 26, Param::Config),
    ("StopBits", Ty::I16, 28, Param::Config),
    ("Words", Ty::I16, 30, Param::Config),
    ("Checksum", Ty::I16, 32, Param::Config),
    ("Pin", Ty::I16, 34, Param::Config),
    ("SendDB", Ty::I16, 36, Param::Config),
    ("RecvDB", Ty::I16, 38, Param::Config),
    ("Timeout", Ty::I32, 40, Param::Config),
];
// Internal. The block: previous Send, a telegram to send. The runtime: totals of good
// and bad telegrams received and of telegrams sent, and whether the last one received
// was good. The block again: the totals it has seen, the time of the last good one.
const SEND_PREV: u32 = 44;
const PENDING: u32 = 45;
const LAST_OK: u32 = 46;
const RX_GOOD: u32 = 48;
const RX_BAD: u32 = 52;
const TX_SENT: u32 = 56;
const SEEN_GOOD: u32 = 60;
const SEEN_BAD: u32 = 64;
const SEEN_SENT: u32 = 68;
const LAST_GOOD: u32 = 72;
// Receiving: bytes of the telegram so far, and when the last ones came.
const RX_LEN: u32 = 80;
const RX_TIME: u32 = 88;
const RX_BUF: u32 = 96;
const RX_CAP: u32 = 224;
pub const SIZE: u32 = RX_BUF + RX_CAP;

/// Checksum kinds, by value of the Checksum setting.
pub const CHECKSUMS: &[&str] = &["Sum (8-bit)", "XOR (8-bit)", "CRC-16 (Modbus)"];
/// Parity, by value of the Parity setting.
pub const PARITIES: &[&str] = &["None", "Odd", "Even"];

const STX: u8 = 0x02;
const ETX: u8 = 0x03;

/// The block, called by the program.
pub fn execute(m: &mut impl InstanceMem, at: u32, now: i64) {
    let enable = m.get_bool(at);
    let send = m.get_bool(at + 1);
    if enable && send && !m.get_bool(at + SEND_PREV) {
        m.set_bool(at + PENDING, true);
    }
    m.set_bool(at + SEND_PREV, send);
    if !enable {
        m.set_bool(at + PENDING, false);
        m.set_bool(at + LAST_OK, false);
    }
    // What the runtime did since the last call.
    let (good, bad, sent) = (news(m, at, RX_GOOD, SEEN_GOOD), news(m, at, RX_BAD, SEEN_BAD), news(m, at, TX_SENT, SEEN_SENT));
    let reset = m.get_bool(at + 2);
    for (off, d) in [(8, good), (12, bad), (16, sent)] {
        let v = if reset { 0 } else { m.get_i32(at + off).wrapping_add(d) };
        m.set_i32(at + off, v);
    }
    if good != 0 {
        m.set_i64(at + LAST_GOOD, now);
    }
    let timeout = m.get_i32(at + 40) as i64;
    let fresh = timeout <= 0 || now - m.get_i64(at + LAST_GOOD) <= timeout;
    m.set_bool(at + 3, enable && m.get_bool(at + LAST_OK) && fresh);
    m.set_bool(at + 4, enable && good != 0);
}

/// How much a runtime total grew since the block last looked.
fn news(m: &mut impl InstanceMem, at: u32, total: u32, seen: u32) -> i32 {
    let t = m.get_i32(at + total);
    let d = t.wrapping_sub(m.get_i32(at + seen));
    m.set_i32(at + seen, t);
    d
}

/// The settings of a serial channel, as the image carries them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub baud: u32,
    pub data_bits: u8,
    /// 0 none, 1 odd, 2 even.
    pub parity: u8,
    pub stop_bits: u8,
    pub words: u8,
    pub check: u8,
    /// Bit addresses of the send and receive data, or [`NO_DB`].
    pub send: u32,
    pub recv: u32,
}

impl Line {
    pub fn of(p: &IoPoint) -> Option<Line> {
        match p.kind {
            IoKind::Serial { line, .. } => Some(line),
            _ => None,
        }
    }

    fn text(&self) -> bool {
        self.data_bits < 8
    }

    /// Bits on the wire per character.
    pub fn char_bits(&self) -> u32 {
        1 + self.data_bits as u32 + (self.parity != 0) as u32 + self.stop_bits.max(1) as u32
    }

    /// A pause in the middle of a telegram longer than this (ms) breaks it.
    fn gap_ms(&self) -> i64 {
        (20 * self.char_bits() as i64 * 1000 / self.baud.max(1) as i64).max(50)
    }

    fn check_len(&self) -> usize {
        if self.check == 2 { 2 } else { 1 }
    }

    /// Length of a whole telegram in bytes.
    pub fn telegram_len(&self) -> usize {
        let n = self.words as usize;
        if self.text() { 1 + 2 + 4 * n + 2 * self.check_len() + 2 } else { 2 + 2 * n + self.check_len() + 1 }
    }
}

pub(crate) fn checksum(kind: u8, bytes: &[u8]) -> u16 {
    match kind {
        1 => bytes.iter().fold(0u8, |a, b| a ^ b) as u16,
        2 => {
            let mut crc = 0xFFFFu16;
            for &b in bytes {
                crc ^= b as u16;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
                }
            }
            crc
        }
        _ => bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)) as u16,
    }
}

fn check_bytes(l: &Line, body: &[u8]) -> Vec<u8> {
    let c = checksum(l.check, body);
    if l.check == 2 { c.to_le_bytes().to_vec() } else { alloc::vec![c as u8] }
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

fn push_hex(out: &mut Vec<u8>, bytes: &[u8]) {
    for b in bytes {
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 15) as usize]);
    }
}

fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.chunks(2).map(|p| Some(digit(p[0])? << 4 | digit(p[1])?)).collect()
}

/// A telegram with these words.
pub fn encode(l: &Line, words: &[u16]) -> Vec<u8> {
    let mut body = alloc::vec![words.len() as u8];
    for w in words {
        body.extend_from_slice(&w.to_be_bytes());
    }
    let check = check_bytes(l, &body);
    let mut out = Vec::with_capacity(l.telegram_len());
    if l.text() {
        out.push(b':');
        push_hex(&mut out, &body);
        push_hex(&mut out, &check);
        out.extend_from_slice(b"\r\n");
    } else {
        out.push(STX);
        out.extend_from_slice(&body);
        out.extend_from_slice(&check);
        out.push(ETX);
    }
    out
}

/// The words of a whole telegram, if it is good and has the expected length.
pub fn decode(l: &Line, t: &[u8]) -> Option<Vec<u16>> {
    let raw = if l.text() {
        if t.first() != Some(&b':') || !t.ends_with(b"\r\n") {
            return None;
        }
        unhex(&t[1..t.len() - 2])?
    } else {
        if t.first() != Some(&STX) || t.last() != Some(&ETX) {
            return None;
        }
        t[1..t.len() - 1].to_vec()
    };
    let n = l.words as usize;
    if raw.len() != 1 + 2 * n + l.check_len() || raw[0] as usize != n {
        return None;
    }
    let (body, check) = raw.split_at(1 + 2 * n);
    if check != check_bytes(l, body).as_slice() {
        return None;
    }
    Some(body[1..].chunks(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect())
}

fn finish(m: &mut impl InstanceMem, at: u32, l: &Line, len: u32) {
    let t: Vec<u8> = (0..len).map(|i| m.get_u8(at + RX_BUF + i)).collect();
    m.set_i16(at + RX_LEN, 0);
    match decode(l, &t) {
        Some(words) => {
            if l.recv != NO_DB {
                for (i, w) in words.iter().enumerate() {
                    m.set_i16(l.recv / 8 + 2 * i as u32, *w as i16);
                }
            }
            m.set_i32(at + RX_GOOD, m.get_i32(at + RX_GOOD).wrapping_add(1));
            m.set_bool(at + LAST_OK, true);
        }
        None => bad(m, at),
    }
}

fn bad(m: &mut impl InstanceMem, at: u32) {
    m.set_i16(at + RX_LEN, 0);
    m.set_i32(at + RX_BAD, m.get_i32(at + RX_BAD).wrapping_add(1));
    m.set_bool(at + LAST_OK, false);
}

/// Takes bytes received on the channel (and whether the line reported a parity or
/// framing error). Call it every cycle, also with nothing, so a telegram cut off in
/// the middle counts as bad.
pub fn receive(m: &mut impl InstanceMem, p: &IoPoint, bytes: &[u8], line_error: bool, now: i64) {
    let Some(l) = Line::of(p) else { return };
    let at = p.addr / 8;
    let mut len = m.get_i16(at + RX_LEN).clamp(0, RX_CAP as i16) as u32;
    if !m.get_bool(at) {
        m.set_i16(at + RX_LEN, 0);
        return;
    }
    if line_error || (len > 0 && now - m.get_i64(at + RX_TIME) > l.gap_ms()) {
        if len > 0 || line_error {
            bad(m, at);
        }
        len = 0;
    }
    let start = if l.text() { b':' } else { STX };
    let whole = l.telegram_len() as u32;
    for &b in bytes {
        if len == 0 {
            // Anything between telegrams is ignored.
            if b == start {
                m.set_u8(at + RX_BUF, b);
                len = 1;
            }
            continue;
        }
        if l.text() && b == b':' {
            // A new telegram starts before this one ended.
            bad(m, at);
            m.set_u8(at + RX_BUF, b);
            len = 1;
            continue;
        }
        m.set_u8(at + RX_BUF + len, b);
        len += 1;
        // The word count comes early in a binary telegram: a wrong one ends it now.
        if !l.text() && len == 2 && b != l.words {
            bad(m, at);
            len = 0;
            continue;
        }
        let end = if l.text() { b == b'\n' } else { len == whole };
        if end || len >= RX_CAP {
            finish(m, at, &l, len);
            len = 0;
        }
    }
    m.set_i16(at + RX_LEN, len as i16);
    if !bytes.is_empty() {
        m.set_i64(at + RX_TIME, now);
    }
}

/// The telegram to send, when the program asked for one.
pub fn telegram(m: &impl InstanceMem, p: &IoPoint) -> Option<Vec<u8>> {
    let l = Line::of(p)?;
    let at = p.addr / 8;
    if !m.get_bool(at) || !m.get_bool(at + PENDING) {
        return None;
    }
    let words: Vec<u16> =
        (0..l.words as u32).map(|i| if l.send == NO_DB { 0 } else { m.get_i16(l.send / 8 + 2 * i) as u16 }).collect();
    Some(encode(&l, &words))
}

/// The telegram from [`telegram`] went out.
pub fn sent(m: &mut impl InstanceMem, p: &IoPoint) {
    let at = p.addr / 8;
    m.set_bool(at + PENDING, false);
    m.set_i32(at + TX_SENT, m.get_i32(at + TX_SENT).wrapping_add(1));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(data_bits: u8, check: u8, words: u8) -> Line {
        Line { baud: 9600, data_bits, parity: 0, stop_bits: 1, words, check, send: NO_DB, recv: NO_DB }
    }

    #[test]
    fn binary_telegram() {
        let l = line(8, 0, 2);
        let t = encode(&l, &[0x1234, 0xABCD]);
        // 2 + 0x12 + 0x34 + 0xAB + 0xCD = 0x1C0 → 0xC0
        assert_eq!(t, [STX, 2, 0x12, 0x34, 0xAB, 0xCD, 0xC0, ETX]);
        assert_eq!(t.len(), l.telegram_len());
        assert_eq!(decode(&l, &t), Some(alloc::vec![0x1234, 0xABCD]));
        let mut broken = t.clone();
        broken[3] ^= 1;
        assert_eq!(decode(&l, &broken), None);
    }

    #[test]
    fn text_telegram_and_checksums() {
        let l = line(7, 1, 1);
        let t = encode(&l, &[0x00FF]);
        assert_eq!(t, b":0100FFFE\r\n");
        assert_eq!(decode(&l, &t), Some(alloc::vec![0x00FF]));
        assert_eq!(decode(&l, b":0100fffe\r\n"), Some(alloc::vec![0x00FF]));
        // CRC-16/Modbus of 01 03 00 00 00 01 is 0x0A84, sent 84 0A.
        assert_eq!(checksum(2, &[1, 3, 0, 0, 0, 1]), 0x0A84);
        let l = line(8, 2, 1);
        let t = encode(&l, &[7]);
        assert_eq!(t.len(), l.telegram_len());
        assert_eq!(decode(&l, &t), Some(alloc::vec![7]));
        assert_eq!(decode(&line(8, 0, 1), &t), None);
    }
}
