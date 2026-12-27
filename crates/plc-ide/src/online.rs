//! Online access to a running program, the same for the simulator and a real
//! device: resolving operands, reading and formatting values, preparing writes.

use plc_compiler::codegen::{const_value, ConstVal};
use plc_compiler::ctypes::CType;
use plc_compiler::Compiled;
use plc_core::types::Elementary as E;
use plc_core::{BlockType, Id, Project};
use plc_vm::Ty;

/// A live value for display in the editors.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveValue {
    Bool(bool),
    Text(String),
}

/// What the editors can ask about the running program.
pub trait Online {
    /// Power flow after the ladder element at `path` in network `net` of a block.
    fn power(&self, block: Id, net: usize, path: &[usize]) -> Option<bool>;
    /// Current value of an operand as seen from a block.
    fn value(&self, block: Id, operand: &str) -> Option<LiveValue>;
    /// Value of a global operand for a watch table, formatted, or why there is none.
    fn watch(&self, operand: &str) -> Result<String, String>;
    /// Where the values come from, e.g. "simulation".
    fn source(&self) -> &str;
}

/// PLC memory, from the simulator's VM or a snapshot read from a device.
pub trait MemView {
    fn read(&self, ty: Ty, addr: u32) -> Result<u64, String>;
    fn trace(&self, slot: u32) -> Option<bool>;
    /// Instance (bit address) function `func` was last called with.
    fn instance(&self, func: u16) -> Option<u32>;
}

impl MemView for plc_vm::Vm {
    fn read(&self, ty: Ty, addr: u32) -> Result<u64, String> {
        plc_vm::Vm::read(self, ty, addr).map_err(|e| e.to_string())
    }
    fn trace(&self, slot: u32) -> Option<bool> {
        self.traces.get(slot as usize).map(|v| *v != 0)
    }
    fn instance(&self, func: u16) -> Option<u32> {
        self.last_instance.get(func as usize).copied()
    }
}

/// Device memory as last read: the static area (I, Q, M and DBs), the ladder
/// power-flow traces and the FB instances.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Image id of the program the snapshot belongs to.
    pub program: u32,
    pub mem: Vec<u8>,
    pub traces: Vec<u8>,
    pub instances: Vec<u32>,
}

impl MemView for Snapshot {
    fn read(&self, ty: Ty, addr: u32) -> Result<u64, String> {
        plc_vm::vm::read_value(&self.mem, ty, addr).map_err(|_| "not readable online (a temporary variable?)".to_string())
    }
    fn trace(&self, slot: u32) -> Option<bool> {
        self.traces.get(slot as usize).map(|v| *v != 0)
    }
    fn instance(&self, func: u16) -> Option<u32> {
        self.instances.get(func as usize).copied()
    }
}

/// A resolved operand: where it lives and how to read it.
#[derive(Debug, Clone)]
pub struct Point {
    pub addr: u32,
    pub ty: Ty,
    pub ctype: CType,
}

/// The program as compiled, its project, and its memory.
pub struct View<'a> {
    pub compiled: &'a Compiled,
    /// The project the program was compiled from.
    pub project: &'a Project,
    pub mem: &'a dyn MemView,
    pub label: &'a str,
}

impl View<'_> {
    /// Resolves an operand from a block's point of view: locals of an FB are read from
    /// the instance it was last called with.
    pub fn locate(&self, block: Option<Id>, operand: &str) -> Result<(u32, CType), String> {
        let local = block.and_then(|id| self.project.block(id)).filter(|b| b.block_type() == BlockType::Fb).and_then(|b| {
            let info = self.compiled.blocks.get(&b.name.to_ascii_lowercase())?;
            let inst = self.mem.instance(info.func)?;
            Some((b.name.as_str(), inst))
        });
        if operand.trim_start().starts_with('#') && local.is_none_or(|(_, inst)| inst == 0) {
            return Err(if block.is_some() { "only visible in function blocks, once called" } else { "#locals only work inside a block" }.into());
        }
        self.compiled.resolve(operand, local)
    }

    /// A global operand with a single value (for watch tables and trends).
    pub fn point(&self, operand: &str) -> Result<Point, String> {
        let (addr, ctype) = self.locate(None, operand)?;
        let ty = ctype.vm_ty().ok_or_else(|| format!("{} has no single value", ctype.name(&self.compiled.layouts)))?;
        Ok(Point { addr, ty, ctype })
    }

    pub fn read(&self, block: Option<Id>, operand: &str) -> Result<(CType, u64), String> {
        let (addr, ty) = self.locate(block, operand)?;
        let vt = ty.vm_ty().ok_or_else(|| format!("{} has no single value", ty.name(&self.compiled.layouts)))?;
        Ok((ty, self.mem.read(vt, addr)?))
    }

    /// Where and what to write for "modify": the operand and the value text.
    pub fn prepare_write(&self, operand: &str, text: &str) -> Result<(u32, Ty, u64), String> {
        let p = self.point(operand)?;
        Ok((p.addr, p.ty, encode(text, &p.ctype)?))
    }
}

