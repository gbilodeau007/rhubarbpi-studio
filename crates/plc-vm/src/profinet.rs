//! Profinet IO devices the program's Raspberry Pi connects as an IO controller.
//!
//! The controller runs outside the VM (the Pi runtime uses the fieldlink crates).
//! Between two cycles it copies each submodule's input data into the inputs (`%I`)
//! and takes its output data from the outputs (`%Q`), with [`put_inputs`] and
//! [`outputs`]. Profinet sends numbers high byte first and the VM keeps them low
//! byte first, so the bytes of each numeric data item (the `swap` spans) are turned
//! around on the way, and `%IW`, `%ID` read the values as numbers.

use crate::layout::{I_SIZE, I_START, Q_SIZE, Q_START};
use alloc::string::String;
use alloc::vec::Vec;

/// Most devices, and submodules per device, an image may carry.
pub const MAX_DEVICES: usize = 32;
pub const MAX_SUBSLOTS: usize = 512;
/// No address (the submodule has no data in that direction).
pub const NO_ADDR: u16 = 0xFFFF;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profinet {
    /// Network interface (`eth0`).
    pub interface: String,
    /// The controller's name of station.
    pub station_name: String,
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub station_name: String,
    /// IPv4 addresses, 192.168.0.5 = 0xC0A80005.
    pub ip: u32,
    pub netmask: u32,
    pub gateway: u32,
    pub vendor_id: u16,
    pub device_id: u16,
    pub type_name: String,
    pub send_clock_factor: u16,
    pub reduction_ratio: u16,
    pub watchdog_factor: u16,
    pub rt_class: u8,
    pub slots: Vec<Slot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub slot: u16,
    pub module_ident: u32,
    pub name: String,
    pub subslots: Vec<Subslot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subslot {
    pub subslot: u16,
    pub api: u32,
    pub ident: u32,
    pub name: String,
    pub input_len: u16,
    pub output_len: u16,
    /// First byte of the input data in %I, or [`NO_ADDR`].
    pub i_addr: u16,
    /// First byte of the output data in %Q, or [`NO_ADDR`].
    pub q_addr: u16,
    /// Parameter records: (index, data).
    pub records: Vec<(u16, Vec<u8>)>,
    /// Numeric items of the input data and of the output data: (offset, length),
    /// whose bytes are turned around.
    pub in_swap: Vec<(u16, u8)>,
    pub out_swap: Vec<(u16, u8)>,
}

impl Subslot {
    /// Whether the addresses fit the process images.
    pub fn fits(&self) -> bool {
        let ok = |len: u16, addr: u16, size: u32| len == 0 || (addr != NO_ADDR && addr as u32 + len as u32 <= size);
        let spans = |v: &[(u16, u8)], len: u16| v.iter().all(|&(o, n)| matches!(n, 2 | 4 | 8) && o as u32 + n as u32 <= len as u32);
        ok(self.input_len, self.i_addr, I_SIZE)
            && ok(self.output_len, self.q_addr, Q_SIZE)
            && spans(&self.in_swap, self.input_len)
            && spans(&self.out_swap, self.output_len)
    }
}

/// Results of COM_Read and COM_Write when a device doesn't exchange good data: 16#80A0
/// and 16#80A1, as DPRD_DAT and DPWR_DAT.
pub const COM_READ_FAULT: i16 = 0x80A0u16 as i16;
pub const COM_WRITE_FAULT: i16 = 0x80A1u16 as i16;
/// COM_Read and COM_Write through an HW_IO input that has no address a call gives it
/// (16#8090, as DPRD_DAT and DPWR_DAT): nothing was copied.
pub const COM_ADDRESS_FAULT: i16 = 0x8090u16 as i16;

/// One bit per byte of the inputs and outputs, set while the byte belongs to a device
/// that isn't exchanging good data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoFaults([u32; ((I_SIZE + Q_SIZE) / 32) as usize]);

impl IoFaults {
    /// Every byte of the devices faulty: how a program starts, until they are connected.
    pub fn all(cfg: &Profinet) -> Self {
        let mut f = IoFaults::default();
        for s in cfg.devices.iter().flat_map(|d| &d.slots).flat_map(|s| &s.subslots) {
            f.set_inputs(s);
            f.set_outputs(s);
        }
        f
    }

    pub fn set_inputs(&mut self, s: &Subslot) {
        if s.input_len > 0 && s.i_addr != NO_ADDR {
            self.set(I_START + s.i_addr as u32, s.input_len);
        }
    }

    pub fn set_outputs(&mut self, s: &Subslot) {
        if s.output_len > 0 && s.q_addr != NO_ADDR {
            self.set(Q_START + s.q_addr as u32, s.output_len);
        }
    }

    fn set(&mut self, at: u32, len: u16) {
        for b in at..at + len as u32 {
            if let Some(w) = self.0.get_mut(b as usize / 32) {
                *w |= 1 << (b % 32);
            }
        }
    }

    /// The status of `len` bytes from memory address `first` on.
    pub fn status(&self, first: u32, len: u32) -> i16 {
        let end = first.saturating_add(len).min(I_SIZE + Q_SIZE);
        let bad = (first..end).any(|b| self.0[b as usize / 32] & (1 << (b % 32)) != 0);
        match (bad, first < Q_START) {
            (false, _) => 0,
            (true, true) => COM_READ_FAULT,
            (true, false) => COM_WRITE_FAULT,
        }
    }
}

fn swap(data: &mut [u8], spans: &[(u16, u8)]) {
    for &(o, n) in spans {
        if let Some(b) = data.get_mut(o as usize..o as usize + n as usize) {
            b.reverse();
        }
    }
}

/// Puts a submodule's input data into the inputs; `None` (not exchanging data, or
/// the device marks the data bad) puts zeros.
pub fn put_inputs(mem: &mut [u8], s: &Subslot, data: Option<&[u8]>) {
    if s.input_len == 0 || s.i_addr == NO_ADDR {
        return;
    }
    let at = (I_START + s.i_addr as u32) as usize;
    let Some(dst) = mem.get_mut(at..at + s.input_len as usize) else { return };
    match data {
        Some(d) if d.len() == dst.len() => {
            dst.copy_from_slice(d);
            swap(dst, &s.in_swap);
        }
        _ => dst.fill(0),
    }
}

/// A submodule's output data, from the outputs, as it goes on the wire.
pub fn outputs(mem: &[u8], s: &Subslot) -> Option<Vec<u8>> {
    if s.output_len == 0 || s.q_addr == NO_ADDR {
        return None;
    }
    let at = (Q_START + s.q_addr as u32) as usize;
    let mut v = mem.get(at..at + s.output_len as usize)?.to_vec();
    swap(&mut v, &s.out_swap);
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_in_and_out() {
        let mut mem = alloc::vec![0u8; 1024];
        let s = Subslot {
            subslot: 1,
            api: 0,
            ident: 1,
            name: "x".into(),
            input_len: 2,
            output_len: 3,
            i_addr: 10,
            q_addr: 20,
            records: Vec::new(),
            in_swap: alloc::vec![(0, 2)],
            out_swap: alloc::vec![(1, 2)],
        };
        put_inputs(&mut mem, &s, Some(&[1, 2]));
        assert_eq!(&mem[10..12], &[2, 1]);
        put_inputs(&mut mem, &s, None);
        assert_eq!(&mem[10..12], &[0, 0]);
        mem[(Q_START + 20) as usize..(Q_START + 23) as usize].copy_from_slice(&[7, 8, 9]);
        assert_eq!(outputs(&mem, &s), Some(alloc::vec![7u8, 9, 8]));
        assert!(!Subslot { in_swap: alloc::vec![(1, 2)], ..s.clone() }.fits());
        assert!(s.fits());
        assert!(!Subslot { i_addr: 255, ..s.clone() }.fits());
        assert!(!Subslot { q_addr: NO_ADDR, ..s }.fits());
    }
}
