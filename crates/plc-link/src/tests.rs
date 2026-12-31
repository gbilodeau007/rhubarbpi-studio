//! A client and a server talking through an in-memory pipe.

use crate::client::Client;
use crate::frame::Decoder;
use crate::msg::*;
use crate::server::{Config, Server, Storage};
use plc_vm::image::{Family, Image};
use plc_vm::runtime::NoGpio;
use plc_vm::*;
use plc_vm::Ty;
use std::cell::RefCell;
use std::io::{self, Read, Write};
use std::rc::Rc;
use std::string::{String, ToString};
use std::vec;
use std::vec::Vec;

#[derive(Default)]
struct Mem {
    image: Option<Vec<u8>>,
    run: bool,
    source: Option<(u32, Vec<u8>)>,
    max_source: u32,
}

#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Mem>>);

impl Storage for Shared {
    fn load(&mut self) -> Option<Vec<u8>> {
        self.0.borrow().image.clone()
    }
    fn save(&mut self, image: &[u8]) -> Result<(), String> {
        self.0.borrow_mut().image = Some(image.to_vec());
        Ok(())
    }
    fn erase(&mut self) {
        self.0.borrow_mut().image = None;
    }
    fn run_on_boot(&mut self) -> bool {
        self.0.borrow().run
    }
    fn set_run_on_boot(&mut self, run: bool) {
        self.0.borrow_mut().run = run;
    }
    fn max_source(&self) -> u32 {
        self.0.borrow().max_source
    }
    fn load_source(&mut self) -> Option<(u32, Vec<u8>)> {
        self.0.borrow().source.clone()
    }
    fn save_source(&mut self, program: u32, source: &[u8]) -> Result<(), String> {
        self.0.borrow_mut().source = Some((program, source.to_vec()));
        Ok(())
    }
    fn erase_source(&mut self) {
        self.0.borrow_mut().source = None;
    }
}

fn clock() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros() as u64 % 1_000_000_000_000
}

fn server(storage: Shared) -> Server<NoGpio, Shared> {
    let cfg = Config { family: Family::Pico, runtime: "test".into(), max_image: 64 * 1024, max_mem: 64 * 1024, clock, budget: plc_vm::plc::DEFAULT_BUDGET, sample_capacity: 100, firmware: crate::server::FirmwareUpdate::None };
    Server::new(NoGpio, storage, cfg)
}

/// The "wire": the client writes requests, which the server answers immediately.
struct Loop {
    server: Server<NoGpio, Shared>,
    dec: Decoder,
    out: Vec<u8>,
}

