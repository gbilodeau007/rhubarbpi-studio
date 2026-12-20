//! The OPC UA server of the TPO_OPCUA technology object.
//!
//! The server itself runs outside the VM (the Raspberry Pi runtime and the IDE's
//! simulator use the pi_opcua crate). Between two cycles they publish the values
//! of the tags listed here ([`value`]) and put the values clients wrote into the
//! PLC memory ([`write`]), so a write lands between cycles like one from the IDE.
//!
//! The block ([`execute`]) runs in the program: Enable allows client writes, and
//! the outputs report the network and the writes.

use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param};
use crate::web::WebTag;
use alloc::string::String;
use alloc::vec::Vec;

pub const FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Active", Ty::Bool, 1, Param::Out),
    ("Written", Ty::Bool, 2, Param::Out),
    ("Writes", Ty::I32, 4, Param::Out),
    ("Address", Ty::U32, 8, Param::Out),
    ("Port", Ty::I16, 12, Param::Config),
    ("Security", Ty::I16, 14, Param::Config),
];
// Internal. The runtime: whether the server listens on the network, the device's
// IPv4 address, the total of values written. The block: the total it has seen.
const NET_UP: u32 = 16;
const IP: u32 = 20;
const WR_TOTAL: u32 = 24;
const SEEN_WR: u32 = 28;
pub const SIZE: u32 = 32;

/// Most tags one server shows.
pub const MAX_TAGS: usize = 1000;

/// The OPC UA server of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpcUaServer {
    /// Bit address of the TPO_OPCUA instance.
    pub addr: u32,
    pub port: u16,
    /// 0: None and secure endpoints; 1: signed and encrypted ones only.
    pub security: u8,
    /// User name clients log in with; empty: anonymous.
    pub user: String,
    pub password: String,
    /// The tags, by index; the name is the variable's (`Tags.<name>`).
    pub tags: Vec<WebTag>,
}

/// The block, called by the program.
pub fn execute(m: &mut impl InstanceMem, at: u32, _now: i64) {
    let enable = m.get_bool(at);
    let t = m.get_i32(at + WR_TOTAL);
    let wr = t.wrapping_sub(m.get_i32(at + SEEN_WR));
    m.set_i32(at + SEEN_WR, t);
    m.set_bool(at + 1, enable && m.get_bool(at + NET_UP));
    m.set_bool(at + 2, enable && wr != 0);
    m.set_i32(at + 4, m.get_i32(at + 4).wrapping_add(wr));
    m.set_i32(at + 8, m.get_i32(at + IP));
}

/// Tells the block about the network: whether the server listens, and the device's
/// IPv4 address (192.168.1.5 = 16#C0A80105; 0 when unknown).
pub fn network(mem: &mut [u8], s: &OpcUaServer, up: bool, ip: u32) {
    let at = (s.addr / 8) as usize;
    if let Some(b) = mem.get_mut(at + NET_UP as usize) {
        *b = up as u8;
    }
    if let Some(b) = mem.get_mut(at + IP as usize..at + IP as usize + 4) {
        b.copy_from_slice(&ip.to_le_bytes());
    }
}

/// Whether the program allows writes (Enable is TRUE).
pub fn enabled(mem: &[u8], s: &OpcUaServer) -> bool {
    mem.get((s.addr / 8) as usize).is_some_and(|b| b & 1 != 0)
}

/// The value of tag `i`, as a stack slot of its type.
pub fn value(mem: &[u8], s: &OpcUaServer, i: usize) -> Option<u64> {
    let t = s.tags.get(i)?;
    crate::vm::read_value(mem, t.ty, t.addr).ok()
}

/// Why a client write is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    NoSuchTag,
    ReadOnly,
    /// The PLC is in STOP, or Enable is FALSE.
    NotAccepting,
}

