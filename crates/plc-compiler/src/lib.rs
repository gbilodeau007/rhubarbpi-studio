//! Compiles a PLC project (ladder and ST blocks) to bytecode for `plc-vm`.

pub mod ast;
pub mod codegen;
mod com;
pub mod compile;
pub mod ctypes;
pub mod functions;
pub mod parser;

pub use compile::{build_image, compile, csv_layout, enip_adapter, pn_device, CompileError, Compiled, DebugInfo, PnDevice, PnValue, SrcLoc};

#[cfg(test)]
mod tests;
