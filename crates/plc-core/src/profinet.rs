//! Profinet IO: devices that a Raspberry Pi connects to as an IO controller.
//!
//! The IDE configures the devices from their GSDML files (with the fieldlink crates)
//! and keeps here, per device, both FieldLink's own description of it (`entry`: the
//! modules per slot and the edited parameters, so the editor can change them again)
//! and the resolved configuration the runtime needs (`slots`: identifiers, data
//! lengths, parameter records), so a project compiles without the GSDML files.
//!
//! Each submodule's input data is copied to the inputs (`%I`) from `i_addr` on, and
//! its output data is taken from the outputs (`%Q`) from `q_addr` on, between two
//! cycles. While a device is not exchanging data its inputs read 0.

use crate::address::{Address, Area};
use crate::io::IoChannel;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::ops::Range;

/// The network interface the controller uses unless the project names another.
pub const DEFAULT_INTERFACE: &str = "eth0";
/// The controller's own name of station unless the project names another.
pub const DEFAULT_STATION_NAME: &str = "rhubarbpi-controller";
/// Most devices one controller connects.
pub const MAX_DEVICES: usize = 32;
/// Size of the inputs and of the outputs (bytes, as the VM's process images).
pub const AREA_SIZE: u32 = 256;
/// Addresses are given out from this byte on: a Pi's digital inputs and outputs use
/// %I0..%I3 and %Q0..%Q3.
pub const FIRST_FREE_BYTE: u32 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfinetConfig {
    /// Network interface of the Pi the devices are on (`eth0`).
    #[serde(default = "default_interface")]
    pub interface: String,
    /// The controller's name of station.
    #[serde(default = "default_station_name")]
    pub station_name: String,
    #[serde(default)]
    pub devices: Vec<PnDevice>,
}

fn default_interface() -> String {
    DEFAULT_INTERFACE.into()
}

fn default_station_name() -> String {
    DEFAULT_STATION_NAME.into()
}

impl Default for ProfinetConfig {
    fn default() -> Self {
        ProfinetConfig { interface: default_interface(), station_name: default_station_name(), devices: Vec::new() }
    }
}