impl Write for Loop {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for &b in buf {
            if let Some(p) = self.dec.push(b) {
                let answer = self.server.handle(&p);
                self.out.extend(crate::frame::encode(&answer));
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Loop {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.out.len().min(buf.len());
        if n == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        buf[..n].copy_from_slice(&self.out[..n]);
        self.out.drain(..n);
        Ok(n)
    }
}

/// %MW0 := %MW0 + 1 every cycle.
fn counter_image(family: Family, size_pad: usize) -> Vec<u8> {
    let mw0 = layout::M_START * 8;
    let code = vec![Op::Load(Ty::I16, Base::Abs, mw0), Op::PushI(1), Op::AddI, Op::Wrap(Ty::I16), Op::Store(Ty::I16, Base::Abs, mw0), Op::Ret];
    let stack_base = layout::DB_START + size_pad as u32;
    let program = Program {
        code,
        functions: vec![Function { entry: 0, frame_size: 0 }],
        tasks: vec![Task { kind: TaskKind::Cycle, func: 0, number: 1 }],
        init_image: vec![0; stack_base as usize],
        retain: vec![],
        stack_base,
        mem_size: stack_base + 1024,
        trace_slots: 0,
    };
    Image { name: "counter".into(), family, device: "test".into(), io: vec![], program, web: None, opcua: None, modbus_server: None, modbus_clients: vec![], logix_clients: vec![], csv: vec![], rtu_masters: vec![], rtu_slaves: vec![], enip: None, pndev: None, profinet: None }.encode()
}

#[test]
fn download_start_read_and_reboot() {
    let storage = Shared::default();
    let mut c = Client::new(Loop { server: server(storage.clone()), dec: Decoder::new(), out: vec![] });
    let info = c.hello().unwrap();
    assert_eq!(info.family, 1);
    assert_eq!(c.status().unwrap().state, PlcState::NoProgram);
    assert!(c.ok(&Request::Start { warm: false }).is_err());

    // Large enough to need several chunks.
    let image = counter_image(Family::Pico, 6000);
    let mut chunks = 0;
    c.download(&image, |_, _| chunks += 1).unwrap();
    assert!(chunks >= 4);
    let s = c.status().unwrap();
    assert_eq!(s.state, PlcState::Stop);
    assert_eq!(s.program.unwrap().id, plc_vm::image::checksum(&image));

    c.ok(&Request::Start { warm: false }).unwrap();
    assert!(storage.0.borrow().run, "remembers RUN for power-on");
    for _ in 0..3 {
        c.io_mut().server.poll();
        std::thread::sleep(std::time::Duration::from_millis(12));
    }
    let mw0 = c.data(&Request::Read { addr: layout::M_START, len: 2 }).unwrap();
    assert!(i16::from_le_bytes([mw0[0], mw0[1]]) >= 2);
    c.ok(&Request::Write { addr: layout::M_START, data: vec![0x39, 0x05] }).unwrap();
    assert_eq!(c.data(&Request::Read { addr: layout::M_START, len: 2 }).unwrap(), vec![0x39, 0x05]);
    assert!(c.data(&Request::Read { addr: 10_000_000, len: 2 }).is_err());

    // Power cycle: the stored program comes back in RUN.
    let again = server(storage.clone());
    assert_eq!(again.status().state, PlcState::Run);
}

#[test]
fn rejects_wrong_family_and_bad_images_without_stopping() {
    let storage = Shared::default();
    let mut c = Client::new(Loop { server: server(storage.clone()), dec: Decoder::new(), out: vec![] });
    c.download(&counter_image(Family::Pico, 0), |_, _| {}).unwrap();
    c.ok(&Request::Start { warm: false }).unwrap();

    let e = c.download(&counter_image(Family::RaspberryPi, 0), |_, _| {}).unwrap_err();
    assert!(e.to_string().contains("built for"), "{e}");

    let mut bad = counter_image(Family::Pico, 0);
    let n = bad.len();
    bad[n / 2] ^= 0xFF;
    let e = c.download(&bad, |_, _| {}).unwrap_err();
    assert!(e.to_string().contains("checksum"), "{e}");
    assert_eq!(c.status().unwrap().state, PlcState::Run, "a rejected image does not stop the PLC");
}

#[test]
fn writes_values_and_records_samples() {
    let storage = Shared::default();
    let mut c = Client::new(Loop { server: server(storage.clone()), dec: Decoder::new(), out: vec![] });
    c.download(&counter_image(Family::Pico, 0), |_, _| {}).unwrap();
    let mw0 = layout::M_START * 8;
    c.ok(&Request::WriteValue { addr: mw0, ty: Ty::I16, value: (-5i64) as u64 }).unwrap();
    // A bit write leaves the other bits of the byte alone.
    c.ok(&Request::WriteValue { addr: mw0 + 8 + 3, ty: Ty::Bool, value: 0 }).unwrap();
    assert_eq!(c.data(&Request::Read { addr: layout::M_START, len: 2 }).unwrap(), vec![0xFB, 0xF7]);
    c.ok(&Request::WriteValue { addr: mw0, ty: Ty::I16, value: 0 }).unwrap();

    c.ok(&Request::SampleConfig { points: vec![(mw0, Ty::I16), (mw0 + 3, Ty::Bool)] }).unwrap();
    c.ok(&Request::Start { warm: false }).unwrap();
    for _ in 0..4 {
        c.io_mut().server.poll();
        std::thread::sleep(std::time::Duration::from_millis(11));
    }
    let Response::Samples(s) = c.call(&Request::ReadSamples { from: 0 }).unwrap() else { panic!() };
    assert_eq!(s.first, 0);
    assert!(s.samples.len() >= 3, "{s:?}");
    let counts: Vec<i64> = s.samples.iter().map(|x| x.values[0] as i64).collect();
    assert!(counts.windows(2).all(|w| w[1] == w[0] + 1), "one sample per cycle: {counts:?}");
    let next = s.first + s.samples.len() as u32;
    let Response::Samples(s2) = c.call(&Request::ReadSamples { from: next }).unwrap() else { panic!() };
    assert_eq!((s2.first, s2.samples.len()), (next, 0));
    assert!(c.ok(&Request::SampleConfig { points: vec![(u32::MAX - 8, Ty::I16)] }).is_err());
}

std::thread_local! {
    static INSTALLED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn install(bytes: &[u8]) -> Result<(), String> {
    if !bytes.starts_with(b"\x7fELF") {
        return Err("not a runtime program".into());
    }
    INSTALLED.with(|i| *i.borrow_mut() = bytes.to_vec());
    Ok(())
}

#[test]
fn clock_bootloader_and_firmware() {
    use crate::server::{AfterReply, FirmwareUpdate};
    let mk = |fw| {
        let mut s = server(Shared::default());
        s.set_firmware(fw);
        Client::new(Loop { server: s, dec: Decoder::new(), out: vec![] })
    };
    // A Pico: bootloader, no firmware transfer.
    let mut c = mk(FirmwareUpdate::Bootloader);
    assert!(!c.io_mut().server.has_wall_clock());
    c.ok(&Request::SetClock { unix_ms: 1_751_634_930_000 }).unwrap();
    assert!(c.io_mut().server.has_wall_clock());
    // Network time wins over the IDE's clock while it is fresh.
    let srv = &mut c.io_mut().server;
    assert!(!srv.has_network_time());
    srv.set_network_clock(1_800_000_000_000, 60_000);
    assert!(srv.has_network_time());
    srv.set_wall_clock(1_700_000_000_000);
    srv.set_network_clock(1_800_000_000_000, 0);
    assert!(!srv.has_network_time(), "expired");
    assert!(c.firmware(b"\x7fELF", |_, _| {}).is_err());
    assert_eq!(c.io_mut().server.take_after_reply(), None);
    c.ok(&Request::Bootloader).unwrap();
    assert_eq!(c.io_mut().server.take_after_reply(), Some(AfterReply::Bootloader));
    assert_eq!(c.io_mut().server.take_after_reply(), None);

    // A Pi: firmware replaced, then a restart.
    let mut c = mk(FirmwareUpdate::Replace { install, max_size: 100_000 });
    assert!(c.ok(&Request::Bootloader).is_err());
    let program: Vec<u8> = b"\x7fELF".iter().copied().chain((0..10_000u32).map(|i| i as u8)).collect();
    assert!(c.firmware(&vec![0u8; 200_000], |_, _| {}).is_err(), "too big");
    assert!(c.firmware(&program[4..], |_, _| {}).is_err(), "refused by the installer");
    assert_eq!(c.io_mut().server.take_after_reply(), None);
    let mut seen = 0;
    c.firmware(&program, |n, _| seen = n).unwrap();
    assert_eq!(seen, program.len());
    INSTALLED.with(|i| assert_eq!(*i.borrow(), program));
    assert_eq!(c.io_mut().server.take_after_reply(), Some(AfterReply::Restart));
}

#[test]
fn profinet_status_is_for_the_loaded_program() {
    use crate::msg::{pn_state, PnDeviceStatus};
    use plc_vm::profinet::{Device, Profinet, Slot, Subslot, NO_ADDR};
    let cfg = Config { family: Family::RaspberryPi, runtime: "test".into(), max_image: 64 * 1024, max_mem: 64 * 1024, clock, budget: plc_vm::plc::DEFAULT_BUDGET, sample_capacity: 10, firmware: crate::server::FirmwareUpdate::None };
    let mut c = Client::new(Loop { server: Server::new(NoGpio, Shared::default(), cfg), dec: Decoder::new(), out: vec![] });
    // No program: nothing.
    assert_eq!(c.profinet_status().unwrap(), Ok(vec![]));

    let mut image = Image::decode(&counter_image(Family::RaspberryPi, 0)).unwrap();
    let sub = Subslot { subslot: 1, api: 0, ident: 1, name: "DAP".into(), input_len: 0, output_len: 0, i_addr: NO_ADDR, q_addr: NO_ADDR, records: vec![], in_swap: vec![], out_swap: vec![] };
    let dev = Device {
        station_name: "io-1".into(),
        ip: 0xC0A8000A,
        netmask: 0xFFFFFF00,
        gateway: 0,
        vendor_id: 1,
        device_id: 2,
        type_name: "t".into(),
        send_clock_factor: 32,
        reduction_ratio: 8,
        watchdog_factor: 3,
        rt_class: 1,
        slots: vec![Slot { slot: 0, module_ident: 1, name: "DAP".into(), subslots: vec![sub] }],
    };
    image.profinet = Some(Profinet { interface: "eth0".into(), station_name: "plc".into(), devices: vec![dev] });
    c.download(&image.encode(), |_, _| {}).unwrap();
    let id = c.io_mut().server.profinet().unwrap().0;

    let long = "x".repeat(300);
    let st = PnDeviceStatus { station_name: "io-1".into(), state: pn_state::ERROR, detail: long, inputs_good: false, rx_frames: 0, tx_frames: 0 };
    // States for another program are not shown.
    c.io_mut().server.set_profinet_status(id ^ 1, vec![st.clone()]);
    assert_eq!(c.profinet_status().unwrap(), Ok(vec![]));
    c.io_mut().server.set_profinet_status(id, vec![st.clone()]);
    let got = c.profinet_status().unwrap().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].station_name.as_str(), got[0].state, got[0].detail.len()), ("io-1", pn_state::ERROR, 128));
    let running = PnDeviceStatus { state: pn_state::RUNNING, detail: String::new(), inputs_good: true, rx_frames: 1234, tx_frames: 1235, ..st };
    c.io_mut().server.set_profinet_status(id, vec![running.clone(); 40]);
    let got = c.profinet_status().unwrap().unwrap();
    assert_eq!((got.len(), &got[0]), (32, &running));
    assert_eq!(pn_state::label(got[0].state), "running");
}

