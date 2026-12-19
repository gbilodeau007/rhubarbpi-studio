//! Runtime firmware updates from the IDE: checking the file the user picked, and
//! finding a Pico's bootloader drive (RPI-RP2 / RP2350) to copy a UF2 file to.

use plc_core::io::Device;
use std::path::{Path, PathBuf};

/// The runtime version in a device's name ("RhubarbPi Studio runtime 0.4.0 for …").
pub fn runtime_version(runtime: &str) -> Option<(u32, u32, u32)> {
    let rest = runtime.split("runtime ").nth(1)?;
    let v = rest.split_whitespace().next()?;
    let mut it = v.split('.').map(|n| n.parse::<u32>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// Whether the runtime knows the requests added in 0.4 (set clock, bootloader,
/// firmware transfer). Older ones never answer an unknown request.
pub fn knows_v04_requests(runtime: &str) -> bool {
    runtime_version(runtime).is_some_and(|v| v >= (0, 4, 0))
}

/// The chip a UF2 file is for, by its family id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chip {
    Rp2040,
    Rp2350,
}

impl Chip {
    pub fn of(device: Device) -> Option<Chip> {
        match device {
            Device::Pico | Device::PicoW => Some(Chip::Rp2040),
            Device::Pico2 | Device::Pico2W => Some(Chip::Rp2350),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Chip::Rp2040 => "RP2040",
            Chip::Rp2350 => "RP2350",
        }
    }
}

const UF2_MAGIC: [u32; 2] = [0x0A32_4655, 0x9E5D_5157];
const UF2_END: u32 = 0x0AB1_6F30;
const FAMILY_RP2040: u32 = 0xE48B_FF56;
/// RP2350 Arm secure, absolute and data families.
const FAMILY_RP2350: [u32; 4] = [0xE48B_FF59, 0xE48B_FF57, 0xE48B_FF58, 0xE48B_FF5A];

/// Checks a UF2 file for the project's device. Returns what it is, for the log.
pub fn check_uf2(bytes: &[u8], device: Device) -> Result<String, String> {
    let want = Chip::of(device).ok_or_else(|| format!("the {} takes no UF2 file", device.label()))?;
    if bytes.is_empty() || !bytes.len().is_multiple_of(512) {
        return Err("this is not a UF2 file".into());
    }
    let word = |b: &[u8], i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
    let mut chip = None;
    let mut pages: Vec<(u32, &[u8])> = Vec::new();
    for block in bytes.chunks(512) {
        if word(block, 0) != UF2_MAGIC[0] || word(block, 1) != UF2_MAGIC[1] || word(block, 127) != UF2_END {
            return Err("this is not a UF2 file (bad block)".into());
        }
        let (flags, addr, len, family) = (word(block, 2), word(block, 3), word(block, 4) as usize, word(block, 7));
        if flags & 0x2000 != 0 {
            let c = if family == FAMILY_RP2040 {
                Chip::Rp2040
            } else if FAMILY_RP2350.contains(&family) {
                Chip::Rp2350
            } else {
                return Err(format!("this UF2 file is for another kind of board (family {family:#010X})"));
            };
            chip.get_or_insert(c);
        }
        if len <= 476 {
            pages.push((addr, &block[32..32 + len]));
        }
    }
    let chip = chip.ok_or("this UF2 file doesn't say which chip it is for")?;
    if chip != want {
        return Err(format!("this firmware is for an {} board, but the project's device is the {} ({})", chip.name(), device.label(), want.name()));
    }
    // The runtime's name is in the image; it tells a Pico from a Pico W.
    pages.sort_by_key(|p| p.0);
    let image: Vec<u8> = pages.iter().flat_map(|p| p.1.iter().copied()).collect();
    let has = |s: &str| image.windows(s.len()).any(|w| w == s.as_bytes());
    if !has("RhubarbPi Studio runtime") {
        return Err("this UF2 file is not RhubarbPi Studio firmware".into());
    }
    if !has(device.label()) {
        let other = Device::ALL.into_iter().filter(|d| Chip::of(*d).is_some()).find(|d| has(d.label()));
        return Err(match other {
            Some(o) => format!("this firmware is for the {}, but the project's device is the {}", o.label(), device.label()),
            None => format!("this firmware is not for the {}", device.label()),
        });
    }
    Ok(format!("{} firmware, {} KiB", device.label(), image.len() / 1024))
}

/// Checks a Raspberry Pi runtime program. Returns its CPU, for the log.
pub fn check_pi_runtime(bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.len() < 64 || !bytes.starts_with(b"\x7fELF") {
        return Err("this is not a Raspberry Pi runtime (not a Linux program)".into());
    }
    if !bytes.windows(24).any(|w| w == b"RhubarbPi Studio runtime") {
        return Err("this program is not the RhubarbPi Studio runtime".into());
    }
    match u16::from_le_bytes([bytes[18], bytes[19]]) {
        183 => Ok("64-bit ARM (aarch64)"),
        40 => Ok("32-bit ARM (armv7)"),
        62 => Ok("x86_64 (for testing on a PC)"),
        _ => Err("this runtime is built for a CPU a Raspberry Pi doesn't have".into()),
    }
}

/// Folders where a removable drive may be mounted.
fn mount_points() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let mut add_children = |dir: &Path| {
        if let Ok(rd) = std::fs::read_dir(dir) {
            v.extend(rd.flatten().map(|e| e.path()));
        }
    };
    if cfg!(windows) {
        return ('D'..='Z').map(|c| PathBuf::from(format!("{c}:\\"))).collect();
    }
    if cfg!(target_os = "macos") {
        add_children(Path::new("/Volumes"));
        return v;
    }
    let user = std::env::var("USER").unwrap_or_default();
    for base in ["/media", "/run/media", "/mnt"] {
        add_children(&Path::new(base).join(&user));
        add_children(Path::new(base));
    }
    v
}

