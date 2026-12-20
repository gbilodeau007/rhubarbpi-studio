//! Profinet IO for the editor: the GSDML catalog, editing a device's modules with
//! the fieldlink crates, importing a FieldLink project, and making tags.
//!
//! A device keeps FieldLink's `DeviceEntry` (modules per slot, edited parameter
//! records) in `entry`; after every change it is resolved again against its GSDML
//! file into the `slots` the compiler uses. Addresses already given keep their
//! place; new submodules get the first free bytes.

use fieldlink_core::config::{DeviceConfig, DeviceEntry, SlotEntry, SubslotEntry};
use fieldlink_core::gsd::{DataItem, GsdFile};
use plc_core::address::Area;
use plc_core::profinet::{PnDevice, PnItem, PnRecord, PnSlot, PnSubslot, ProfinetConfig};
use plc_core::{Project, Tag};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

/// The GSDML file of FieldLink's simulated device, always in the catalog.
pub const SAMPLE_NAME: &str = "GSDML-V2.35-FieldLink-SimDevice-20261217.xml";
const SAMPLE_XML: &str = include_str!("../assets/GSDML-V2.35-FieldLink-SimDevice-20261217.xml");

/// Update times offered (ms), as reduction ratios of a 1 ms send clock.
pub const UPDATE_TIMES_MS: [u16; 10] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512];

/// Where RhubarbPi Studio keeps installed GSDML files.
pub fn library_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))?;
    Some(base.join("rhubarbpi-studio").join("gsdml"))
}

/// FieldLink's GSDML library, which the catalog also shows.
pub fn fieldlink_library_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.map(|b| b.join("FieldLink").join("gsd"))
}

#[derive(Default)]
pub struct Catalog {
    pub files: Vec<GsdFile>,
    /// Files that did not load.
    pub errors: Vec<String>,
}

impl Catalog {
    /// The sample, then RhubarbPi Studio's and FieldLink's libraries (a file name
    /// only once).
    pub fn load() -> Catalog {
        let mut c = Catalog::default();
        match GsdFile::parse(SAMPLE_XML, SAMPLE_NAME) {
            Ok(g) => c.files.push(g),
            Err(e) => c.errors.push(format!("built-in sample: {e}")),
        }
        for dir in [library_dir(), fieldlink_library_dir()].into_iter().flatten() {
            c.load_dir(&dir);
        }
        c
    }

    fn load_dir(&mut self, dir: &Path) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml"))).collect();
        paths.sort();
        for p in paths {
            match GsdFile::load(&p) {
                Ok(g) if !self.files.iter().any(|f| f.file_name == g.file_name) => self.files.push(g),
                Ok(_) => {}
                Err(e) => self.errors.push(format!("{}: {e}", p.display())),
            }
        }
    }

    pub fn file(&self, name: &str) -> Option<&GsdFile> {
        self.files.iter().find(|f| f.file_name == name)
    }

    /// Checks a GSDML file and copies it into the library; it is then in the catalog.
    pub fn install(&mut self, path: &Path) -> Result<String, String> {
        let g = GsdFile::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = library_dir().ok_or("no folder for the GSDML library")?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let dst = dir.join(&g.file_name);
        if dst != path {
            std::fs::copy(path, &dst).map_err(|e| format!("copy to {}: {e}", dst.display()))?;
        }
        let name = g.file_name.clone();
        self.files.retain(|f| f.file_name != name);
        self.files.push(g);
        Ok(name)
    }
}

/// FieldLink's description of a device, with the fields the editor shows taking
/// precedence over what `entry` holds.
pub fn entry_of(d: &PnDevice) -> DeviceEntry {
    let mut e: DeviceEntry = serde_json::from_value(d.entry.clone()).unwrap_or_else(|_| DeviceEntry {
        station_name: String::new(),
        ip: Ipv4Addr::UNSPECIFIED,
        netmask: Ipv4Addr::UNSPECIFIED,
        gateway: Ipv4Addr::UNSPECIFIED,
        gsd: String::new(),
        dap_id: String::new(),
        slots: Vec::new(),
        send_clock_factor: 32,
        reduction_ratio: 32,
        watchdog_factor: 10,
        rt_class: 2,
        records: Vec::new(),
    });
    e.station_name = d.station_name.clone();
    e.ip = d.ip;
    e.netmask = d.netmask;
    e.gateway = d.gateway;
    e.gsd = d.gsd.clone();
    e.dap_id = d.dap_id.clone();
    e.send_clock_factor = d.send_clock_factor;
    e.reduction_ratio = d.reduction_ratio;
    e.watchdog_factor = d.watchdog_factor;
    e.rt_class = d.rt_class;
    e
}

