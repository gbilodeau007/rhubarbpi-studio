//! The PLC virtual machine: bytecode, interpreter, standard function blocks and the
//! scan-cycle scheduler.
//!
//! `no_std` (with `alloc`) so the same crate runs in the IDE's simulator, in the
//! Raspberry Pi runtime, and in the Pico firmware.

#![no_std]
extern crate alloc;

pub mod hsio;
pub mod enip;
pub mod pndev;
pub mod image;
pub mod layout;
pub mod ops;
pub mod plc;
pub mod rtu;
pub mod runtime;
pub mod serial;
pub mod stdfb;
pub mod vm;
pub mod web;
pub mod opcua;
pub mod modbus;
pub mod logix;
pub mod csv;
pub mod profinet;

pub use ops::*;
pub use plc::{Mode, Plc, PlcFault};
pub use vm::{Fault, FaultAt, Function, Program, Task, TaskKind, Vm};

#[cfg(test)]
mod tests;
