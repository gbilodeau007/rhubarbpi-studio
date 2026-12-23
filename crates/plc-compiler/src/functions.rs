//! The standard functions of ST and their input parameters, in positional order.
//!
//! The code generator matches call arguments against this list, and the IDE's help is
//! made from it, so the two can't disagree.

/// A standard function, called by name without an instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StdFunction {
    pub name: &'static str,
    pub params: &'static [&'static str],
    /// `false`: the name is reserved, but calling it is a compile error for now.
    pub supported: bool,
}

const fn f(name: &'static str, params: &'static [&'static str]) -> StdFunction {
    StdFunction { name, params, supported: true }
}

const fn reserved(name: &'static str) -> StdFunction {
    StdFunction { name, params: &[], supported: false }
}

/// Every standard function but the `X_TO_Y` conversions (see [`conversion`]).
pub const STD_FUNCTIONS: &[StdFunction] = &[
    f("ABS", &["IN"]),
    f("SQRT", &["IN"]),
    f("LN", &["IN"]),
    f("LOG", &["IN"]),
    f("EXP", &["IN"]),
    f("EXPT", &["IN1", "IN2"]),
    f("SIN", &["IN"]),
    f("COS", &["IN"]),
    f("TAN", &["IN"]),
    f("ASIN", &["IN"]),
    f("ACOS", &["IN"]),
    f("ATAN", &["IN"]),
    f("MIN", &["IN1", "IN2"]),
    f("MAX", &["IN1", "IN2"]),
    f("LIMIT", &["MN", "IN", "MX"]),
    f("SEL", &["G", "IN0", "IN1"]),
    f("NORM_X", &["MIN", "VALUE", "MAX"]),
    f("SCALE_X", &["MIN", "VALUE", "MAX"]),
    f("TRUNC", &["IN"]),
    f("ROUND", &["IN"]),
    f("SHL", &["IN", "N"]),
    f("SHR", &["IN", "N"]),
    f("ROL", &["IN", "N"]),
    f("ROR", &["IN", "N"]),
    f("SWAP", &["IN"]),
    f("SET_CLOCK", &["DATE", "TOD"]),
    f("COM_READ", &["LADDR", "LEN", "RECORD"]),
    f("COM_WRITE", &["LADDR", "LEN", "RECORD"]),
    reserved("MUX"),
    reserved("LEN"),
    reserved("CONCAT"),
    reserved("LEFT"),
    reserved("RIGHT"),
    reserved("MID"),
];

/// The standard function called `name` (any case).
pub fn std_function(name: &str) -> Option<&'static StdFunction> {
    STD_FUNCTIONS.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

/// The types of a conversion function such as `INT_TO_REAL` (any case).
pub fn conversion(name: &str) -> Option<(plc_core::types::Elementary, plc_core::types::Elementary)> {
    use plc_core::types::Elementary;
    let u = name.to_ascii_uppercase();
    let (a, b) = u.split_once("_TO_")?;
    Some((Elementary::parse(a)?, Elementary::parse(b)?))
}
