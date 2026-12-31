//! The GSD (GSDML) file of a program's PROFINET device (TPO_Profinet), for the
//! engineering tool of the controller it belongs to.

use plc_core::project::Project;
use plc_profinet::gsd::{ids_missing, Gsd, Item, Module};

/// A number of a manufacturer or device as typed: 0x012A or 16#012A, or decimal.
/// An empty text is none; `Err` is something else.
pub fn parse_id(text: &str) -> Result<Option<u16>, ()> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let hex = ["0x", "0X", "16#"].iter().find_map(|p| t.strip_prefix(p));
    let n = match hex {
        Some(h) => u16::from_str_radix(h, 16),
        None => t.parse(),
    };
    n.ok().filter(|n| *n != 0).map(Some).ok_or(())
}

/// Today where the PLC is.
fn today(p: &Project) -> (i32, u32, u32) {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    plc_core::datetime::civil_from_days((s + p.clock.utc_offset_min as i64 * 60).div_euclid(86_400))
}

/// The file's name and text, or why there is none.
pub fn export(p: &Project) -> Result<(String, String), String> {
    let b = p.pn_device_objects().into_iter().next().ok_or("the program has no PROFINET device")?;
    let plc_core::project::BlockKind::Db(db) = &b.kind else { return Err("the program has no PROFINET device".into()) };
    let cfg = db.pn_device().cloned().unwrap_or_default();
    if let Some(why) = ids_missing(cfg.vendor_id.unwrap_or(0), cfg.device_id.unwrap_or(0)) {
        return Err(format!("No GSD file: {why}. Enter the numbers you have from PROFIBUS & PROFINET International."));
    }
    let c = plc_compiler::compile(p).map_err(|e| e.first().map_or("the program has errors".to_string(), |e| format!("the program has errors: {} {}", e.detail, e.message)))?;
    let d = plc_compiler::pn_device(p, &c)?.ok_or("the program has no PROFINET device")?;
    let module = |setting: &str, data: &plc_vm::pndev::Data, values: Vec<plc_compiler::PnValue>, send: bool| {
        let db = Project::start_value(b, setting).and_then(|n| n.parse().ok()).and_then(|n| p.db_by_number(n))?;
        (data.len > 0).then(|| Module {
            ident: data.ident(send),
            len: data.len,
            name: db.name.clone(),
            items: values.into_iter().map(|v| Item { name: v.name, data_type: v.data_type }).collect(),
        })
    };
    let gsd = Gsd {
        vendor_id: d.device.vendor_id,
        device_id: d.device.device_id,
        vendor_name: cfg.vendor_name,
        product: d.device.product.clone(),
        program: p.name.clone(),
        date: today(p),
        send: module("SendDB", &d.device.send, d.send, true),
        recv: module("RecvDB", &d.device.recv, d.recv, false),
    };
    if gsd.send.is_none() && gsd.recv.is_none() {
        return Err("No GSD file: neither SendDB nor RecvDB is set, so there is no data to describe.".into());
    }
    Ok((gsd.file_name(), gsd.xml()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fieldlink_core::gsd::GsdFile;
    use plc_core::project::{BlockKind, DataBlock, StartValue, VarDecl};

    fn project() -> Project {
        let mut p = Project::new("Line 1", plc_core::io::Device::RaspberryPi4);
        let var = |n: &str, t: &str| VarDecl { name: n.into(), data_type: t.into(), ..Default::default() };
        p.add_block("ToPlc", 10, BlockKind::Db(DataBlock::Global { vars: vec![var("ready", "Bool"), var("speed", "Real"), var("counts", "Array[1..2] of Int")] }));
        p.add_block("FromPlc", 11, BlockKind::Db(DataBlock::Global { vars: vec![var("setpoint", "DInt"), var("mode", "USInt")] }));
        let mut db = DataBlock::instance("TPO_Profinet");
        if let DataBlock::Instance { start, .. } = &mut db {
            *start = vec![StartValue { name: "SendDB".into(), value: "10".into() }, StartValue { name: "RecvDB".into(), value: "11".into() }];
        }
        p.add_block("PNDevice_1", 12, BlockKind::Db(db));
        p
    }

    fn set_ids(p: &mut Project, v: Option<u16>, d: Option<u16>) {
        for b in &mut p.blocks {
            if let BlockKind::Db(DataBlock::Instance { pndev: Some(c), .. }) = &mut b.kind {
                (c.vendor_id, c.device_id) = (v, d);
            }
        }
    }

    #[test]
    fn numbers_as_typed() {
        assert_eq!(parse_id(" "), Ok(None));
        assert_eq!(parse_id("0x01fE"), Ok(Some(0x1FE)));
        assert_eq!(parse_id("16#10"), Ok(Some(16)));
        assert_eq!(parse_id("10"), Ok(Some(10)));
        for bad in ["0", "0x0", "1FE", "70000", "-1", "0x"] {
            assert_eq!(parse_id(bad), Err(()), "{bad}");
        }
    }

    #[test]
    fn the_file_of_a_program() {
        let mut p = project();
        // Nobody's number is filled in.
        let e = export(&p).unwrap_err();
        assert!(e.contains("the vendor ID and the device ID are not set"), "{e}");
        set_ids(&mut p, Some(0x7001), None);
        assert!(export(&p).unwrap_err().contains("the device ID is not set"));
        set_ids(&mut p, Some(0x7001), Some(2));
        let (name, xml) = export(&p).unwrap();
        assert!(name.starts_with("GSDML-V2.35-Vendor_0x7001-RhubarbPi-20"), "{name}");
        let f = GsdFile::parse(&xml, &name).unwrap();
        assert_eq!((f.vendor_id, f.device_id), (0x7001, 2));
        let cfg = fieldlink_core::config::DeviceConfig::resolve(
            &fieldlink_core::config::DeviceEntry::new(&f, "IDD_1", "rhubarbpi", std::net::Ipv4Addr::new(10, 0, 0, 5)),
            std::slice::from_ref(&f),
        )
        .unwrap();
        // The items cover the data without gaps, and are what the compiler laid out.
        let c = plc_compiler::compile(&p).ok().unwrap();
        let d = plc_compiler::pn_device(&p, &c).unwrap().unwrap().device;
        let (send, recv) = (&cfg.slots[1].subslots[0], &cfg.slots[2].subslots[0]);
        assert_eq!((send.input_len as u32, send.ident), (d.send.len, d.send.ident(true)));
        assert_eq!((recv.output_len as u32, recv.ident), (d.recv.len, d.recv.ident(false)));
        let names: Vec<_> = send.inputs.iter().map(|i| i.name.as_str()).filter(|n| *n != "(unused)").collect();
        assert_eq!(names, ["ToPlc.ready", "ToPlc.speed", "ToPlc.counts[1]", "ToPlc.counts[2]"]);
        assert_eq!(d.send.swap, [(4, 4), (8, 2), (10, 2)]);
    }
}
