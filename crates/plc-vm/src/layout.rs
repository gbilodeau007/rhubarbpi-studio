//! Fixed memory map shared by the compiler, the VM and the runtimes.
//!
//! ```text
//! byte 0            I   process image of inputs   (%I0.0 .. %I255.7, %IW64 ...)
//! byte 256          Q   process image of outputs
//! byte 512          M   bit memory
//! byte 2560         DBs: global DBs, instance DBs (laid out by the compiler)
//! stack_base        frame stack for temps and FC parameters
//! ```

pub const I_START: u32 = 0;
pub const I_SIZE: u32 = 256;
pub const Q_START: u32 = I_START + I_SIZE;
pub const Q_SIZE: u32 = 256;
pub const M_START: u32 = Q_START + Q_SIZE;
pub const M_SIZE: u32 = 2048;
pub const DB_START: u32 = M_START + M_SIZE;

/// Default size of the frame stack, in bytes.
pub const DEFAULT_STACK_SIZE: u32 = 16 * 1024;

/// Bit address of a byte address.
pub const fn bits(byte: u32) -> u32 {
    byte * 8
}

/// Rounds `n` up to a multiple of `align` (a power of two).
pub const fn align_up(n: u32, align: u32) -> u32 {
    (n + align - 1) & !(align - 1)
}
