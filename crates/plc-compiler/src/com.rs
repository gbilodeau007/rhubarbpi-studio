//! The block transfers COM_Read and COM_Write: how a record (a DB, or part of one) lies
//! in the bytes of a telegram, and the copies that move it.
//!
//! A telegram has the layout of a Siemens "non-optimized" DB, as devices and their
//! manuals describe it: Bools packed eight to a byte, single bytes at the next byte,
//! larger values, structures and arrays at an even byte, numbers high byte first. A DB of
//! the VM is different (each Bool takes a byte, numbers are low byte first and aligned to
//! their size), so a transfer is planned value by value.
//!
//! The process image holds Profinet data with its numeric items turned around to low byte
//! first (`PnSubslot::swaps`), and all its other bytes as they are on the wire. The plan
//! undoes that where a record's value isn't the same as the item. IO that isn't Profinet
//! (GPIO, or words that Modbus puts in the image) is read the way a tag at the same
//! address is.

use crate::ctypes::*;
use plc_core::types::Elementary as E;
use plc_core::Project;
use plc_vm::layout::{bits, I_SIZE};
use plc_vm::Ty;

/// One elementary value of a record.
#[derive(Debug, Clone, PartialEq)]
pub struct WireField {
    /// Where it is in the record: `speed`, `motors[2].on`; empty: the record itself.
    name: String,
    /// First bit in the telegram.
    bit: u32,
    /// Byte offset in the VM's memory.
    mem: u32,
    /// Bytes; 0 for a Bool.
    size: u32,
}

/// One copy: `ty` between bit `image` of the process image area and bit `record` of the
/// record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub ty: Ty,
    pub image: u32,
    pub record: u32,
}

/// The values of a record in telegram order, and the telegram's length in bytes (without
/// padding after the last value).
pub fn wire_layout(ty: &CType, layouts: &[Layout]) -> Result<(Vec<WireField>, u32), String> {
    let mut out = Vec::new();
    let mut pos = 0;
    walk(ty, layouts, String::new(), 0, &mut pos, &mut out)?;
    let end = out.last().map_or(0, |f| f.bit + if f.size == 0 { 1 } else { bits(f.size) });
    if end == 0 {
        return Err(format!("{} has no values", ty.name(layouts)));
    }
    Ok((out, end.div_ceil(8)))
}

fn walk(ty: &CType, layouts: &[Layout], name: String, mem: u32, pos: &mut u32, out: &mut Vec<WireField>) -> Result<(), String> {
    if out.len() as u32 > bits(I_SIZE) {
        return Err(format!("larger than the process image ({I_SIZE} bytes)"));
    }
    match ty {
        CType::Elem(E::Bool) => {
            out.push(WireField { name, bit: *pos, mem, size: 0 });
            *pos += 1;
        }
        CType::Elem(_) => {
            let size = ty.vm_ty().ok_or("strings can't be transferred")?.bytes();
            *pos = pos.next_multiple_of(if size == 1 { 8 } else { 16 });
            out.push(WireField { name, bit: *pos, mem, size });
            *pos += bits(size);
        }
        CType::Array { lo, hi, elem } => {
            *pos = pos.next_multiple_of(16);
            let st = stride(elem, layouts);
            for i in *lo..=*hi {
                walk(elem, layouts, format!("{name}[{i}]"), mem + (i - lo) as u32 * st, pos, out)?;
            }
            *pos = pos.next_multiple_of(16);
        }
        CType::Struct(id) => {
            *pos = pos.next_multiple_of(16);
            for f in &layouts[*id].fields {
                let name = if name.is_empty() { f.name.clone() } else { format!("{name}.{}", f.name) };
                walk(&f.ty, layouts, name, mem + f.offset, pos, out)?;
            }
            *pos = pos.next_multiple_of(16);
        }
        _ => return Err(format!("{} can't be transferred; use a global DB, or a structure or array in one", ty.name(layouts))),
    }
    Ok(())
}

/// The process image as Profinet fills it: which bytes are a device's, and where the byte
/// at each telegram position is (numeric items are turned around).
struct ImageMap {
    profinet: [bool; I_SIZE as usize],
    at: [u32; I_SIZE as usize],
}

impl ImageMap {
    fn new(p: &Project, outputs: bool) -> Self {
        let mut m = ImageMap { profinet: [false; I_SIZE as usize], at: std::array::from_fn(|i| i as u32) };
        for (_, s) in p.profinet.iter().flat_map(|c| &c.devices).flat_map(|d| d.subslots()) {
            let Some(r) = (if outputs { s.output_range() } else { s.input_range() }) else { continue };
            if r.end > I_SIZE {
                continue; // reported by the checker
            }
            m.profinet[r.start as usize..r.end as usize].fill(true);
            for (o, n) in s.swaps(outputs) {
                m.at[(r.start + o as u32) as usize..][..n as usize].reverse();
            }
        }
        m
    }
}

/// The copies for the first `len` bytes of a record at byte `first` of the inputs, or of
/// the outputs with `write`.
pub fn plan(p: &Project, write: bool, first: u32, len: u32, fields: &[WireField]) -> Result<Vec<Step>, String> {
    let map = ImageMap::new(p, write);
    let mut steps = Vec::new();
    // Whole bytes, as (image byte, record byte), joined into larger copies below.
    let mut bytes: Vec<(u32, u32)> = Vec::new();
    for f in fields {
        if f.bit >= bits(len) {
            break;
        }
        let at = first + f.bit / 8;
        if f.size == 0 {
            steps.push(Step { ty: Ty::Bool, image: bits(map.at[at as usize]) + f.bit % 8, record: bits(f.mem) });
            continue;
        }
        if f.bit + bits(f.size) > bits(len) {
            return Err(format!("LEN {len} ends in the middle of {} (bytes {} to {})", f.name, f.bit / 8, f.bit / 8 + f.size - 1));
        }
        let telegram = (at..at + f.size).any(|b| map.profinet[b as usize]);
        for k in 0..f.size {
            // Byte k of the value, counted from the low end.
            let image = if telegram { map.at[(at + f.size - 1 - k) as usize] } else { at + k };
            bytes.push((image, f.mem + k));
        }
    }
    let mut rest = &bytes[..];
    while let Some(&(image, record)) = rest.first() {
        let run = rest.iter().enumerate().take_while(|(i, b)| **b == (image + *i as u32, record + *i as u32)).count();
        let (ty, n) = match run {
            8.. => (Ty::U64, 8),
            4.. => (Ty::U32, 4),
            2.. => (Ty::U16, 2),
            _ => (Ty::U8, 1),
        };
        steps.push(Step { ty, image: bits(image), record: bits(record) });
        rest = &rest[n..];
    }
    Ok(steps)
}
