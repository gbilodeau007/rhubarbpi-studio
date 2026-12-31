//! Compiles a PLC project (ladder and ST blocks) to bytecode for `plc-vm`.

pub mod ast;
pub mod codegen;
mod com;
pub mod compile;
pub mod ctypes;
pub mod functions;
pub mod parser;

pub use compile::{build_image, compile, csv_layout, enip_adapter, CompileError, Compiled, DebugInfo, SrcLoc};

#[cfg(test)]
mod tests;
