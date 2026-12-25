//! Resolved types and memory layouts.

use plc_core::types::Elementary as E;
use plc_core::Section;
use plc_vm::{StdFb, Ty};

#[derive(Debug, Clone, PartialEq)]
pub enum CType {
    Elem(E),
    /// An integer literal not yet tied to a type; adopts the other operand's type.
    AnyInt,
    /// A real literal.
    AnyReal,
    Array { lo: i32, hi: i32, elem: Box<CType> },
    /// A structure: a UDT, a global DB, or an FB's instance data, by layout id.
    Struct(usize),
    Fb(FbKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FbKind {
    /// A project FB, by layout id.
    User(usize),
    Std(StdFb),
}

/// The type programs see for a field of a standard FB.
pub fn std_field_type(fb: plc_vm::StdFb, ty: Ty) -> CType {
    use plc_vm::StdFb;
    match ty {
        Ty::Bool => CType::BOOL,
        Ty::I32 if matches!(fb, StdFb::Ton | StdFb::Tof | StdFb::Tp) => CType::TIME,
        Ty::I32 => CType::DINT,
        Ty::U32 => CType::Elem(E::DWord),
        Ty::F32 => CType::REAL,
        _ => CType::INT,
    }
}

impl CType {
    pub const BOOL: CType = CType::Elem(E::Bool);
    pub const INT: CType = CType::Elem(E::Int);
    pub const DINT: CType = CType::Elem(E::DInt);
    pub const REAL: CType = CType::Elem(E::Real);
    pub const TIME: CType = CType::Elem(E::Time);

    /// The VM type used to load and store a value of this type.
    pub fn vm_ty(&self) -> Option<Ty> {
        Some(match self {
            CType::Elem(e) => match e {
                E::Bool => Ty::Bool,
                E::Byte | E::USInt | E::Char => Ty::U8,
                E::SInt => Ty::I8,
                E::Word | E::UInt | E::Date | E::HwIo => Ty::U16,
                E::Int => Ty::I16,
                E::DWord | E::UDInt | E::Tod => Ty::U32,
                E::DInt | E::Time => Ty::I32,
                E::LWord | E::ULInt => Ty::U64,
                E::LInt => Ty::I64,
                E::Real => Ty::F32,
                E::LReal => Ty::F64,
                E::String => return None,
            },
            CType::AnyInt => Ty::I64,
            CType::AnyReal => Ty::F64,
            _ => return None,
        })
    }

    pub fn is_bool(&self) -> bool {
        *self == CType::BOOL
    }

    pub fn is_real(&self) -> bool {
        matches!(self, CType::Elem(E::Real | E::LReal) | CType::AnyReal)
    }

    pub fn is_time(&self) -> bool {
        *self == CType::TIME
    }

    /// Date or Time_Of_Day: compared and moved, converted with X_TO_Y, no arithmetic.
    pub fn is_date_or_tod(&self) -> bool {
        matches!(self, CType::Elem(E::Date | E::Tod))
    }

    /// Integer types, bit strings included (Byte, Word...), Time, Date and TOD excluded.
    pub fn is_int(&self) -> bool {
        match self {
            CType::AnyInt => true,
            CType::Elem(e) => !matches!(e, E::Bool | E::Real | E::LReal | E::Time | E::Date | E::Tod | E::String | E::HwIo),
            _ => false,
        }
    }

    pub fn is_numeric(&self) -> bool {
        self.is_int() || self.is_real() || self.is_time()
    }

    pub fn is_unsigned64(&self) -> bool {
        matches!(self, CType::Elem(E::LWord | E::ULInt))
    }

    pub fn name(&self, layouts: &[Layout]) -> String {
        match self {
            CType::Elem(e) => e.name().to_string(),
            CType::AnyInt => "integer constant".into(),
            CType::AnyReal => "real constant".into(),
            CType::Array { lo, hi, elem } => format!("Array[{lo}..{hi}] of {}", elem.name(layouts)),
            CType::Struct(id) => format!("\"{}\"", layouts[*id].name),
            CType::Fb(FbKind::User(id)) => format!("\"{}\"", layouts[*id].name),
            CType::Fb(FbKind::Std(s)) => s.name().to_string(),
        }
    }
}

/// (size in bytes, alignment) of an elementary integer type.
pub fn int_info(e: E) -> (u32, bool) {
    match e {
        E::SInt => (1, true),
        E::Int => (2, true),
        E::DInt => (4, true),
        E::LInt => (8, true),
        E::Byte | E::USInt | E::Char => (1, false),
        E::Word | E::UInt | E::HwIo => (2, false),
        E::DWord | E::UDInt => (4, false),
        E::LWord | E::ULInt => (8, false),
        _ => (4, true),
    }
}

pub fn int_type(size: u32, signed: bool) -> E {
    match (size, signed) {
        (1, true) => E::SInt,
        (2, true) => E::Int,
        (4, true) => E::DInt,
        (_, true) => E::LInt,
        (1, false) => E::USInt,
        (2, false) => E::UInt,
        (4, false) => E::UDInt,
        (_, false) => E::ULInt,
    }
}

/// Range of values an integer type holds.
pub fn int_range(e: E) -> (i128, i128) {
    let (size, signed) = int_info(e);
    let bits = size * 8;
    if signed { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) } else { (0, (1i128 << bits) - 1) }
}

/// Checks an integer literal against type `e` and returns the value to store. Bit strings
/// (BYTE, WORD, DWORD, LWORD) also take negative values, stored as their two's complement:
/// -1 in a WORD is 16#FFFF.
pub fn fit_int(v: i128, e: E) -> Result<i128, String> {
    let (lo, hi) = int_range(e);
    let bit_string = matches!(e, E::Byte | E::Word | E::DWord | E::LWord);
    let lo = if bit_string { -(hi + 1) / 2 } else { lo };
    if v < lo || v > hi {
        Err(format!("{v} is outside the range of {} ({lo}..{hi})", e.name()))
    } else if v < 0 && bit_string {
        Ok(v + hi + 1)
    } else {
        Ok(v)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: CType,
    /// Byte offset in the structure.
    pub offset: u32,
    pub section: Option<Section>,
    pub retain: bool,
    pub initial: String,
    /// An FB InOut parameter: the field holds a pointer (bit address, U32).
    pub is_ptr: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    Udt,
    Db,
    Fb,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub name: String,
    pub kind: LayoutKind,
    pub fields: Vec<Field>,
    pub size: u32,
    pub align: u32,
}

impl Layout {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name.eq_ignore_ascii_case(name))
    }
}

/// Size and alignment of a type, given the computed layouts.
pub fn size_align(ty: &CType, layouts: &[Layout]) -> (u32, u32) {
    match ty {
        CType::Elem(E::Bool) => (1, 1),
        CType::Elem(_) | CType::AnyInt | CType::AnyReal => {
            let n = ty.vm_ty().map_or(8, |t| t.bytes());
            (n, n)
        }
        CType::Array { lo, hi, elem } => {
            let (s, a) = size_align(elem, layouts);
            let stride = plc_vm::layout::align_up(s, a);
            (stride * (hi - lo + 1) as u32, a)
        }
        CType::Struct(id) | CType::Fb(FbKind::User(id)) => (layouts[*id].size, layouts[*id].align),
        CType::Fb(FbKind::Std(s)) => (s.size(), 8),
    }
}

/// Element stride of an array type, in bytes.
pub fn stride(elem: &CType, layouts: &[Layout]) -> u32 {
    let (s, a) = size_align(elem, layouts);
    plc_vm::layout::align_up(s, a)
}
