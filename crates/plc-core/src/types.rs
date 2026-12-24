//! PLC data types (IEC 61131-3 elementary types, arrays, UDT and FB references).
//!
//! Types are written and stored as text, e.g. `Int`, `Array[0..9] of Real`,
//! `"Motor_UDT"` (a PLC data type) or `"Conveyor_FB"` (multi-instance of an FB).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Elementary {
    Bool,
    Byte,
    Word,
    DWord,
    LWord,
    SInt,
    Int,
    DInt,
    LInt,
    USInt,
    UInt,
    UDInt,
    ULInt,
    Real,
    LReal,
    Time,
    /// Days since 1990-01-01, as TIA Portal's Date (16 bits).
    Date,
    /// Milliseconds since midnight, as TIA Portal's Time_Of_Day (TOD, 32 bits).
    Tod,
    Char,
    String,
    /// Where a block of IO bytes starts, as TIA Portal's HW_IO: an input of an FC or FB that
    /// is given an address (a tag, `%IB4`, or `4`), not the value there. For the LADDR of
    /// COM_Read and COM_Write.
    HwIo,
}

impl Elementary {
    pub const ALL: [Elementary; 21] = [
        Elementary::Bool,
        Elementary::Byte,
        Elementary::Word,
        Elementary::DWord,
        Elementary::LWord,
        Elementary::SInt,
        Elementary::Int,
        Elementary::DInt,
        Elementary::LInt,
        Elementary::USInt,
        Elementary::UInt,
        Elementary::UDInt,
        Elementary::ULInt,
        Elementary::Real,
        Elementary::LReal,
        Elementary::Time,
        Elementary::Date,
        Elementary::Tod,
        Elementary::Char,
        Elementary::String,
        Elementary::HwIo,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Elementary::Bool => "Bool",
            Elementary::Byte => "Byte",
            Elementary::Word => "Word",
            Elementary::DWord => "DWord",
            Elementary::LWord => "LWord",
            Elementary::SInt => "SInt",
            Elementary::Int => "Int",
            Elementary::DInt => "DInt",
            Elementary::LInt => "LInt",
            Elementary::USInt => "USInt",
            Elementary::UInt => "UInt",
            Elementary::UDInt => "UDInt",
            Elementary::ULInt => "ULInt",
            Elementary::Real => "Real",
            Elementary::LReal => "LReal",
            Elementary::Time => "Time",
            Elementary::Date => "Date",
            Elementary::Tod => "Time_Of_Day",
            Elementary::Char => "Char",
            Elementary::String => "String",
            Elementary::HwIo => "HW_IO",
        }
    }

    /// Size in bits, as used for address-width checks. `String` is the default 254-char string.
    pub fn bits(self) -> u32 {
        match self {
            Elementary::Bool => 1,
            Elementary::Byte | Elementary::SInt | Elementary::USInt | Elementary::Char => 8,
            Elementary::Word | Elementary::Int | Elementary::UInt | Elementary::Date | Elementary::HwIo => 16,
            Elementary::DWord | Elementary::DInt | Elementary::UDInt | Elementary::Real | Elementary::Time | Elementary::Tod => 32,
            Elementary::LWord | Elementary::LInt | Elementary::ULInt | Elementary::LReal => 64,
            Elementary::String => 256 * 8,
        }
    }

    pub fn default_value(self) -> &'static str {
        match self {
            Elementary::Bool => "FALSE",
            Elementary::Real | Elementary::LReal => "0.0",
            Elementary::Time => "T#0ms",
            Elementary::Date => "D#1990-01-01",
            Elementary::Tod => "TOD#00:00:00",
            Elementary::Char => "' '",
            Elementary::String => "''",
            _ => "0",
        }
    }

    /// The type called `s` (any case); `TOD` is short for Time_Of_Day.
    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("TOD") {
            return Some(Elementary::Tod);
        }
        Elementary::ALL.into_iter().find(|e| e.name().eq_ignore_ascii_case(s))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DataType {
    Elementary(Elementary),
    Array { lo: i64, hi: i64, elem: Box<DataType> },
    /// A user-defined type or a function block, referenced by name. Which of the two it is
    /// gets resolved against the project.
    Named(String),
}