#[test]
fn project_is_stored_with_its_program() {
    let storage = Shared::default();
    storage.0.borrow_mut().max_source = 20_000;
    let connect = || Client::new(Loop { server: server(storage.clone()), dec: Decoder::new(), out: vec![] });
    let mut c = connect();
    assert_eq!(c.read_source(|_, _| {}).unwrap(), None);
    let image = counter_image(Family::Pico, 0);
    let id = plc_vm::image::checksum(&image);
    let source: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
    // Without a program, or with another one, there is nothing it belongs to.
    assert!(c.store_source(id, &source).unwrap().is_err());
    c.download(&image, |_, _| {}).unwrap();
    assert!(c.store_source(id ^ 1, &source).unwrap().is_err());
    assert!(c.store_source(id, &vec![0; 20_001]).unwrap().unwrap_err().contains("at most"));
    assert_eq!(c.read_source(|_, _| {}).unwrap(), None);

    assert_eq!(c.store_source(id, &source).unwrap(), Ok(()));
    assert_eq!(c.read_source(|_, _| {}).unwrap().as_ref(), Some(&source));
    // Still there after a power cut.
    let mut c = connect();
    assert_eq!(c.read_source(|_, _| {}).unwrap().as_ref(), Some(&source));
    // An older IDE downloads another program without its project: the old one goes.
    c.download(&counter_image(Family::Pico, 64), |_, _| {}).unwrap();
    assert_eq!(c.read_source(|_, _| {}).unwrap(), None);
    assert!(storage.0.borrow().source.is_none());
    // One left behind on disk for another program is not given out either.
    storage.0.borrow_mut().source = Some((id, source));
    assert_eq!(connect().read_source(|_, _| {}).unwrap(), None);
}

#[test]
fn devices_without_room_for_projects_say_so() {
    let mut c = Client::new(Loop { server: server(Shared::default()), dec: Decoder::new(), out: vec![] });
    let image = counter_image(Family::Pico, 0);
    c.download(&image, |_, _| {}).unwrap();
    assert!(c.store_source(plc_vm::image::checksum(&image), b"x").unwrap().is_err());
    // The program is not affected.
    c.ok(&Request::Start { warm: false }).unwrap();
}
