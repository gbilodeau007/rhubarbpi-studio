//! Core of the PLC IDE: the project model, ladder and ST representations, I/O
//! configuration for Raspberry Pi and Pi Pico targets, and project checks.
//!
//! This crate has no GUI code, so the simulator, compiler and runtime can share it.

pub mod address;
pub mod datetime;
pub mod example;
pub mod io;
pub mod ladder;
pub mod profinet;
pub mod project;
pub mod library;
pub mod csv;
pub mod logix;
pub mod source;
pub mod st_lexer;
pub mod system;
pub mod tpo;
pub mod types;
pub mod validate;

pub use project::*;