fn items(v: &[DataItem]) -> Vec<PnItem> {
    v.iter()
        .map(|i| PnItem {
            name: i.name.clone(),
            data_type: i.gsd_type.clone(),
            length: i.length as u16,
            bits: i.bits.iter().map(|b| (b.bit_offset, b.name.clone())).collect(),
        })
        .collect()
}

/// A device from an entry: resolved against the catalog.
pub fn from_entry(e: DeviceEntry, catalog: &Catalog) -> Result<PnDevice, String> {
    let mut d = PnDevice {
        station_name: e.station_name.clone(),
        ip: e.ip,
        netmask: e.netmask,
        gateway: e.gateway,
        gsd: e.gsd.clone(),
        dap_id: e.dap_id.clone(),
        type_name: String::new(),
        vendor_id: 0,
        device_id: 0,
        send_clock_factor: e.send_clock_factor,
        reduction_ratio: e.reduction_ratio,
        watchdog_factor: e.watchdog_factor,
        rt_class: e.rt_class,
        entry: serde_json::to_value(&e).map_err(|x| x.to_string())?,
        slots: Vec::new(),
    };
    resolve(&mut d, catalog)?;
    Ok(d)
}

/// A new device of a device access point, with the modules the GSDML plugs by default.
pub fn new_device(gsd: &GsdFile, dap_id: &str, station_name: &str, ip: Ipv4Addr, catalog: &Catalog) -> Result<PnDevice, String> {
    let mut e = DeviceEntry::new(gsd, dap_id, station_name, ip);
    // 8 ms: a safe update time for a Pi.
    e.send_clock_factor = 32;
    e.reduction_ratio = 8;
    e.watchdog_factor = 3;
    from_entry(e, catalog)
}

/// Resolves the device's entry again (after a change) into its slots, keeping the
/// addresses of the submodules that stay.
pub fn resolve(d: &mut PnDevice, catalog: &Catalog) -> Result<(), String> {
    let e = entry_of(d);
    let gsd = catalog.file(&e.gsd).ok_or_else(|| format!("the GSDML file {} is not installed", e.gsd))?;
    let dap = gsd.dap(&e.dap_id).ok_or_else(|| format!("{} has no device access point {}", e.gsd, e.dap_id))?;
    let cfg = DeviceConfig::resolve(&e, std::slice::from_ref(gsd)).map_err(|x| format!("{x:#}"))?;
    let module_id = |slot: u16| if slot == dap.fixed_in_slot { dap.id.clone() } else { e.slots.iter().find(|s| s.slot == slot).map_or(String::new(), |s| s.module_id.clone()) };
    let old_at = |slot: u16, ss: &fieldlink_core::config::SubslotCfg| {
        d.slots
            .iter()
            .find(|s| s.slot == slot)
            .and_then(|s| s.subslots.iter().find(|o| o.subslot == ss.subslot && o.ident == ss.ident))
            .filter(|o| o.input_len as usize == ss.input_len && o.output_len as usize == ss.output_len)
            .map(|o| (o.i_addr, o.q_addr))
    };
    let slots = cfg
        .slots
        .iter()
        .map(|s| PnSlot {
            slot: s.slot,
            module_ident: s.module_ident,
            module_id: module_id(s.slot),
            name: s.name.clone(),
            subslots: s
                .subslots
                .iter()
                .map(|ss| {
                    let (i_addr, q_addr) = old_at(s.slot, ss).unwrap_or((None, None));
                    PnSubslot {
                        subslot: ss.subslot,
                        api: ss.api,
                        ident: ss.ident,
                        name: ss.name.clone(),
                        input_len: ss.input_len as u16,
                        output_len: ss.output_len as u16,
                        i_addr,
                        q_addr,
                        records: ss.records.iter().map(|(index, data)| PnRecord { index: *index, data: data.clone() }).collect(),
                        inputs: items(&ss.inputs),
                        outputs: items(&ss.outputs),
                    }
                })
                .collect(),
        })
        .collect();
    d.slots = slots;
    d.type_name = cfg.type_name;
    d.vendor_id = cfg.vendor_id;
    d.device_id = cfg.device_id;
    d.entry = serde_json::to_value(&e).map_err(|x| x.to_string())?;
    Ok(())
}

/// Resolves device `index` again and gives its new submodules addresses.
pub fn update(pn: &mut ProfinetConfig, index: usize, io: &[plc_core::io::IoChannel], catalog: &Catalog) -> Result<(), String> {
    let d = pn.devices.get_mut(index).ok_or("no such device")?;
    resolve(d, catalog)?;
    if !pn.assign_addresses(index, io) {
        return Err("the process image is full: some submodules have no address".into());
    }
    Ok(())
}

