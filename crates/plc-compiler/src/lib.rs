//! Compiles a PLC project (ladder and ST blocks) to bytecode for `plc-vm`.

pub mod ast;
pub mod codegen;
pub mod compile;
pub mod ctypes;
pub mod parser;

pub use compile::{build_image, compile, CompileError, Compiled, DebugInfo, SrcLoc};

#[cfg(test)]
mod tests;