impl DataType {
    pub const BOOL: DataType = DataType::Elementary(Elementary::Bool);
    pub const INT: DataType = DataType::Elementary(Elementary::Int);

    pub fn default_value(&self) -> String {
        match self {
            DataType::Elementary(e) => e.default_value().to_string(),
            _ => String::new(),
        }
    }
}

impl fmt::Display for DataType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataType::Elementary(e) => f.write_str(e.name()),
            DataType::Array { lo, hi, elem } => write!(f, "Array[{lo}..{hi}] of {elem}"),
            DataType::Named(n) => write!(f, "\"{n}\""),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TypeParseError {
    #[error("empty data type")]
    Empty,
    #[error("unknown data type '{0}'")]
    Unknown(String),
    #[error("malformed array type '{0}' (expected Array[lo..hi] of Type)")]
    BadArray(String),
    #[error("array bounds {0}..{1} are reversed")]
    ReversedBounds(i64, i64),
}

impl FromStr for DataType {
    type Err = TypeParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.is_empty() {
            return Err(TypeParseError::Empty);
        }
        if let Some(e) = Elementary::parse(s) {
            return Ok(DataType::Elementary(e));
        }
        if s.len() >= 5 && s[..5].eq_ignore_ascii_case("array") {
            let bad = || TypeParseError::BadArray(s.to_string());
            let rest = s[5..].trim_start();
            let rest = rest.strip_prefix('[').ok_or_else(bad)?;
            let close = rest.find(']').ok_or_else(bad)?;
            let (bounds, tail) = (&rest[..close], rest[close + 1..].trim_start());
            let (lo, hi) = bounds.split_once("..").ok_or_else(bad)?;
            let lo: i64 = lo.trim().parse().map_err(|_| bad())?;
            let hi: i64 = hi.trim().parse().map_err(|_| bad())?;
            if lo > hi {
                return Err(TypeParseError::ReversedBounds(lo, hi));
            }
            if tail.len() < 3 || !tail[..2].eq_ignore_ascii_case("of") || !tail.as_bytes()[2].is_ascii_whitespace() {
                return Err(bad());
            }
            let elem: DataType = tail[2..].parse()?;
            return Ok(DataType::Array { lo, hi, elem: Box::new(elem) });
        }
        let name = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(s);
        if is_identifier(name) {
            Ok(DataType::Named(name.to_string()))
        } else {
            Err(TypeParseError::Unknown(s.to_string()))
        }
    }
}

/// True for an IEC identifier: a letter or underscore, then letters, digits or underscores.
pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Serialize for DataType {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for DataType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_elementary_case_insensitive() {
        assert_eq!("bool".parse::<DataType>().unwrap(), DataType::BOOL);
        assert_eq!("DINT".parse::<DataType>().unwrap(), DataType::Elementary(Elementary::DInt));
    }

    #[test]
    fn parses_nested_arrays_and_roundtrips() {
        let t: DataType = "Array[0..3] of Array[1..2] of \"Motor\"".parse().unwrap();
        assert_eq!(t.to_string(), "Array[0..3] of Array[1..2] of \"Motor\"");
        assert_eq!(t.to_string().parse::<DataType>().unwrap(), t);
    }

    #[test]
    fn named_types_with_or_without_quotes() {
        assert_eq!("Motor_UDT".parse::<DataType>().unwrap(), DataType::Named("Motor_UDT".into()));
        assert_eq!("\"Motor_UDT\"".parse::<DataType>().unwrap(), DataType::Named("Motor_UDT".into()));
    }

    #[test]
    fn date_and_time_of_day() {
        assert_eq!("Date".parse::<DataType>().unwrap(), DataType::Elementary(Elementary::Date));
        assert_eq!("TOD".parse::<DataType>().unwrap().to_string(), "Time_Of_Day");
        assert_eq!("time_of_day".parse::<DataType>().unwrap(), DataType::Elementary(Elementary::Tod));
    }

    #[test]
    fn rejects_bad_types() {
        assert!("".parse::<DataType>().is_err());
        assert!("Array[5..1] of Int".parse::<DataType>().is_err());
        assert!("Array[0..1] Int".parse::<DataType>().is_err());
        assert!("1abc".parse::<DataType>().is_err());
    }
}
