//! How Modbus registers are shown and written: 16-bit views, and 32/64-bit values
//! spread over several registers in one of the four usual byte orders.

use serde::{Deserialize, Serialize};

/// How a register (or a group of registers) is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Format {
    #[default]
    Unsigned,
    Signed,
    Hex,
    Binary,
    Ascii,
    U32,
    I32,
    F32,
    U64,
    I64,
    F64,
}

impl Format {
    pub const ALL: [Format; 11] = [
        Format::Unsigned,
        Format::Signed,
        Format::Hex,
        Format::Binary,
        Format::Ascii,
        Format::I32,
        Format::U32,
        Format::F32,
        Format::I64,
        Format::U64,
        Format::F64,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::Unsigned => "UInt16 (Word)",
            Format::Signed => "Int16 (Int)",
            Format::Hex => "Hex",
            Format::Binary => "Binary",
            Format::Ascii => "ASCII (2 chars)",
            Format::U32 => "UInt32 (DWord)",
            Format::I32 => "Int32 (DInt)",
            Format::F32 => "Float32 (Real)",
            Format::U64 => "UInt64",
            Format::I64 => "Int64 (LInt)",
            Format::F64 => "Float64 (LReal)",
        }
    }

    /// Registers per value.
    pub fn width(self) -> usize {
        match self {
            Format::U32 | Format::I32 | Format::F32 => 2,
            Format::U64 | Format::I64 | Format::F64 => 4,
            _ => 1,
        }
    }
}

/// Byte order of a value in registers, named by where the bytes of the
/// big-endian value A B C D end up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Order {
    /// High word first, high byte first: Modbus' own order (Siemens, RhubarbPi).
    #[default]
    Abcd,
    /// Low word first ("word swap"): many meters and drives.
    Cdab,
    /// High word first, bytes of each register swapped.
    Badc,
    /// Low word first, bytes swapped: the value as a little-endian PC keeps it.
    Dcba,
}

impl Order {
    pub const ALL: [Order; 4] = [Order::Abcd, Order::Cdab, Order::Badc, Order::Dcba];

    pub fn label(self) -> &'static str {
        match self {
            Order::Abcd => "ABCD (big-endian)",
            Order::Cdab => "CDAB (word swap)",
            Order::Badc => "BADC (byte swap)",
            Order::Dcba => "DCBA (little-endian)",
        }
    }

    fn word_swap(self) -> bool {
        matches!(self, Order::Cdab | Order::Dcba)
    }

    fn byte_swap(self) -> bool {
        matches!(self, Order::Badc | Order::Dcba)
    }
}

/// The big-endian bytes of the value in `regs` (registers in the order read).
fn value_bytes(regs: &[u16], order: Order) -> Vec<u8> {
    let mut words: Vec<u16> = regs.to_vec();
    if order.word_swap() {
        words.reverse();
    }
    words
        .iter()
        .flat_map(|w| {
            let w = if order.byte_swap() { w.swap_bytes() } else { *w };
            w.to_be_bytes()
        })
        .collect()
}

/// Registers, in the order written, for the big-endian bytes of a value.
fn value_regs(bytes: &[u8], order: Order) -> Vec<u16> {
    let mut words: Vec<u16> = bytes
        .chunks(2)
        .map(|c| {
            let w = u16::from_be_bytes([c[0], c[1]]);
            if order.byte_swap() { w.swap_bytes() } else { w }
        })
        .collect();
    if order.word_swap() {
        words.reverse();
    }
    words
}

/// Shows the value starting at `regs[0]`; `regs` holds at least `format.width()`
/// registers.
pub fn show(regs: &[u16], format: Format, order: Order) -> String {
    let w = format.width();
    if regs.len() < w {
        return "—".into();
    }
    let b = value_bytes(&regs[..w], order);
    let n = b.iter().fold(0u64, |acc, x| acc << 8 | *x as u64);
    match format {
        Format::Unsigned => format!("{n}"),
        Format::Signed => format!("{}", n as u16 as i16),
        Format::Hex => format!("16#{n:04X}"),
        Format::Binary => {
            let s = format!("{n:016b}");
            format!("{}_{}_{}_{}", &s[0..4], &s[4..8], &s[8..12], &s[12..16])
        }
        Format::Ascii => b.iter().map(|c| if (0x20..0x7F).contains(c) { *c as char } else { '·' }).collect(),
        Format::U32 => format!("{}", n as u32),
        Format::I32 => format!("{}", n as u32 as i32),
        Format::F32 => short_float(f32::from_bits(n as u32) as f64, f32::from_bits(n as u32).to_string()),
        Format::U64 => format!("{n}"),
        Format::I64 => format!("{}", n as i64),
        Format::F64 => short_float(f64::from_bits(n), f64::from_bits(n).to_string()),
    }
}