/// One IO device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PnDevice {
    pub station_name: String,
    pub ip: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub gateway: Ipv4Addr,
    /// The GSDML file it was configured from (file name).
    pub gsd: String,
    /// Its device access point in that file.
    pub dap_id: String,
    /// The device access point's name, for display.
    pub type_name: String,
    pub vendor_id: u16,
    pub device_id: u16,
    /// Send clock factor (x 31.25 µs; 32 = 1 ms).
    pub send_clock_factor: u16,
    /// Update time = send clock x reduction ratio.
    pub reduction_ratio: u16,
    /// Missed cycles before the connection is dropped.
    pub watchdog_factor: u16,
    pub rt_class: u8,
    /// FieldLink's description of the device (modules per slot, edited parameter
    /// records), for the IDE's editor. The runtime does not use it.
    #[serde(default)]
    pub entry: serde_json::Value,
    /// The resolved modules, slot by slot (the device access point first).
    #[serde(default)]
    pub slots: Vec<PnSlot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PnSlot {
    pub slot: u16,
    pub module_ident: u32,
    /// The module's id in the GSDML file.
    #[serde(default)]
    pub module_id: String,
    pub name: String,
    pub subslots: Vec<PnSubslot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PnSubslot {
    pub subslot: u16,
    pub api: u32,
    pub ident: u32,
    pub name: String,
    pub input_len: u16,
    pub output_len: u16,
    /// First byte of its input data in %I (when it has inputs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i_addr: Option<u32>,
    /// First byte of its output data in %Q (when it has outputs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q_addr: Option<u32>,
    /// Parameter records written when connecting.
    #[serde(default)]
    pub records: Vec<PnRecord>,
    /// The data items, for showing their addresses and making tags.
    #[serde(default)]
    pub inputs: Vec<PnItem>,
    #[serde(default)]
    pub outputs: Vec<PnItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PnRecord {
    pub index: u16,
    pub data: Vec<u8>,
}

/// One data item of a submodule's input or output data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PnItem {
    pub name: String,
    /// The GSDML data type ("Unsigned16", "Float32", ...).
    pub data_type: String,
    pub length: u16,
    /// Named bits, when the item is used as bits: (bit offset, name).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bits: Vec<(u16, String)>,
}

impl PnItem {
    /// Whether the item is a number of 2, 4 or 8 bytes: its bytes are turned around
    /// between Profinet (high byte first) and the PLC's memory.
    pub fn is_number(&self) -> bool {
        matches!(self.length, 2 | 4 | 8) && !matches!(self.data_type.as_str(), "OctetString" | "OctetString_S" | "VisibleString" | "BitArea")
    }

    /// The numeric items of a list: (offset, length), for the runtime.
    pub fn swap_spans(items: &[PnItem]) -> Vec<(u16, u8)> {
        let mut at = 0u16;
        let mut v = Vec::new();
        for i in items {
            if i.is_number() {
                v.push((at, i.length as u8));
            }
            at = at.saturating_add(i.length);
        }
        v
    }

    /// The PLC data type a tag on this item gets, if there is a matching one.
    pub fn plc_type(&self) -> Option<&'static str> {
        Some(match (self.data_type.as_str(), self.length) {
            ("Boolean", 1) => "Bool",
            ("Integer8" | "Integer8_S", 1) => "SInt",
            ("Unsigned16" | "Unsigned16_S", 2) => "UInt",
            ("Integer16" | "Integer16_S" | "N2" | "X2", 2) => "Int",
            ("Unsigned32", 4) => "UDInt",
            ("Integer32" | "N4" | "X4", 4) => "DInt",
            ("Float32", 4) => "Real",
            ("Unsigned64", 8) => "ULInt",
            ("Integer64", 8) => "LInt",
            ("Float64", 8) => "LReal",
            (_, 1) => "Byte",
            (_, 2) => "Word",
            (_, 4) => "DWord",
            (_, 8) => "LWord",
            _ => return None,
        })
    }

    /// The address of a tag on this item at byte `at` of the inputs or outputs.
    pub fn address(&self, area: Area, at: u32) -> Option<String> {
        let p = if area == Area::I { "I" } else { "Q" };
        Some(match (self.plc_type()?, self.length) {
            ("Bool", _) => format!("%{p}{at}.0"),
            (_, 1) => format!("%{p}B{at}"),
            (_, 2) => format!("%{p}W{at}"),
            (_, 4) => format!("%{p}D{at}"),
            (_, 8) => format!("%{p}L{at}"),
            _ => return None,
        })
    }
}

impl PnSubslot {
    pub fn input_range(&self) -> Option<Range<u32>> {
        (self.input_len > 0).then(|| self.i_addr.map(|a| a..a + self.input_len as u32)).flatten()
    }

    /// The numeric items of its input data (`outputs` false) or output data, whose bytes
    /// the runtime turns around: (offset, length). Only when the items add up to the
    /// data length; otherwise the bytes go as they are.
    pub fn swaps(&self, outputs: bool) -> Vec<(u16, u8)> {
        let (items, len) = if outputs { (&self.outputs, self.output_len) } else { (&self.inputs, self.input_len) };
        let total: u32 = items.iter().map(|i| i.length as u32).sum();
        if total == len as u32 { PnItem::swap_spans(items) } else { Vec::new() }
    }

    pub fn output_range(&self) -> Option<Range<u32>> {
        (self.output_len > 0).then(|| self.q_addr.map(|a| a..a + self.output_len as u32)).flatten()
    }
}

impl PnDevice {
    /// The update time in milliseconds.
    pub fn cycle_ms(&self) -> f64 {
        self.send_clock_factor.max(1) as f64 * self.reduction_ratio.max(1) as f64 * 0.03125
    }