/// The slots of the device's access point that take modules, and the modules each
/// one allows.
pub fn slot_choices<'a>(gsd: &'a GsdFile, dap_id: &str) -> Vec<(u16, Vec<&'a fieldlink_core::gsd::Module>)> {
    let Some(dap) = gsd.dap(dap_id) else { return Vec::new() };
    dap.physical_slots
        .iter()
        .copied()
        .filter(|&s| s != dap.fixed_in_slot)
        .map(|s| {
            let ms = dap
                .useable_modules
                .iter()
                .filter(|r| r.allowed_in_slots.is_empty() || r.allowed_in_slots.contains(&s))
                .filter_map(|r| gsd.module(&r.target))
                .collect();
            (s, ms)
        })
        .collect()
}

/// Plugs `module_id` (or nothing) into a slot of the device's entry.
pub fn plug(d: &mut PnDevice, gsd: &GsdFile, slot: u16, module_id: Option<&str>) {
    let mut e = entry_of(d);
    e.plug_module(gsd, slot, module_id);
    d.entry = serde_json::to_value(&e).unwrap_or_default();
    // A new module in the slot: its submodules get new addresses.
    if let Some(s) = d.slots.iter_mut().find(|s| s.slot == slot) {
        s.subslots.clear();
    }
}

/// Chooses the submodule of a selectable subslot (e.g. a drive telegram).
pub fn choose_submodule(d: &mut PnDevice, slot: u16, subslot: u16, submodule_id: Option<&str>) {
    let mut e = entry_of(d);
    e.plug_submodule(slot, subslot, submodule_id);
    d.entry = serde_json::to_value(&e).unwrap_or_default();
}

/// The modules plugged per slot, and the chosen submodules, as the entry has them.
pub fn plugged(d: &PnDevice) -> Vec<SlotEntry> {
    entry_of(d).slots
}

/// The submodule chosen in a selectable subslot.
pub fn chosen(d: &PnDevice, slot: u16, subslot: u16) -> Option<String> {
    entry_of(d).slots.iter().find(|s| s.slot == slot).and_then(|s| s.subslots.iter().find(|x| x.subslot == subslot)).map(|x: &SubslotEntry| x.submodule_id.clone())
}

/// Reads a FieldLink project: its controller name and devices, resolved against the
/// catalog. Devices whose GSDML file is not installed are reported, not imported.
pub fn import_flproj(path: &Path, catalog: &Catalog) -> Result<(String, Vec<PnDevice>, Vec<String>), String> {
    let fl = fieldlink_core::Project::load(path).map_err(|e| format!("{}: {e:#}", path.display()))?;
    let mut devices = Vec::new();
    let mut problems = Vec::new();
    for e in fl.devices {
        let name = e.station_name.clone();
        match from_entry(e, catalog) {
            Ok(d) => devices.push(d),
            Err(x) => problems.push(format!("{name}: {x}")),
        }
    }
    Ok((fl.controller_name, devices, problems))
}

/// A tag name from a station name and an item name: letters, digits and '_'.
fn tag_name(station: &str, item: &str) -> String {
    let mut s: String = format!("{station}_{item}").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim_matches('_').to_string();
    if s.starts_with(|c: char| c.is_ascii_digit()) { format!("PN_{s}") } else { s }
}

