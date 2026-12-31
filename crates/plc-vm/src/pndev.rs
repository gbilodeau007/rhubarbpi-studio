//! PROFINET device: the TPO_Profinet technology object, which makes the PLC an IO device
//! of another controller such as a SIMATIC S7.
//!
//! The controller connects and both sides send their data cyclically: one global DB to
//! the controller (its inputs), and the controller's outputs into another. PROFINET sends
//! numbers high byte first, so each one is turned around on the way. The network runs
//! outside the VM (the plc-profinet crate); this module holds the block, the exchange
//! with memory between two cycles, and the numbers the two modules are known by.

use crate::modbus::{mem_i16, put};
use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param};
use alloc::string::String;
use alloc::vec::Vec;

/// Most bytes each way.
pub const MAX_BYTES: u32 = 512;

pub const FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Active", Ty::Bool, 1, Param::Out),
    ("Connected", Ty::Bool, 2, Param::Out),
    ("Run", Ty::Bool, 3, Param::Out),
    ("LastError", Ty::I16, 4, Param::Out),
    ("Controller", Ty::U32, 8, Param::Out),
    ("Opened", Ty::I32, 12, Param::Out),
    ("SendDB", Ty::I16, 16, Param::Config),
    ("RecvDB", Ty::I16, 18, Param::Config),
    ("OnLoss", Ty::I16, 20, Param::Config),
];
// Internal, from the runtime: the state of the network side, as in `Net`.
const N_UP: u32 = 22;
const N_CONNECTED: u32 = 23;
const N_RUN: u32 = 24;
/// Set by the block: the program has called it since it started.
const N_CALLED: u32 = 25;
const N_ERROR: u32 = 26;
const N_PEER: u32 = 28;
const N_OPENED: u32 = 32;
pub const SIZE: u32 = 36;

/// What LastError says.
pub mod error {
    pub const NONE: i16 = 0;
    /// The vendor or device number is not set.
    pub const NO_IDS: i16 = 1;
    /// The network interface can't be used.
    pub const NETWORK: i16 = 2;
    /// The controller expects other modules than the program has.
    pub const MODULES: i16 = 3;
    /// The controller wants to give the PLC another IP address.
    pub const ADDRESS: i16 = 4;
    /// Somebody wants to give the PLC another name of station.
    pub const NAME: i16 = 5;
    /// No data came from the controller in time.
    pub const LOST: i16 = 6;
    /// The controller asked for something the device can't do, or a second one asked.
    pub const REFUSED: i16 = 7;
}

/// The data of one direction: a DB, and its numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Data {
    /// Byte address and size; size 0: none.
    pub at: u32,
    pub len: u32,
    /// The numbers in it, as (offset, bytes).
    pub swap: Vec<(u16, u8)>,
}

impl Data {
    fn valid(&self, stack_base: u32) -> bool {
        self.len <= MAX_BYTES
            && self.at.saturating_add(self.len) <= stack_base
            && self.swap.iter().all(|&(o, n)| matches!(n, 2 | 4 | 8) && o as u32 + n as u32 <= self.len)
    }

    fn turn(&self, wire: &mut [u8]) {
        for &(o, n) in &self.swap {
            if let Some(b) = wire.get_mut(o as usize..o as usize + n as usize) {
                b.reverse();
            }
        }
    }

    /// The number of the module that carries this data. It follows from the size and the
    /// places of the numbers: a controller set up for a DB that has changed since is
    /// told so, instead of mixing up the values.
    pub fn ident(&self, to_controller: bool) -> u32 {
        let mut bytes = Vec::with_capacity(4 + self.swap.len() * 3);
        bytes.extend_from_slice(&self.len.to_le_bytes());
        for (o, n) in &self.swap {
            bytes.extend_from_slice(&o.to_le_bytes());
            bytes.push(*n);
        }
        (crate::image::crc32(&bytes) & 0x0FFF_FFFF) | if to_controller { 0x1000_0000 } else { 0x2000_0000 }
    }
}