    pub fn subslots(&self) -> impl Iterator<Item = (&PnSlot, &PnSubslot)> {
        self.slots.iter().flat_map(|s| s.subslots.iter().map(move |ss| (s, ss)))
    }

    pub fn subslots_mut(&mut self) -> impl Iterator<Item = &mut PnSubslot> {
        self.slots.iter_mut().flat_map(|s| s.subslots.iter_mut())
    }

    pub fn input_bytes(&self) -> u32 {
        self.subslots().map(|(_, s)| s.input_len as u32).sum()
    }

    pub fn output_bytes(&self) -> u32 {
        self.subslots().map(|(_, s)| s.output_len as u32).sum()
    }
}

/// The bytes of the inputs and of the outputs that the Pi's own IO channels use.
pub fn onboard_bytes(io: &[IoChannel]) -> (Vec<Range<u32>>, Vec<Range<u32>>) {
    let (mut i, mut q) = (Vec::new(), Vec::new());
    for ch in io {
        for (a, _, _) in ch.addresses() {
            if let Ok(a) = a.parse::<Address>() {
                match a.area {
                    Area::I => i.push(a.byte_range()),
                    Area::Q => q.push(a.byte_range()),
                    Area::M => {}
                }
            }
        }
    }
    (i, q)
}

fn overlaps(a: &Range<u32>, b: &Range<u32>) -> bool {
    a.start < b.end && b.start < a.end
}

/// The first `len` free bytes from [`FIRST_FREE_BYTE`] on, avoiding `used`.
pub fn first_free(used: &[Range<u32>], len: u32) -> Option<u32> {
    if len == 0 {
        return None;
    }
    let mut at = FIRST_FREE_BYTE;
    while at + len <= AREA_SIZE {
        let want = at..at + len;
        match used.iter().filter(|u| overlaps(u, &want)).map(|u| u.end).max() {
            Some(end) => at = end,
            None => return Some(at),
        }
    }
    None
}

impl ProfinetConfig {
    /// The bytes the devices' submodules use, inputs and outputs, leaving out one device.
    pub fn used_bytes(&self, except: Option<usize>) -> (Vec<Range<u32>>, Vec<Range<u32>>) {
        let (mut i, mut q) = (Vec::new(), Vec::new());
        for (n, d) in self.devices.iter().enumerate() {
            if Some(n) == except {
                continue;
            }
            for (_, s) in d.subslots() {
                i.extend(s.input_range());
                q.extend(s.output_range());
            }
        }
        (i, q)
    }

    /// Gives every submodule of device `index` that has data but no address the first
    /// free bytes, around the Pi's own IO and the other devices. Returns whether all
    /// of them got one.
    pub fn assign_addresses(&mut self, index: usize, io: &[IoChannel]) -> bool {
        let (mut used_i, mut used_q) = onboard_bytes(io);
        let (oi, oq) = self.used_bytes(Some(index));
        used_i.extend(oi);
        used_q.extend(oq);
        let Some(d) = self.devices.get_mut(index) else { return true };
        // Those that keep their addresses first, so the new ones go around them.
        for s in d.subslots_mut() {
            used_i.extend(s.input_range());
            used_q.extend(s.output_range());
        }
        let mut all = true;
        for s in d.subslots_mut() {
            if s.input_len > 0 && s.i_addr.is_none() {
                s.i_addr = first_free(&used_i, s.input_len as u32);
                used_i.extend(s.input_range());
                all &= s.i_addr.is_some();
            }
            if s.output_len > 0 && s.q_addr.is_none() {
                s.q_addr = first_free(&used_q, s.output_len as u32);
                used_q.extend(s.output_range());
                all &= s.q_addr.is_some();
            }
            if s.input_len == 0 {
                s.i_addr = None;
            }
            if s.output_len == 0 {
                s.q_addr = None;
            }
        }
        all
    }