fn short_float(x: f64, text: String) -> String {
    if x.is_finite() && (x == 0.0 || (1e-6..1e15).contains(&x.abs())) {
        text
    } else {
        format!("{x:e}")
    }
}

/// An integer written as decimal, 16#hex, 0x hex, 2#binary or 0b binary.
pub fn parse_int(text: &str) -> Result<i128, String> {
    let t = text.trim().replace('_', "");
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r.to_string()),
        None => (false, t),
    };
    let lower = t.to_ascii_lowercase();
    let n = if let Some(h) = lower.strip_prefix("16#").or_else(|| lower.strip_prefix("0x")) {
        i128::from_str_radix(h, 16)
    } else if let Some(b) = lower.strip_prefix("2#").or_else(|| lower.strip_prefix("0b")) {
        i128::from_str_radix(b, 2)
    } else {
        lower.parse()
    }
    .map_err(|_| format!("'{}' is not a number", text.trim()))?;
    Ok(if neg { -n } else { n })
}

fn ranged(n: i128, lo: i128, hi: i128, what: &str) -> Result<u64, String> {
    if (lo..=hi).contains(&n) { Ok(n as u64) } else { Err(format!("{n} does not fit in {what} ({lo} to {hi})")) }
}

/// The registers to write for `text` shown as `format`.
pub fn encode(text: &str, format: Format, order: Order) -> Result<Vec<u16>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("no value".into());
    }
    let bits: u64 = match format {
        Format::Ascii => {
            let mut bytes: Vec<u8> = t.bytes().collect();
            if !t.is_ascii() {
                return Err("only ASCII characters".into());
            }
            if bytes.len() % 2 == 1 {
                bytes.push(0);
            }
            return Ok(bytes
                .chunks(2)
                .map(|c| {
                    let w = u16::from_be_bytes([c[0], c[1]]);
                    if order.byte_swap() { w.swap_bytes() } else { w }
                })
                .collect());
        }
        Format::Unsigned | Format::Hex | Format::Binary => ranged(parse_int(t)?, 0, 0xFFFF, "16 bits")?,
        Format::Signed => ranged(parse_int(t)?, i16::MIN as i128, i16::MAX as i128, "an Int16")? & 0xFFFF,
        Format::U32 => ranged(parse_int(t)?, 0, u32::MAX as i128, "a UInt32")?,
        Format::I32 => ranged(parse_int(t)?, i32::MIN as i128, i32::MAX as i128, "an Int32")? & 0xFFFF_FFFF,
        Format::U64 => ranged(parse_int(t)?, 0, u64::MAX as i128, "a UInt64")?,
        Format::I64 => ranged(parse_int(t)?, i64::MIN as i128, i64::MAX as i128, "an Int64")?,
        Format::F32 => (parse_float(t)? as f32).to_bits() as u64,
        Format::F64 => parse_float(t)?.to_bits(),
    };
    let width = format.width();
    let bytes = bits.to_be_bytes();
    let bytes = &bytes[8 - 2 * width..];
    if width == 1 {
        let w = u16::from_be_bytes([bytes[0], bytes[1]]);
        return Ok(vec![if order.byte_swap() { w.swap_bytes() } else { w }]);
    }
    Ok(value_regs(bytes, order))
}

fn parse_float(t: &str) -> Result<f64, String> {
    t.replace(',', ".").parse::<f64>().map_err(|_| format!("'{t}' is not a number"))
}

/// Coil values typed as "1 0 1", "1,0,1", "TRUE FALSE" or "101".
pub fn parse_bits(text: &str) -> Result<Vec<bool>, String> {
    let t = text.trim();
    let words: Vec<&str> = t.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|w| !w.is_empty()).collect();
    let words: Vec<String> = if words.len() == 1 && words[0].chars().all(|c| c == '0' || c == '1') {
        words[0].chars().map(|c| c.to_string()).collect()
    } else {
        words.iter().map(|w| w.to_string()).collect()
    };
    if words.is_empty() {
        return Err("no value".into());
    }
    words
        .iter()
        .map(|w| match w.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" => Ok(true),
            "0" | "false" | "off" => Ok(false),
            _ => Err(format!("'{w}' is not 0/1 or TRUE/FALSE")),
        })
        .collect()
}