/// Adds a tag for every data item of device `index` that has a PLC type and no tag at
/// its address yet. Returns how many were added.
pub fn make_tags(p: &mut Project, index: usize) -> usize {
    let Some(d) = p.profinet.as_ref().and_then(|pn| pn.devices.get(index)).cloned() else { return 0 };
    let mut added = 0;
    for (slot, ss) in d.subslots() {
        for (area, base, list) in [(Area::I, ss.i_addr, &ss.inputs), (Area::Q, ss.q_addr, &ss.outputs)] {
            let Some(base) = base else { continue };
            let mut at = base;
            for item in list {
                if let (Some(ty), Some(addr)) = (item.plc_type(), item.address(area, at)) {
                    let used = p.tags.iter().any(|t| t.address.eq_ignore_ascii_case(&addr));
                    if !used {
                        let mut name = tag_name(&d.station_name, &item.name);
                        let base_name = name.clone();
                        let mut n = 2;
                        while p.tags.iter().any(|t| t.name.eq_ignore_ascii_case(&name)) {
                            name = format!("{base_name}_{n}");
                            n += 1;
                        }
                        let comment = format!("{} slot {} {} ({})", d.station_name, slot.slot, ss.name, item.data_type);
                        p.tags.push(Tag { name, data_type: ty.into(), address: addr, retain: false, comment });
                        added += 1;
                    }
                }
                at += item.length as u32;
            }
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let mut c = Catalog::default();
        c.files.push(GsdFile::parse(SAMPLE_XML, SAMPLE_NAME).unwrap());
        c
    }

    #[test]
    fn add_plug_and_address() {
        let c = catalog();
        let gsd = c.file(SAMPLE_NAME).unwrap();
        let mut p = Project::new("pn", plc_core::io::Device::RaspberryPi4);
        let mut pn = ProfinetConfig::default();
        pn.devices.push(new_device(gsd, "DAP_1", "sim-dev-1", Ipv4Addr::new(192, 168, 0, 10), &c).unwrap());
        update(&mut pn, 0, &p.io, &c).unwrap();
        let slots = slot_choices(gsd, "DAP_1");
        assert!(!slots.is_empty());
        let (s1, ms) = &slots[0];
        assert!(ms.iter().any(|m| m.id == "IDM_DO16"), "{:?}", ms.iter().map(|m| &m.id).collect::<Vec<_>>());
        plug(&mut pn.devices[0], gsd, *s1, Some("IDM_DO16"));
        plug(&mut pn.devices[0], gsd, s1 + 1, Some("IDM_AO4"));
        update(&mut pn, 0, &p.io, &c).unwrap();
        let d = &pn.devices[0];
        let do16 = d.slots.iter().find(|s| s.module_id == "IDM_DO16").unwrap();
        let q = do16.subslots.iter().find(|s| s.output_len > 0).unwrap();
        assert_eq!(q.q_addr, Some(plc_core::profinet::FIRST_FREE_BYTE));
        let ao4 = d.slots.iter().find(|s| s.module_id == "IDM_AO4").unwrap();
        let ao = ao4.subslots.iter().find(|s| s.output_len > 0).unwrap();
        assert_eq!(ao.q_addr, Some(plc_core::profinet::FIRST_FREE_BYTE + q.output_len as u32));
        assert!(!ao.records.is_empty(), "AO4 has a parameter record");

        // Unplugging DO16 keeps AO4 where it is.
        let at = ao.q_addr;
        plug(&mut pn.devices[0], gsd, *s1, None);
        update(&mut pn, 0, &p.io, &c).unwrap();
        let ao4 = pn.devices[0].slots.iter().find(|s| s.module_id == "IDM_AO4").unwrap();
        assert_eq!(ao4.subslots.iter().find(|s| s.output_len > 0).unwrap().q_addr, at);
        assert!(pn.check(&p.io).is_empty(), "{:?}", pn.check(&p.io));

        // Tags for the data items, once.
        p.profinet = Some(pn);
        let n = make_tags(&mut p, 0);
        assert!(n > 0);
        assert_eq!(make_tags(&mut p, 0), 0);
        assert!(p.tags.iter().all(|t| plc_core::types::is_identifier(&t.name)), "{:?}", p.tags);
        let diags = plc_core::validate::check(&p);
        assert!(diags.iter().all(|d| d.severity != plc_core::validate::Severity::Error), "{diags:?}");
    }

    #[test]
    fn imports_a_fieldlink_project() {
        let c = catalog();
        let gsd = c.file(SAMPLE_NAME).unwrap();
        let mut e = DeviceEntry::new(gsd, "DAP_1", "io-1", Ipv4Addr::new(192, 168, 0, 30));
        e.slots = vec![SlotEntry::new(1, "IDM_DI16")];
        let mut missing = e.clone();
        missing.station_name = "other".into();
        missing.gsd = "GSDML-missing.xml".into();
        let fl = fieldlink_core::Project { name: "plant".into(), gsd_files: vec![], devices: vec![e, missing], controller_name: "fl-ctrl".into(), trend: Default::default() };
        let dir = std::env::temp_dir().join(format!("rhubarbpi-pn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plant.flproj");
        fl.save(&path).unwrap();
        let (ctrl, devs, problems) = import_flproj(&path, &c).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(ctrl, "fl-ctrl");
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].station_name, "io-1");
        assert!(devs[0].slots.iter().any(|s| s.module_id == "IDM_DI16"));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("not installed"));
    }

    #[test]
    fn tag_names() {
        assert_eq!(tag_name("drive-1", "Status word 1"), "drive_1_Status_word_1");
        assert_eq!(tag_name("1x", "a"), "PN_1x_a");
    }
}