    /// Problems with the configuration: (where, what).
    pub fn check(&self, io: &[IoChannel]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut err = |w: String, m: String| out.push((w, m));
        if self.devices.len() > MAX_DEVICES {
            err("Profinet".into(), format!("{} devices; at most {MAX_DEVICES} are supported", self.devices.len()));
        }
        if self.interface.trim().is_empty() {
            err("Profinet".into(), "no network interface is set".into());
        }
        if let Err(e) = check_station_name(&self.station_name) {
            err("Profinet controller".into(), e);
        }
        let (onboard_i, onboard_q) = onboard_bytes(io);
        let mut used: Vec<(Area, Range<u32>, String)> = Vec::new();
        for (n, d) in self.devices.iter().enumerate() {
            let w = format!("Profinet device '{}'", d.station_name);
            if let Err(e) = check_station_name(&d.station_name) {
                err(w.clone(), e);
            }
            if d.station_name == self.station_name {
                err(w.clone(), "has the controller's name of station".into());
            }
            if self.devices[..n].iter().any(|o| o.station_name == d.station_name) {
                err(w.clone(), "name of station is used more than once".into());
            }
            if d.ip.is_unspecified() || d.ip.is_broadcast() || d.ip.is_multicast() {
                err(w.clone(), format!("{} is not a usable IP address", d.ip));
            } else if self.devices[..n].iter().any(|o| o.ip == d.ip) {
                err(w.clone(), format!("IP address {} is used more than once", d.ip));
            }
            if d.slots.is_empty() {
                err(w.clone(), "has no modules (open it in the Profinet editor)".into());
            }
            for (slot, s) in d.subslots() {
                let at = format!("{w}, slot {} subslot {:#x} ({})", slot.slot, s.subslot, s.name);
                for (area, len, addr, onboard) in
                    [(Area::I, s.input_len, s.i_addr, &onboard_i), (Area::Q, s.output_len, s.q_addr, &onboard_q)]
                {
                    if len == 0 {
                        continue;
                    }
                    let Some(a) = addr else {
                        err(at.clone(), format!("its {} have no address", if area == Area::I { "inputs" } else { "outputs" }));
                        continue;
                    };
                    let r = a..a + len as u32;
                    let p = if area == Area::I { "I" } else { "Q" };
                    if r.end > AREA_SIZE {
                        err(at.clone(), format!("%{p}B{a}..%{p}B{} is past the end of the process image (%{p}B{})", r.end - 1, AREA_SIZE - 1));
                        continue;
                    }
                    if onboard.iter().any(|o| overlaps(o, &r)) {
                        err(at.clone(), format!("%{p}B{a}..%{p}B{} overlaps the Pi's own IO", r.end - 1));
                    }
                    if let Some((_, _, other)) = used.iter().find(|(ar, ur, _)| *ar == area && overlaps(ur, &r)) {
                        err(at.clone(), format!("%{p}B{a}..%{p}B{} overlaps {other}", r.end - 1));
                    }
                    used.push((area, r, at.clone()));
                }
            }
        }
        out
    }
}