impl Online for View<'_> {
    fn power(&self, block: Id, net: usize, path: &[usize]) -> Option<bool> {
        let slot = *self.compiled.debug.traces.get(&(block, net, path.to_vec()))?;
        self.mem.trace(slot)
    }

    fn value(&self, block: Id, operand: &str) -> Option<LiveValue> {
        let (ty, raw) = self.read(Some(block), operand).ok()?;
        Some(if ty.is_bool() { LiveValue::Bool(raw != 0) } else { LiveValue::Text(format_value(&ty, raw)) })
    }

    fn watch(&self, operand: &str) -> Result<String, String> {
        let (ty, raw) = self.read(None, operand)?;
        Ok(format_value(&ty, raw))
    }

    fn source(&self) -> &str {
        self.label
    }
}

/// A value typed by the user, as the raw VM value for `ty`.
pub fn encode(text: &str, ty: &CType) -> Result<u64, String> {
    Ok(match const_value(text.trim(), ty)? {
        ConstVal::Int(v) => v as u64,
        ConstVal::Bool(b) => b as u64,
        ConstVal::Real(v) => v.to_bits(),
    })
}

/// A raw VM value as a number, for charts and triggers.
pub fn as_f64(ty: &CType, raw: u64) -> f64 {
    match ty {
        CType::Elem(E::Real | E::LReal) => f64::from_bits(raw),
        CType::Elem(E::Bool) => (raw != 0) as u8 as f64,
        CType::Elem(E::USInt | E::UInt | E::UDInt | E::ULInt | E::Byte | E::Word | E::DWord | E::LWord | E::Char | E::Date | E::Tod | E::HwIo) => raw as f64,
        _ => raw as i64 as f64,
    }
}

/// Formats a raw VM value of a type the way TIA Portal shows it.
pub fn format_value(ty: &CType, raw: u64) -> String {
    match ty {
        CType::Elem(e) => match e {
            E::Bool => if raw != 0 { "TRUE" } else { "FALSE" }.into(),
            E::Byte => format!("16#{:02X}", raw & 0xFF),
            E::Word => format!("16#{:04X}", raw & 0xFFFF),
            E::DWord => format!("16#{:08X}", raw & 0xFFFF_FFFF),
            E::LWord => format!("16#{raw:016X}"),
            E::Real => format!("{}", f64::from_bits(raw) as f32),
            E::LReal => format!("{}", f64::from_bits(raw)),
            E::Time => format_time(raw as i64),
            E::Date => plc_core::datetime::format_date((raw & 0xFFFF) as i64),
            E::Tod => plc_core::datetime::format_tod((raw & 0xFFFF_FFFF) as i64),
            E::Char => format!("'{}'", (raw as u8) as char),
            E::USInt | E::UInt | E::UDInt | E::ULInt | E::HwIo => format!("{raw}"),
            _ => format!("{}", raw as i64),
        },
        _ => "?".into(),
    }
}

pub fn format_time(ms: i64) -> String {
    if ms == 0 {
        return "T#0ms".into();
    }
    let mut s = String::from(if ms < 0 { "T#-" } else { "T#" });
    let mut rest = ms.unsigned_abs();
    let mut parts = Vec::new();
    for (unit, n) in [("d", 86_400_000), ("h", 3_600_000), ("m", 60_000), ("s", 1000), ("ms", 1)] {
        if rest >= n {
            parts.push(format!("{}{unit}", rest / n));
            rest %= n;
        }
    }
    s.push_str(&parts.join("_"));
    s
}
