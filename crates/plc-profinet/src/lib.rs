//! The PROFINET device of a program (TPO_Profinet): the PLC as an IO device of another
//! controller, on FieldLink's frames and blocks.
//!
//! [`device`] answers the controller and exchanges the data; [`udp`] lets it share the
//! one UDP port of PROFINET with FieldLink's controller, so that a Raspberry Pi can have
//! devices of its own at the same time; [`gsd`] writes the file the controller's
//! engineering tool needs.

pub mod device;
pub mod gsd;
pub mod udp;

/// The identification numbers of what every device has in slot 0, as (subslot, number):
/// the device itself, its interface and its port.
pub const DAP_IDENT: u32 = 0x0000_0001;
pub const DAP_SUBSLOTS: [(u16, u32); 3] = [(1, 0x0000_0001), (0x8000, 0x0000_0002), (0x8001, 0x0000_0003)];
/// Slot of the data to the controller, and of the data from it.
pub const SEND_SLOT: u16 = 1;
pub const RECV_SLOT: u16 = 2;
/// The device instance in the RPC object UUID.
pub const INSTANCE: u16 = 1;
/// Shortest time between two frames, in steps of 31.25 µs: 2 ms.
pub const MIN_DEVICE_INTERVAL: u32 = 64;
