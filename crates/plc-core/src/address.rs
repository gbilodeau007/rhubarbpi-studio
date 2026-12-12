//! Absolute PLC addresses: `%I0.0`, `%QW64`, `%MD10`, ...

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Area {
    /// Process image of inputs.
    I,
    /// Process image of outputs.
    Q,
    /// Bit memory.
    M,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Width {
    Bit(u8),
    Byte,
    Word,
    DWord,
    LWord,
}

impl Width {
    pub fn bits(self) -> u32 {
        match self {
            Width::Bit(_) => 1,
            Width::Byte => 8,
            Width::Word => 16,
            Width::DWord => 32,
            Width::LWord => 64,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Address {
    pub area: Area,
    pub byte: u32,
    pub width: Width,
}

impl Address {
    pub fn bit(area: Area, byte: u32, bit: u8) -> Self {
        Address { area, byte, width: Width::Bit(bit) }
    }

    pub fn word(area: Area, byte: u32) -> Self {
        Address { area, byte, width: Width::Word }
    }

    /// The byte range this address covers, for overlap checks.
    pub fn byte_range(&self) -> std::ops::Range<u32> {
        let len = match self.width {
            Width::Bit(_) | Width::Byte => 1,
            Width::Word => 2,
            Width::DWord => 4,
            Width::LWord => 8,
        };
        self.byte..self.byte + len
    }

    /// True if the two addresses share any bit.
    pub fn overlaps(&self, other: &Address) -> bool {
        if self.area != other.area {
            return false;
        }
        match (self.width, other.width) {
            (Width::Bit(a), Width::Bit(b)) => self.byte == other.byte && a == b,
            _ => {
                let (r1, r2) = (self.byte_range(), other.byte_range());
                r1.start < r2.end && r2.start < r1.end
            }
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let area = match self.area {
            Area::I => "I",
            Area::Q => "Q",
            Area::M => "M",
        };
        match self.width {
            Width::Bit(b) => write!(f, "%{area}{}.{b}", self.byte),
            Width::Byte => write!(f, "%{area}B{}", self.byte),
            Width::Word => write!(f, "%{area}W{}", self.byte),
            Width::DWord => write!(f, "%{area}D{}", self.byte),
            Width::LWord => write!(f, "%{area}L{}", self.byte),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("'{0}' is not a valid address (examples: %I0.0, %QW64, %MD10)")]
pub struct AddressParseError(pub String);

impl FromStr for Address {
    type Err = AddressParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || AddressParseError(s.to_string());
        let t = s.trim();
        let t = t.strip_prefix('%').unwrap_or(t).to_ascii_uppercase();
        let mut chars = t.chars();
        let area = match chars.next() {
            Some('I') | Some('E') => Area::I,
            Some('Q') | Some('A') => Area::Q,
            Some('M') => Area::M,
            _ => return Err(err()),
        };
        let rest = chars.as_str();
        let (width, num) = match rest.chars().next() {
            Some('X') => (None, &rest[1..]),
            Some('B') => (Some(Width::Byte), &rest[1..]),
            Some('W') => (Some(Width::Word), &rest[1..]),
            Some('D') => (Some(Width::DWord), &rest[1..]),
            Some('L') => (Some(Width::LWord), &rest[1..]),
            Some(c) if c.is_ascii_digit() => (None, rest),
            _ => return Err(err()),
        };
        match width {
            Some(w) => {
                let byte: u32 = num.parse().map_err(|_| err())?;
                Ok(Address { area, byte, width: w })
            }
            None => {
                let (byte, bit) = num.split_once('.').ok_or_else(err)?;
                let byte: u32 = byte.parse().map_err(|_| err())?;
                let bit: u8 = bit.parse().map_err(|_| err())?;
                if bit > 7 {
                    return Err(err());
                }
                Ok(Address::bit(area, byte, bit))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display() {
        for s in ["%I0.0", "%Q1.7", "%M10.3", "%IW64", "%QW66", "%MB2", "%MD10", "%ML0"] {
            assert_eq!(s.parse::<Address>().unwrap().to_string(), s);
        }
        assert_eq!("i0.1".parse::<Address>().unwrap().to_string(), "%I0.1");
        assert_eq!("%IX2.3".parse::<Address>().unwrap().to_string(), "%I2.3");
    }

    #[test]
    fn rejects_bad() {
        for s in ["", "%", "%I0", "%I0.8", "%Z0.0", "%IW", "%MW1.2", "%I-1.0"] {
            assert!(s.parse::<Address>().is_err(), "{s}");
        }
    }

    #[test]
    fn overlaps() {
        let a = |s: &str| s.parse::<Address>().unwrap();
        assert!(a("%MW0").overlaps(&a("%M1.3")));
        assert!(a("%MD0").overlaps(&a("%MW2")));
        assert!(!a("%MW0").overlaps(&a("%MW2")));
        assert!(!a("%M0.0").overlaps(&a("%M0.1")));
        assert!(!a("%I0.0").overlaps(&a("%Q0.0")));
    }
}