/// Writes a client's value (a stack slot of the tag's type) to tag `i`, and counts
/// it for the block.
pub fn write(mem: &mut [u8], s: &OpcUaServer, running: bool, i: usize, v: u64) -> Result<(), WriteError> {
    let t = s.tags.get(i).ok_or(WriteError::NoSuchTag)?;
    if !t.writable {
        return Err(WriteError::ReadOnly);
    }
    if !running || !enabled(mem, s) {
        return Err(WriteError::NotAccepting);
    }
    crate::vm::write_value(mem, t.ty, t.addr, v).map_err(|_| WriteError::NoSuchTag)?;
    let at = (s.addr / 8 + WR_TOTAL) as usize;
    if let Some(b) = mem.get_mut(at..at + 4) {
        let n = i32::from_le_bytes([b[0], b[1], b[2], b[3]]).wrapping_add(1);
        b.copy_from_slice(&n.to_le_bytes());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    struct Mem<'a>(&'a mut [u8]);
    impl InstanceMem for Mem<'_> {
        fn get_bool(&self, b: u32) -> bool {
            self.0[b as usize] & 1 != 0
        }
        fn set_bool(&mut self, b: u32, v: bool) {
            self.0[b as usize] = v as u8;
        }
        fn get_i32(&self, b: u32) -> i32 {
            i32::from_le_bytes(self.0[b as usize..b as usize + 4].try_into().unwrap())
        }
        fn set_i32(&mut self, b: u32, v: i32) {
            self.0[b as usize..b as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        fn get_i16(&self, b: u32) -> i16 {
            i16::from_le_bytes([self.0[b as usize], self.0[b as usize + 1]])
        }
        fn set_i16(&mut self, b: u32, v: i16) {
            self.0[b as usize..b as usize + 2].copy_from_slice(&v.to_le_bytes());
        }
        fn get_i64(&self, b: u32) -> i64 {
            i64::from_le_bytes(self.0[b as usize..b as usize + 8].try_into().unwrap())
        }
        fn set_i64(&mut self, b: u32, v: i64) {
            self.0[b as usize..b as usize + 8].copy_from_slice(&v.to_le_bytes());
        }
    }

    fn server() -> OpcUaServer {
        OpcUaServer {
            addr: 8 * 100,
            port: 4840,
            security: 0,
            user: String::new(),
            password: String::new(),
            tags: vec![
                WebTag { name: "Motor".into(), type_name: "Bool".into(), ty: Ty::Bool, addr: 8 * 10 + 3, writable: true },
                WebTag { name: "Level".into(), type_name: "Real".into(), ty: Ty::F32, addr: 8 * 16, writable: false },
            ],
        }
    }

    #[test]
    fn values_writes_and_block() {
        let s = server();
        let mut mem = vec![0u8; 256];
        mem[16..20].copy_from_slice(&1.5f32.to_le_bytes());
        assert_eq!(value(&mem, &s, 1).map(f64::from_bits), Some(1.5));
        assert_eq!(value(&mem, &s, 0), Some(0));
        assert_eq!(value(&mem, &s, 2), None);
        assert_eq!(write(&mut mem, &s, true, 0, 1), Err(WriteError::NotAccepting), "Enable is FALSE");
        mem[100] = 1;
        assert_eq!(write(&mut mem, &s, false, 0, 1), Err(WriteError::NotAccepting), "STOP");
        assert_eq!(write(&mut mem, &s, true, 1, 0), Err(WriteError::ReadOnly));
        assert_eq!(write(&mut mem, &s, true, 0, 1), Ok(()));
        assert_eq!(mem[10], 1 << 3);
        network(&mut mem, &s, true, 0xC0A8_0105);
        let mut m = Mem(&mut mem);
        execute(&mut m, 100, 0);
        assert!(m.get_bool(101), "active");
        assert!(m.get_bool(102), "written");
        assert_eq!(m.get_i32(104), 1);
        assert_eq!(m.get_i32(108) as u32, 0xC0A8_0105);
        execute(&mut m, 100, 0);
        assert!(!m.get_bool(102));
        assert_eq!(m.get_i32(104), 1);
    }
}
