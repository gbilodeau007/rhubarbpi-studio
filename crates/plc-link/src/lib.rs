//! The protocol between RhubarbPi Studio and its device runtimes (Raspberry Pi over TCP,
//! Pico over USB serial): framing, messages, the device-side handler and, with the
//! `std` feature, the IDE-side client.

#![no_std]
extern crate alloc;
#[cfg(any(feature = "std", test))]
extern crate std;

pub mod frame;
pub mod msg;
pub mod server;
#[cfg(feature = "std")]
pub mod client;

pub use msg::*;

/// TCP port of the Raspberry Pi runtime.
pub const TCP_PORT: u16 = 7878;

#[cfg(all(test, feature = "std"))]
mod tests;