/// The PROFINET device of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Bit address of the TPO_Profinet instance.
    pub addr: u32,
    /// The network interface, `eth0`.
    pub interface: String,
    pub station_name: String,
    /// The type of station it tells.
    pub product: String,
    /// The numbers from PROFIBUS & PROFINET International; 0: not set, and it doesn't run.
    pub vendor_id: u16,
    pub device_id: u16,
    pub send: Data,
    pub recv: Data,
}

impl Device {
    pub fn valid(&self, stack_base: u32) -> bool {
        self.addr.is_multiple_of(8) && (self.addr / 8).saturating_add(SIZE) <= stack_base && self.send.valid(stack_base) && self.recv.valid(stack_base)
    }

    pub fn has_ids(&self) -> bool {
        self.vendor_id != 0 && self.device_id != 0
    }
}

/// What the network side tells the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Net {
    /// It answers on the network.
    pub up: bool,
    /// A controller exchanges data with it.
    pub connected: bool,
    /// That controller's program runs.
    pub run: bool,
    /// See [`error`].
    pub error: i16,
    /// The controller's IPv4 address.
    pub peer: u32,
    /// Connections opened so far.
    pub opened: i32,
}

/// What came from the controller since the last exchange, as on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Received {
    #[default]
    Nothing,
    /// The controller is gone or its program has stopped.
    Lost,
    Data(Vec<u8>),
}

/// What the PLC wants of the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// Enable is FALSE: leave the network.
    Off,
    /// The PLC is in STOP, or has only just started: stay as it is, with the data marked bad.
    Stop,
    /// Send this.
    Run(Vec<u8>),
}

/// Between two cycles: puts the controller's data into its DB, and gives the data to send.
pub fn exchange(mem: &mut [u8], d: &Device, running: bool, net: Net, received: Received) -> Want {
    let at = d.addr / 8;
    put(mem, (at + N_UP) as usize, &[net.up as u8, net.connected as u8, net.run as u8]);
    put(mem, (at + N_ERROR) as usize, &net.error.to_le_bytes());
    put(mem, (at + N_PEER) as usize, &net.peer.to_le_bytes());
    put(mem, (at + N_OPENED) as usize, &net.opened.to_le_bytes());
    let area = |a: &Data| a.at as usize..(a.at + a.len) as usize;
    match received {
        Received::Data(mut v) if running && v.len() == d.recv.len as usize => {
            d.recv.turn(&mut v);
            put(mem, d.recv.at as usize, &v);
        }
        // OnLoss 0: set to zero. Also in STOP: a DB that keeps its values over a restart
        // would come back with old ones.
        Received::Lost if mem_i16(mem, at + 20) == 0 => {
            if let Some(m) = mem.get_mut(area(&d.recv)) {
                m.fill(0);
            }
        }
        _ => {}
    }
    let flag = |o: u32| mem.get((at + o) as usize).is_some_and(|b| b & 1 != 0);
    match () {
        _ if !running || !flag(N_CALLED) => Want::Stop,
        _ if !flag(0) => Want::Off,
        _ => {
            let mut v = mem.get(area(&d.send)).unwrap_or_default().to_vec();
            d.send.turn(&mut v);
            Want::Run(v)
        }
    }
}

/// The block, called by the program.
pub fn execute(m: &mut impl InstanceMem, at: u32, _now: i64) {
    let enable = m.get_bool(at);
    let connected = enable && m.get_bool(at + N_CONNECTED);
    m.set_bool(at + N_CALLED, true);
    m.set_bool(at + 1, enable && m.get_bool(at + N_UP));
    m.set_bool(at + 2, connected);
    m.set_bool(at + 3, connected && m.get_bool(at + N_RUN));
    m.set_i16(at + 4, m.get_i16(at + N_ERROR));
    m.set_i32(at + 8, if connected { m.get_i32(at + N_PEER) } else { 0 });
    m.set_i32(at + 12, m.get_i32(at + N_OPENED));
}