/// Several values for a multi-register write: separated by spaces, commas or ';'.
pub fn encode_list(text: &str, format: Format, order: Order) -> Result<Vec<u16>, String> {
    if format == Format::Ascii {
        return encode(text, format, order);
    }
    let mut regs = Vec::new();
    for v in text.split(|c: char| c == ';' || c.is_whitespace() || (c == ',' && !matches!(format, Format::F32 | Format::F64))).filter(|w| !w.is_empty()) {
        regs.extend(encode(v, format, order)?);
    }
    if regs.is_empty() {
        return Err("no value".into());
    }
    Ok(regs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_in_all_orders() {
        // 12.5 = 16#41480000
        assert_eq!(show(&[0x4148, 0x0000], Format::F32, Order::Abcd), "12.5");
        assert_eq!(show(&[0x0000, 0x4148], Format::F32, Order::Cdab), "12.5");
        assert_eq!(show(&[0x4841, 0x0000], Format::F32, Order::Badc), "12.5");
        assert_eq!(show(&[0x0000, 0x4841], Format::F32, Order::Dcba), "12.5");
        for o in Order::ALL {
            let regs = encode("12.5", Format::F32, o).unwrap();
            assert_eq!(show(&regs, Format::F32, o), "12.5", "{o:?}");
            assert_eq!(encode("-1234567", Format::I32, o).map(|r| show(&r, Format::I32, o)), Ok("-1234567".into()));
            assert_eq!(encode("-3.25", Format::F64, o).map(|r| show(&r, Format::F64, o)), Ok("-3.25".into()));
            assert_eq!(encode("16#0102030405060708", Format::U64, o).map(|r| show(&r, Format::Hex, Order::Abcd).len()), Ok(7));
        }
        assert_eq!(encode("12.5", Format::F32, Order::Cdab).unwrap(), vec![0x0000, 0x4148]);
        assert_eq!(encode("16#01020304", Format::U32, Order::Badc).unwrap(), vec![0x0201, 0x0403]);
    }

    #[test]
    fn sixteen_bits() {
        assert_eq!(show(&[0xFFFE], Format::Signed, Order::Abcd), "-2");
        assert_eq!(show(&[0xFFFE], Format::Unsigned, Order::Abcd), "65534");
        assert_eq!(show(&[0x00FF], Format::Hex, Order::Abcd), "16#00FF");
        assert_eq!(show(&[0x00FF], Format::Hex, Order::Badc), "16#FF00");
        assert_eq!(show(&[0x8001], Format::Binary, Order::Abcd), "1000_0000_0000_0001");
        assert_eq!(show(&[0x4142], Format::Ascii, Order::Abcd), "AB");
        assert_eq!(encode("-2", Format::Signed, Order::Abcd), Ok(vec![0xFFFE]));
        assert_eq!(encode("0x1234", Format::Unsigned, Order::Badc), Ok(vec![0x3412]));
        assert_eq!(encode("2#1010", Format::Binary, Order::Abcd), Ok(vec![10]));
        assert!(encode("70000", Format::Unsigned, Order::Abcd).is_err());
        assert!(encode("40000", Format::Signed, Order::Abcd).is_err());
        assert_eq!(encode("ABC", Format::Ascii, Order::Abcd), Ok(vec![0x4142, 0x4300]));
        assert_eq!(show(&[0x4148], Format::F32, Order::Abcd), "—");
    }

    #[test]
    fn lists_and_bits() {
        assert_eq!(encode_list("1, 2 3;4", Format::Unsigned, Order::Abcd), Ok(vec![1, 2, 3, 4]));
        assert_eq!(encode_list("1.5 2", Format::F32, Order::Abcd).unwrap().len(), 4);
        assert_eq!(parse_bits("1 0 1"), Ok(vec![true, false, true]));
        assert_eq!(parse_bits("101"), Ok(vec![true, false, true]));
        assert_eq!(parse_bits("TRUE,false"), Ok(vec![true, false]));
        assert!(parse_bits("2").is_err());
        assert_eq!(parse_int("16#FF"), Ok(255));
        assert_eq!(parse_int("-0x10"), Ok(-16));
    }
}