/// A Pico's bootloader drive, if one is mounted: its folder and chip.
pub fn find_bootloader_drive() -> Option<(PathBuf, Chip)> {
    mount_points().into_iter().find_map(|dir| {
        let info = std::fs::read_to_string(dir.join("INFO_UF2.TXT")).ok()?;
        let chip = if info.contains("RP2350") {
            Chip::Rp2350
        } else if info.contains("RP2040") || info.contains("RPI-RP2") {
            Chip::Rp2040
        } else {
            return None;
        };
        Some((dir, chip))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uf2(family: u32, payload: &[u8]) -> Vec<u8> {
        let pages: Vec<&[u8]> = payload.chunks(256).collect();
        let mut out = Vec::new();
        for (n, page) in pages.iter().enumerate() {
            let mut b = Vec::new();
            for w in [UF2_MAGIC[0], UF2_MAGIC[1], 0x2000, 0x1000_0000 + 256 * n as u32, 256, n as u32, pages.len() as u32, family] {
                b.extend(w.to_le_bytes());
            }
            let mut data = page.to_vec();
            data.resize(476, 0);
            b.extend(data);
            b.extend(UF2_END.to_le_bytes());
            out.extend(b);
        }
        out
    }

    #[test]
    fn versions() {
        assert_eq!(runtime_version("RhubarbPi Studio runtime 0.3.1 for Raspberry Pi Pico W (RP2040) · Wi-Fi: on"), Some((0, 3, 1)));
        assert!(!knows_v04_requests("RhubarbPi Studio runtime 0.3.1 for Raspberry Pi"));
        assert!(knows_v04_requests("RhubarbPi Studio runtime 0.4.0 for Raspberry Pi"));
        assert!(!knows_v04_requests("something else"));
    }

    #[test]
    fn uf2_files_are_checked_against_the_device() {
        // The name straddles a 256-byte page, as it may in a real image.
        let mut payload = vec![0u8; 250];
        payload.extend(b"RhubarbPi Studio runtime 0.4.0 for Raspberry Pi Pico W (RP2040)");
        payload.resize(700, 0);
        let w = uf2(FAMILY_RP2040, &payload);
        assert!(check_uf2(&w, Device::PicoW).is_ok(), "{:?}", check_uf2(&w, Device::PicoW));
        assert!(check_uf2(&w, Device::Pico).unwrap_err().contains("for the Raspberry Pi Pico W"));
        assert!(check_uf2(&w, Device::Pico2W).unwrap_err().contains("RP2040 board"));
        assert!(check_uf2(&uf2(0x1234_5678, &payload), Device::PicoW).unwrap_err().contains("another kind of board"));
        assert!(check_uf2(&uf2(FAMILY_RP2040, &[1; 600]), Device::Pico).unwrap_err().contains("not RhubarbPi"));
        assert!(check_uf2(b"hello", Device::Pico).is_err());
        assert!(check_uf2(&w, Device::RaspberryPi4).is_err());
    }

    #[test]
    fn pi_runtimes_are_checked() {
        let mut elf = b"\x7fELF".to_vec();
        elf.resize(64, 0);
        elf[18] = 183;
        elf.extend(b"RhubarbPi Studio runtime 0.4.0");
        assert_eq!(check_pi_runtime(&elf), Ok("64-bit ARM (aarch64)"));
        elf[18] = 3;
        assert!(check_pi_runtime(&elf).is_err());
        assert!(check_pi_runtime(b"#!/bin/sh").is_err());
    }
}
