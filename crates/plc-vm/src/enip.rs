//! EtherNet/IP adapter: the TPO_EtherNetIP technology object, which makes the PLC a
//! remote I/O device of a scanner such as an Allen-Bradley Logix controller.
//!
//! The controller opens one I/O connection and both sides send their data cyclically:
//! the bytes of one global DB to the controller, and the controller's into another. The
//! network runs outside the VM (the plc-logix crate); this module holds the block and
//! the exchange with memory between two cycles.

use crate::modbus::{mem_i16, mem_i32, put};
use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param};
use alloc::vec::Vec;

/// Most bytes each way: what a Logix generic module takes for its output data.
pub const MAX_BYTES: u32 = 496;

pub const FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Active", Ty::Bool, 1, Param::Out),
    ("Connected", Ty::Bool, 2, Param::Out),
    ("Run", Ty::Bool, 3, Param::Out),
    ("LastError", Ty::U32, 4, Param::Out),
    ("Controller", Ty::U32, 8, Param::Out),
    ("Opened", Ty::I32, 12, Param::Out),
    ("SendDB", Ty::I16, 16, Param::Config),
    ("RecvDB", Ty::I16, 18, Param::Config),
    ("SendInst", Ty::I16, 20, Param::Config),
    ("RecvInst", Ty::I16, 22, Param::Config),
    ("OnLoss", Ty::I16, 24, Param::Config),
    ("VendorID", Ty::I32, 28, Param::Config),
];
// Internal, from the runtime: the state of the network side, as in `Net`.
const N_UP: u32 = 32;
const N_CONNECTED: u32 = 33;
const N_RUN: u32 = 34;
const N_ERROR: u32 = 36;
const N_PEER: u32 = 40;
const N_OPENED: u32 = 44;
pub const SIZE: u32 = 48;

/// The adapter of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// Bit address of the TPO_EtherNetIP instance.
    pub addr: u32,
    /// Byte address and size of the data to the controller and from it; size 0: none.
    pub send: (u32, u32),
    pub recv: (u32, u32),
}

/// The size of the assembly that carries `bytes` of a DB: whole DINTs, so that a module
/// set to SINT, INT or DINT data can have it.
pub fn assembly_size(bytes: u32) -> usize {
    bytes.next_multiple_of(4) as usize
}

impl Adapter {
    pub fn valid(&self, stack_base: u32) -> bool {
        let fits = |(at, n): (u32, u32)| n <= MAX_BYTES && at.saturating_add(n) <= stack_base;
        self.addr.is_multiple_of(8) && (self.addr / 8).saturating_add(SIZE) <= stack_base && fits(self.send) && fits(self.recv)
    }
}

/// What the network side tells the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Net {
    /// It listens.
    pub up: bool,
    /// A controller has its I/O connection open.
    pub connected: bool,
    /// That controller is in Run mode.
    pub run: bool,
    /// Why the last connection asked for was refused (CIP extended status), 0: it wasn't.
    pub error: u32,
    /// The controller's IPv4 address.
    pub peer: u32,
    /// Connections opened so far.
    pub opened: i32,
}

/// What came from the controller since the last exchange.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Received {
    #[default]
    Nothing,
    /// The controller is gone or no longer in Run mode.
    Lost,
    Data(Vec<u8>),
}

/// The settings, read from the instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Settings {
    pub send_inst: u16,
    pub recv_inst: u16,
    pub vendor: u16,
}

/// Between two cycles: puts the controller's data into its DB, and gives the settings and
/// the data to send. None: the PLC is in STOP or Enable is FALSE, and takes no part.
pub fn exchange(mem: &mut [u8], a: &Adapter, running: bool, net: Net, received: Received) -> Option<(Settings, Vec<u8>)> {
    let at = a.addr / 8;
    let on = running && mem.get(at as usize).is_some_and(|b| b & 1 != 0);
    put(mem, (at + N_UP) as usize, &[net.up as u8, net.connected as u8, net.run as u8]);
    put(mem, (at + N_ERROR) as usize, &net.error.to_le_bytes());
    put(mem, (at + N_PEER) as usize, &net.peer.to_le_bytes());
    put(mem, (at + N_OPENED) as usize, &net.opened.to_le_bytes());
    let area = |(from, n): (u32, u32)| from as usize..(from + n) as usize;
    if let Some(to) = mem.get(area(a.recv)).map(<[u8]>::len).filter(|_| running) {
        match received {
            Received::Data(d) => put(mem, a.recv.0 as usize, &d[..to.min(d.len())]),
            // OnLoss 0: set to zero.
            Received::Lost if mem_i16(mem, at + 24) == 0 => mem[area(a.recv)].fill(0),
            Received::Lost | Received::Nothing => {}
        }
    }
    if !on {
        return None;
    }
    let mut data = mem.get(area(a.send))?.to_vec();
    data.resize(assembly_size(a.send.1), 0);
    let settings = Settings {
        send_inst: mem_i16(mem, at + 20) as u16,
        recv_inst: mem_i16(mem, at + 22) as u16,
        vendor: mem_i32(mem, at + 28) as u16,
    };
    Some((settings, data))
}

/// The block, called by the program.
pub fn execute(m: &mut impl InstanceMem, at: u32, _now: i64) {
    let enable = m.get_bool(at);
    let connected = enable && m.get_bool(at + N_CONNECTED);
    m.set_bool(at + 1, enable && m.get_bool(at + N_UP));
    m.set_bool(at + 2, connected);
    m.set_bool(at + 3, connected && m.get_bool(at + N_RUN));
    m.set_i32(at + 4, m.get_i32(at + N_ERROR));
    m.set_i32(at + 8, if connected { m.get_i32(at + N_PEER) } else { 0 });
    m.set_i32(at + 12, m.get_i32(at + N_OPENED));
}