/// Checks a name of station: lower-case labels of letters, digits and '-', separated
/// by '.', each at most 63 long, 240 in all, not looking like an IP address.
pub fn check_station_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("the name of station is empty".into());
    }
    if name.len() > 240 {
        return Err("the name of station is longer than 240 characters".into());
    }
    if name.parse::<Ipv4Addr>().is_ok() || name.starts_with("port-") {
        return Err(format!("'{name}' is not allowed as a name of station"));
    }
    for label in name.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("'{name}': each part between dots must be 1 to 63 characters"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("'{name}': a part cannot start or end with '-'"));
        }
        if !label.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err(format!("'{name}': only lower-case letters, digits, '-' and '.' are allowed"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::IoMode;

    fn sub(subslot: u16, i: u16, o: u16) -> PnSubslot {
        PnSubslot {
            subslot,
            api: 0,
            ident: 1,
            name: format!("sub{subslot}"),
            input_len: i,
            output_len: o,
            i_addr: None,
            q_addr: None,
            records: vec![],
            inputs: vec![],
            outputs: vec![],
        }
    }

    fn device(name: &str, ip: [u8; 4], subs: Vec<PnSubslot>) -> PnDevice {
        PnDevice {
            station_name: name.into(),
            ip: Ipv4Addr::from(ip),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            gateway: Ipv4Addr::UNSPECIFIED,
            gsd: "x.xml".into(),
            dap_id: "dap".into(),
            type_name: "dap".into(),
            vendor_id: 1,
            device_id: 2,
            send_clock_factor: 32,
            reduction_ratio: 8,
            watchdog_factor: 3,
            rt_class: 2,
            entry: serde_json::Value::Null,
            slots: vec![PnSlot { slot: 1, module_ident: 5, module_id: "m".into(), name: "m".into(), subslots: subs }],
        }
    }

    #[test]
    fn names_of_station() {
        assert!(check_station_name("et200sp-1").is_ok());
        assert!(check_station_name("line1.drive-2").is_ok());
        assert!(check_station_name("Drive").is_err());
        assert!(check_station_name("-x").is_err());
        assert!(check_station_name("a..b").is_err());
        assert!(check_station_name("192.168.0.1").is_err());
        assert!(check_station_name("port-001").is_err());
        assert!(check_station_name("").is_err());
    }

    #[test]
    fn addresses_go_around_onboard_io_and_other_devices() {
        let io = vec![
            IoChannel::new(5, IoMode::DigitalOut),
            IoChannel::new(12, IoMode::PwmOut { freq_hz: 1000 }),
        ];
        let mut io = io;
        crate::io::assign_addresses(&mut io);
        let mut cfg = ProfinetConfig::default();
        cfg.devices.push(device("a", [192, 168, 0, 10], vec![sub(1, 4, 60), sub(2, 2, 2)]));
        cfg.devices.push(device("b", [192, 168, 0, 11], vec![sub(1, 4, 4)]));
        assert!(cfg.assign_addresses(0, &io));
        assert!(cfg.assign_addresses(1, &io));
        let a = &cfg.devices[0].slots[0].subslots;
        assert_eq!((a[0].i_addr, a[0].q_addr), (Some(4), Some(4)));
        // %QW64 is the PWM output: the next 2 output bytes go after it.
        assert_eq!((a[1].i_addr, a[1].q_addr), (Some(8), Some(66)));
        let b = &cfg.devices[1].slots[0].subslots[0];
        assert_eq!((b.i_addr, b.q_addr), (Some(10), Some(68)));
        assert!(cfg.check(&io).is_empty(), "{:?}", cfg.check(&io));
    }

    #[test]
    fn check_finds_overlaps_and_duplicates() {
        let mut cfg = ProfinetConfig::default();
        let mut s = sub(1, 4, 0);
        s.i_addr = Some(10);
        let mut t = sub(1, 2, 0);
        t.i_addr = Some(12);
        cfg.devices.push(device("a", [192, 168, 0, 10], vec![s]));
        cfg.devices.push(device("a", [192, 168, 0, 10], vec![t]));
        let msgs: Vec<String> = cfg.check(&[]).into_iter().map(|(_, m)| m).collect();
        assert!(msgs.iter().any(|m| m.contains("used more than once") && m.contains("name")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("IP address")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("overlaps")), "{msgs:?}");
    }

    #[test]
    fn full_area_gives_no_address() {
        let used = vec![FIRST_FREE_BYTE..FIRST_FREE_BYTE + 1, FIRST_FREE_BYTE + 1..AREA_SIZE - 2];
        assert_eq!(first_free(&used, 2), Some(AREA_SIZE - 2));
        assert_eq!(first_free(&used, 3), None);
    }
}
