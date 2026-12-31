//! FieldLink's controller as the peer, over its in-memory network, set up from the GSDML
//! file the device exports; and single packets for what that controller never does.

use super::*;
use crate::gsd::{Gsd, Item, Module as GsdModule};
use crate::udp::{Ports, Role};
use fieldlink_core::config::{DeviceConfig, DeviceEntry};
use fieldlink_core::controller::{Controller, DeviceState, Network};
use fieldlink_core::dcp as fdcp;
use fieldlink_core::gsd::GsdFile;
use fieldlink_core::net::memory::{MemoryHub, MemoryUdp};
use fieldlink_core::sim::{SimConfig, SimDevice};
use std::io;

const PI: Mac = [2, 0, 0, 0, 0, 0x31];
const PLC: Mac = [2, 0, 0, 0, 0, 0x01];
const PI_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 31);
const PLC_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 1);

struct Udp(Arc<MemoryUdp>);
impl DatagramSocket for Udp {
    fn local_addr(&self) -> SocketAddrV4 {
        self.0.local_addr()
    }
    fn send_to(&self, d: &[u8], to: SocketAddrV4) -> io::Result<()> {
        self.0.send_to(d, to)
    }
    fn recv_from(&self, t: Duration) -> io::Result<Option<(Vec<u8>, SocketAddrV4)>> {
        self.0.recv_from(t)
    }
}

fn config() -> Config {
    Config {
        station_name: "rhubarbpi".into(),
        product: "Test PLC".into(),
        vendor_id: 0x1234,
        device_id: 0x0042,
        serial: "7".into(),
        version: (0, 16, 0),
        send: Some(Module { ident: 0x1000_0004, len: 4 }),
        recv: Some(Module { ident: 0x2000_0003, len: 3 }),
    }
}

fn gsd(c: &Config) -> Gsd {
    let module = |m: Option<Module>, name: &str| {
        m.map(|m| GsdModule { ident: m.ident, len: m.len as u32, name: name.into(), items: (0..m.len).map(|n| Item { name: format!("B{n} <\"&\">"), data_type: "Unsigned8" }).collect() })
    };
    Gsd {
        vendor_id: c.vendor_id,
        device_id: c.device_id,
        vendor_name: "Test & Co".into(),
        product: c.product.clone(),
        program: "Line--1".into(),
        date: (2026, 12, 30),
        send: module(c.send, "ToPlc"),
        recv: module(c.recv, "FromPlc"),
    }
}

fn host() -> Host {
    Host { mac: PI, ip: PI_IP, netmask: Ipv4Addr::new(255, 255, 255, 0), gateway: PI_IP }
}

/// A controller's configuration for the device, from its exported file.
fn controller_config(c: &Config, ip: Ipv4Addr) -> DeviceConfig {
    let g = gsd(c);
    let file = GsdFile::parse(&g.xml().unwrap(), &g.file_name()).unwrap();
    let mut e = DeviceEntry::new(&file, "IDD_1", &c.station_name, ip);
    e.reduction_ratio = 4;
    e.watchdog_factor = 20;
    DeviceConfig::resolve(&e, std::slice::from_ref(&file)).unwrap()
}

fn controller(hub: &Arc<MemoryHub>, devices: Vec<DeviceConfig>) -> Controller {
    let net = Network { link: hub.port(PLC), udp: hub.udp_socket(SocketAddrV4::new(PLC_IP, RPC_PORT)), ip: PLC_IP, station_name: "plc".into() };
    let c = Controller::start(net, devices).unwrap();
    c.connect_all();
    c
}

fn wait(mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    false
}

fn lines(c: &Controller) -> String {
    c.log_lines(0).iter().map(|l| l.text.clone() + "\n").collect()
}

#[test]
fn the_exported_file_describes_the_device() {
    let g = gsd(&config());
    assert_eq!(g.file_name(), "GSDML-V2.35-Test___Co-Test_PLC-20261230.xml");
    let f = GsdFile::parse(&g.xml().unwrap(), "x.xml").unwrap();
    assert_eq!((f.vendor_id, f.device_id, f.vendor_name.as_str()), (0x1234, 0x42, "Test & Co"));
    let c = controller_config(&config(), PI_IP);
    // Both modules are there without anybody adding them.
    let s: Vec<_> = c.slots.iter().map(|s| (s.slot, s.module_ident, s.subslots.iter().map(|x| (x.subslot, x.ident, x.input_len, x.output_len)).collect::<Vec<_>>())).collect();
    assert_eq!(s[0], (0, 1, vec![(1, 1, 0, 0), (0x8000, 2, 0, 0), (0x8001, 3, 0, 0)]));
    assert_eq!(s[1], (1, 0x1000_0004, vec![(1, 0x1000_0004, 4, 0)]));
    assert_eq!(s[2], (2, 0x2000_0003, vec![(1, 0x2000_0003, 0, 3)]));
    // A name with signs of XML in it comes through.
    assert_eq!(c.slots[1].subslots[0].inputs[2].name, "B2 <\"&\">");
    // Without the numbers there is no file.
    for (v, d, what) in [(0, 0, "vendor ID and the device ID"), (0, 5, "vendor ID"), (5, 0, "device ID")] {
        let e = Gsd { vendor_id: v, device_id: d, ..g.clone() }.xml().unwrap_err();
        assert!(e.contains(what), "{e}");
    }
    // One direction only.
    let one = Config { send: None, ..config() };
    assert_eq!(controller_config(&one, PI_IP).slots.iter().map(|s| s.slot).collect::<Vec<_>>(), [0, 2]);
}

#[test]
fn exchanges_data_with_a_controller() {
    let hub = MemoryHub::new();
    let dev = Device::start(config(), host(), hub.port(PI), Box::new(Udp(hub.udp_socket(SocketAddrV4::new(PI_IP, RPC_PORT))))).unwrap();
    dev.want(Want::Run(vec![1, 2, 3, 4]));
    let plc = controller(&hub, vec![controller_config(&config(), PI_IP)]);
    let rt = plc.devices()[0].clone();
    assert!(wait(|| rt.state() == DeviceState::Running), "{}\n{:?}", lines(&plc), dev.log());
    assert!(!lines(&plc).contains("module diff"), "{}", lines(&plc));
    let input = || rt.input(1, 1).unwrap();
    assert!(wait(|| input() == (vec![1, 2, 3, 4], 0x80)), "{:?}", input());
    rt.set_output(2, 1, 0, &[7, 8, 9]).unwrap();
    assert!(wait(|| dev.received().1 == Received::Data(vec![7, 8, 9])));
    let n = dev.received().0;
    assert_eq!(n, Net { up: true, connected: true, run: true, error: 0, peer: u32::from(PLC_IP), opened: 1 });
    assert!(dev.log().iter().any(|l| l.contains("connected to the controller plc (192.168.0.1), every 4 ms")));

    // STOP: the connection stays, the data is bad, and good again in RUN with an alarm
    // for each module, which this controller confirms.
    dev.want(Want::Stop);
    assert!(wait(|| input() == (vec![0; 4], 0)), "{:?}", input());
    assert_eq!((rt.state(), dev.received().0.connected), (DeviceState::Running, true));
    dev.want(Want::Run(vec![5, 6, 7, 8]));
    assert!(wait(|| {
        dev.want(Want::Run(vec![5, 6, 7, 8]));
        input() == (vec![5, 6, 7, 8], 0x80) && plc.alarms().len() == 2
    }), "{}", lines(&plc));
    let a: Vec<_> = plc.alarms().iter().map(|a| (a.alarm.alarm_type, a.alarm.slot, a.alarm.module_ident)).collect();
    assert_eq!(a, [(0x0B, 1, 0x1000_0004), (0x0B, 2, 0x2000_0003)]);
    std::thread::sleep(Duration::from_millis(400));
    dev.want(Want::Run(vec![5, 6, 7, 8]));
    assert_eq!(plc.alarms().len(), 2, "sent again though confirmed");

    // The controller marks its outputs bad, as in its STOP.
    rt.set_outputs_valid(false);
    assert!(wait(|| dev.received().1 == Received::Lost));
    assert!(!dev.received().0.run);
    rt.set_outputs_valid(true);
    assert!(wait(|| dev.received().0.run));

    // It releases the connection, and connects again.
    plc.disconnect(0);
    assert!(wait(|| !dev.received().0.connected));
    plc.connect(0);
    assert!(wait(|| dev.received().0 == Net { up: true, connected: true, run: true, error: 0, peer: u32::from(PLC_IP), opened: 2 }), "{}", lines(&plc));

    // Enable FALSE: the controller is told at once.
    dev.want(Want::Off);
    assert!(wait(|| rt.state() != DeviceState::Running));
    assert!(lines(&plc).contains("alarm channel error from device"), "{}", lines(&plc));
    assert_eq!(dev.received().0, Net { error: 0, opened: 2, ..Net::default() });
    // And nobody answers to the name.
    assert!(plc.dcp_identify(Some("rhubarbpi"), Duration::from_millis(200)).unwrap().is_empty());
    plc.stop();
}

#[test]
fn a_changed_program_is_told_apart() {
    let hub = MemoryHub::new();
    let new = Config { send: Some(Module { ident: 0x1000_0006, len: 6 }), ..config() };
    let dev = Device::start(new, host(), hub.port(PI), Box::new(Udp(hub.udp_socket(SocketAddrV4::new(PI_IP, RPC_PORT))))).unwrap();
    dev.want(Want::Run(vec![9; 6]));
    let plc = controller(&hub, vec![controller_config(&config(), PI_IP)]);
    let rt = plc.devices()[0].clone();
    rt.set_output(2, 1, 0, &[7, 8, 9]).unwrap();
    assert!(wait(|| rt.state() == DeviceState::Running), "{}", lines(&plc));
    assert!(lines(&plc).contains("module diff: slot 1: wrong module (actual ident 0x10000006)"), "{}", lines(&plc));
    assert!(!lines(&plc).contains("module diff: slot 2"), "{}", lines(&plc));
    std::thread::sleep(Duration::from_millis(100));
    // No data in the wrong place, and the block says why.
    assert_eq!(rt.input(1, 1).unwrap(), (vec![0; 4], 0));
    let n = dev.received().0;
    assert_eq!((n.up, n.connected, n.error), (true, false, error::MODULES));
    assert!(dev.log().iter().any(|l| l.contains("export the GSD file again")));
    plc.stop();
}

#[test]
fn a_device_and_a_controller_on_one_port() {
    // The Pi controls a drive (FieldLink's simulated device) while another PLC controls it.
    let hub = MemoryHub::new();
    let drive_ip = Ipv4Addr::new(192, 168, 0, 50);
    let own = Config { station_name: "drive".into(), vendor_id: 9, device_id: 9, ..config() };
    let sim = SimDevice::spawn(
        hub.port([2, 0, 0, 0, 0, 0x50]),
        hub.udp_socket(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, RPC_PORT)),
        SimConfig { station_name: "drive".into(), ip: Ipv4Addr::UNSPECIFIED, netmask: Ipv4Addr::UNSPECIFIED, vendor_id: 9, device_id: 9, type_name: "sim".into(), instance: 1, report_instance: true },
    );
    let ports = Ports::new();
    let sock = || Ok(Box::new(Udp(hub.udp_socket(SocketAddrV4::new(PI_IP, RPC_PORT)))) as Box<dyn DatagramSocket>);
    let own_net = Network { link: hub.port(PI), udp: Arc::new(ports.part(PI_IP, Role::Controller, sock).unwrap()), ip: PI_IP, station_name: "pi".into() };
    let dev = Device::start(config(), host(), hub.port(PI), Box::new(ports.part(PI_IP, Role::Device, sock).unwrap())).unwrap();
    dev.want(Want::Run(vec![1, 2, 3, 4]));

    let pi = Controller::start(own_net, vec![controller_config(&own, drive_ip)]).unwrap();
    pi.connect_all();
    let plc = controller(&hub, vec![controller_config(&config(), PI_IP)]);
    assert!(wait(|| pi.devices()[0].state() == DeviceState::Running && plc.devices()[0].state() == DeviceState::Running), "{}\n{}", lines(&pi), lines(&plc));
    pi.devices()[0].set_output(2, 1, 0, &[0xA1, 0xA2, 0xA3]).unwrap();
    plc.devices()[0].set_output(2, 1, 0, &[0xB1, 0xB2, 0xB3]).unwrap();
    assert!(wait(|| dev.received().1 == Received::Data(vec![0xB1, 0xB2, 0xB3])));
    assert!(wait(|| sim.outputs().windows(3).any(|w| w == [0xA1, 0xA2, 0xA3])));
    assert!(wait(|| plc.devices()[0].input(1, 1).unwrap().0 == [1, 2, 3, 4]));
    // One leaves; the other doesn't notice.
    drop(dev);
    assert!(wait(|| plc.devices()[0].state() != DeviceState::Running));
    assert_eq!(pi.devices()[0].state(), DeviceState::Running);
    let dev = Device::start(config(), host(), hub.port(PI), Box::new(ports.part(PI_IP, Role::Device, sock).unwrap())).unwrap();
    dev.want(Want::Run(vec![1, 2, 3, 4]));
    plc.connect(0);
    assert!(wait(|| plc.devices()[0].state() == DeviceState::Running), "{}", lines(&plc));
    pi.stop();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(plc.devices()[0].state(), DeviceState::Running);
    plc.stop();
    sim.stop();
}

// ----- single packets ---------------------------------------------------------

fn core() -> (Core, Instant) {
    let mut c = Core::new(config(), host());
    let now = Instant::now();
    c.want(Want::Run(vec![1, 2, 3, 4]), now);
    (c, now)
}

fn src() -> SocketAddrV4 {
    SocketAddrV4::new(PLC_IP, RPC_PORT)
}

fn dcp_answer(out: &[Out]) -> fdcp::DcpPdu {
    let Out::Frame(f) = &out[0] else { panic!("{out:?}") };
    fdcp::parse(&frames::parse(f).unwrap()).unwrap()
}

#[test]
fn the_name_and_address_stay_the_projects() {
    let (mut c, now) = core();
    let mut set = |item| {
        let out = c.on_frame(&fdcp::set_request(&PI, &PLC, 9, &[item]), now);
        let a = dcp_answer(&out);
        assert_eq!(a.xid, 9);
        let code = fdcp::set_response_errors(&a).first().map_or(0, |e| e.2);
        (code, c.net().error, c.take_log().join("\n"))
    };
    let mask = Ipv4Addr::new(255, 255, 0, 0);
    assert_eq!(set(fdcp::set_ip(PI_IP, mask, PLC_IP, false)), (0, 0, String::new()));
    assert_eq!(set(fdcp::set_name("rhubarbpi", true)), (0, 0, String::new()));
    let (code, err, log) = set(fdcp::set_ip(Ipv4Addr::new(192, 168, 0, 77), mask, PLC_IP, false));
    assert_eq!((code, err), (5, error::ADDRESS));
    assert!(log.contains("192.168.0.77") && log.contains("192.168.0.31"), "{log}");
    // Said once, not at every try of the controller.
    assert_eq!(set(fdcp::set_ip(Ipv4Addr::new(192, 168, 0, 77), mask, PLC_IP, false)).2, "");
    let (code, err, log) = set(fdcp::set_name("other", true));
    assert_eq!((code, err), (5, error::NAME));
    assert!(log.contains("other"));
    assert_eq!(set(fdcp::factory_reset()).0, 5);
    assert_eq!(set(fdcp::signal()).0, 0);
}

#[test]
fn it_is_found_by_its_name_only_after_its_turn() {
    let (mut c, now) = core();
    let ask = |name| frames::build(&frames::DCP_MULTICAST, &PLC, frame_id::DCP_IDENTIFY_REQ, &{
        let f = fdcp::identify_request(&PLC, 3, name);
        f[16..].to_vec()
    });
    assert!(c.on_frame(&ask(Some("other")), now).is_empty() && c.poll(now).0.is_empty());
    let d = fdcp::device_from_identify(&dcp_answer(&c.on_frame(&ask(Some("rhubarbpi")), now)));
    assert_eq!((d.name.as_str(), d.type_of_station.as_str(), d.vendor_id, d.device_id, d.ip, d.instance, d.role), ("rhubarbpi", "Test PLC", 0x1234, 0x42, PI_IP, Some(1), 1));
    // A request to all, with a delay to spread the answers: 10 ms times 0x31 mod 16.
    let mut all = ask(None);
    all[22..24].copy_from_slice(&16u16.to_be_bytes());
    assert!(c.on_frame(&all, now).is_empty());
    assert!(c.poll(now + Duration::from_millis(9)).0.is_empty());
    assert_eq!(c.poll(now + Duration::from_millis(10)).0.len(), 1);
    // Get: one option it knows, one it doesn't.
    let get = frames::build(&PI, &PLC, frame_id::DCP_GET_SET, &[3, 0, 0, 0, 0, 8, 0, 0, 0, 4, 2, 2, 9, 9]);
    let a = dcp_answer(&c.on_frame(&get, now));
    assert_eq!((a.service_id, a.xid, &a.blocks[0].data[2..]), (3, 8, &b"rhubarbpi"[..]));
    assert_eq!(a.blocks[1].data, [9, 9, 1]);
}

/// A connect request of FieldLink's controller, and its answer's status.
struct Peer {
    cfg: DeviceConfig,
    ar: Uuid,
    seq: u32,
    mac: Mac,
}

impl Peer {
    fn new(cfg: DeviceConfig) -> Peer {
        Peer { cfg, ar: Uuid::random(), seq: 0, mac: PLC }
    }

    fn connect_args(&self) -> Vec<u8> {
        let layout = fieldlink_core::config::IoLayout::compute(&self.cfg).unwrap();
        fb::connect_request(&fb::ConnectParams {
            ar_uuid: self.ar,
            session_key: 1,
            controller_mac: self.mac,
            controller_object: Uuid::random(),
            controller_name: "plc",
            cfg: &self.cfg,
            layout: &layout,
            input_frame_id: 0xC001,
            output_frame_id: 0xFFFF,
            alarm_ref: 5,
        })
    }

    fn packet(&mut self, op: u16, args: &[u8]) -> Vec<u8> {
        self.seq += 1;
        RpcHeader::request(uuid::object_uuid(1, 0x42, 0x1234), uuid::DEVICE_INTERFACE, self.ar, self.seq, op).encode(&rpc::ndr_request(args, true))
    }

    fn ask(&mut self, c: &mut Core, op: u16, args: &[u8], now: Instant) -> (Status, Vec<u8>) {
        let p = self.packet(op, args);
        let out = c.on_udp(&p, src(), now);
        answer(&out)
    }

    /// Up to the data exchange.
    fn run(&mut self, c: &mut Core, now: Instant) {
        let args = self.connect_args();
        assert_eq!(self.ask(c, opnum::CONNECT, &args, now).0, blocks::OK);
        assert_eq!(self.ask(c, opnum::CONTROL, &fb::control_block(bt::PRM_END_REQ, &self.ar, 1, cmd::PRM_END), now).0, blocks::OK);
        let (out, _) = c.poll(now + Duration::from_millis(5));
        let ready = out.iter().find_map(|o| if let Out::Udp(p, to) = o { Some((p, to)) } else { None }).unwrap();
        assert_eq!(*ready.1, src());
        let (h, _) = RpcHeader::decode(ready.0).unwrap();
        let r = RpcHeader::response_to(&h, ptype::RESPONSE).encode(&rpc::ndr_response([0; 4], 1000, &[], true));
        assert!(c.on_udp(&r, src(), now).is_empty());
    }

    fn data(&self, frame: u16, counter: u16, status: u8, iops: u8) -> Vec<u8> {
        let layout = fieldlink_core::config::IoLayout::compute(&self.cfg).unwrap();
        let mut sdu = vec![0; layout.output.data_length];
        let o = layout.output.object(2, 1).unwrap();
        sdu[o.offset..o.offset + 3].copy_from_slice(&[counter as u8; 3]);
        sdu[o.offset + 3] = iops;
        frames::build_cyclic(&PI, &self.mac, frame, &sdu, counter, status)
    }
}

fn answer(out: &[Out]) -> (Status, Vec<u8>) {
    let Out::Udp(p, _) = &out[0] else { panic!("{out:?}") };
    let (h, body) = RpcHeader::decode(p).unwrap();
    if h.ptype != ptype::RESPONSE {
        return ([h.ptype; 4], Vec::new());
    }
    let (s, a) = rpc::parse_ndr_response(body, true).unwrap();
    (s, a.to_vec())
}

#[test]
fn old_and_late_frames_and_the_watchdog() {
    let (mut c, now) = core();
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    p.run(&mut c, now);
    let at = |ms| now + Duration::from_millis(ms);
    let good = data_status::GOOD;
    let id = c.ar.as_ref().unwrap().output_frame;
    // Class 1 has frame numbers of its own.
    assert_eq!(id, OUTPUT_FRAME[p.cfg.rt_class as usize - 1]);
    c.on_frame(&p.data(id, 200, good, 0x80), at(5));
    assert_eq!(c.take_received(), Received::Data(vec![200; 3]));
    // The same, an older one, one marked invalid, one from somebody else.
    c.on_frame(&p.data(id, 200, good, 0x80), at(6));
    c.on_frame(&p.data(id, 72, good, 0x80), at(6));
    c.on_frame(&p.data(id, 210, good & !data_status::DATA_VALID, 0x80), at(6));
    p.mac = [2, 9, 9, 9, 9, 9];
    c.on_frame(&p.data(id, 210, good, 0x80), at(6));
    p.mac = PLC;
    assert_eq!(c.take_received(), Received::Nothing);
    // The controller stops, and runs again.
    c.on_frame(&p.data(id, 211, good & !data_status::PROVIDER_RUN, 0x80), at(10));
    assert_eq!((c.take_received(), c.net().run), (Received::Lost, false));
    c.on_frame(&p.data(id, 212, good, 0x80), at(12));
    assert_eq!((c.take_received(), c.net().run), (Received::Data(vec![212; 3]), true));
    // 20 times 4 ms without data, and 10 ms for the operating system.
    c.poll(at(101));
    assert!(c.net().connected);
    let (out, _) = c.poll(at(103));
    let Out::Frame(f) = &out[0] else { panic!() };
    let rt = frames::parse(f).unwrap();
    let e = RtaPdu::parse(rt.payload).unwrap();
    assert_eq!((rt.frame_id, e.dst_ref, e.pdu_type, &e.data[..]), (frame_id::ALARM_LOW, 5, rta::ERR, &[0xCF, 0x81, 0xFD, 5][..]));
    assert_eq!((c.take_received(), c.net().connected, c.net().error), (Received::Lost, false, error::LOST));
    // The next connection clears the error.
    Peer::new(controller_config(&config(), PI_IP)).run(&mut c, at(200));
    assert_eq!((c.net().connected, c.net().error, c.net().opened), (true, 0, 2));
}

#[test]
fn the_counter_follows_the_time() {
    let (mut c, now) = core();
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    p.run(&mut c, now);
    let counter = |out: Vec<Out>| {
        let Out::Frame(f) = &out[0] else { panic!() };
        let rt = frames::parse(f).unwrap();
        frames::split_cyclic(rt.payload, fieldlink_core::config::IoLayout::compute(&p.cfg).unwrap().input.data_length).unwrap().1
    };
    let a = counter(c.poll(now + Duration::from_millis(9)).0);
    assert!(c.poll(now + Duration::from_millis(11)).0.is_empty());
    let b = counter(c.poll(now + Duration::from_millis(12)).0);
    assert_eq!(b.wrapping_sub(a), 128, "4 ms");
    // Three periods missed.
    assert_eq!(counter(c.poll(now + Duration::from_millis(29)).0).wrapping_sub(b), 4 * 128);
}

#[test]
fn what_it_cannot_do_is_refused() {
    let (mut c, now) = core();
    let cfg = controller_config(&config(), PI_IP);
    let refused = |c: &mut Core, cfg: DeviceConfig| {
        let mut p = Peer::new(cfg);
        let args = p.connect_args();
        p.ask(c, opnum::CONNECT, &args, now).0
    };
    assert_eq!(refused(&mut c, DeviceConfig { rt_class: 3, ..cfg.clone() }), refuse(2, 7));
    assert_eq!(refused(&mut c, DeviceConfig { send_clock_factor: 8, reduction_ratio: 1, ..cfg.clone() }), refuse(2, 11));
    assert_eq!(c.net().error, error::REFUSED);
    // Another device's number, and a call it doesn't have.
    let mut p = Peer::new(cfg.clone());
    let args = p.connect_args();
    let other = RpcHeader::request(uuid::object_uuid(1, 0x43, 0x1234), uuid::DEVICE_INTERFACE, p.ar, 1, 0).encode(&rpc::ndr_request(&args, true));
    assert_eq!(answer(&c.on_udp(&other, src(), now)).0, [ptype::REJECT; 4]);
    assert_eq!(p.ask(&mut c, 77, &[], now).0, [ptype::REJECT; 4]);
    // The kind of connection of a supervisor.
    let mut wrong = args.clone();
    wrong[7] = 6;
    assert_eq!(p.ask(&mut c, opnum::CONNECT, &wrong, now).0, refuse(1, 4));
    // Data past the end of the frame.
    let mut short = p.connect_args();
    let at = 4 + u16::from_be_bytes([short[2], short[3]]) as usize;
    short[at + 16..at + 18].copy_from_slice(&5u16.to_be_bytes());
    assert_eq!(p.ask(&mut c, opnum::CONNECT, &short, now).0, refuse(2, 8));
    // A second controller, while the first one has it.
    p.run(&mut c, now);
    let mut second = Peer::new(cfg.clone());
    second.mac = [2, 0, 0, 0, 0, 2];
    let args2 = second.connect_args();
    assert_eq!(second.ask(&mut c, opnum::CONNECT, &args2, now).0, refuse(0x40, 4));
    assert!(c.net().connected);
    // The first one again, after a restart.
    let mut again = Peer::new(cfg);
    let args = again.connect_args();
    assert_eq!(again.ask(&mut c, opnum::CONNECT, &args, now).0, blocks::OK);
    assert_eq!(c.take_received(), Received::Lost);
    // Requests about the old connection.
    assert_eq!(p.ask(&mut c, opnum::RELEASE, &fb::control_block(bt::RELEASE_REQ, &p.ar.clone(), 1, cmd::RELEASE), now).0, [0xDC, 0x81, 0x40, 5]);
}

#[test]
fn a_request_sent_twice_is_done_once() {
    let (mut c, now) = core();
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    let args = p.connect_args();
    let packet = p.packet(opnum::CONNECT, &args);
    let first = c.on_udp(&packet, src(), now);
    assert_eq!(c.on_udp(&packet, src(), now), first);
    assert_eq!(c.take_received(), Received::Nothing);
}

#[test]
fn records() {
    let (mut c, now) = core();
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    let args = p.connect_args();
    p.ask(&mut c, opnum::CONNECT, &args, now);
    let ar = p.ar;
    // A setting of the port is taken; one of a module doesn't exist.
    let port = fb::write_request(1, &ar, 0, 0, 0x8001, 0x802B, &[1, 2, 3]);
    assert_eq!(p.ask(&mut c, opnum::WRITE, &port, now).0, blocks::OK);
    let module = fb::write_request(2, &ar, 0, 1, 1, 1, &[1]);
    let (s, a) = p.ask(&mut c, opnum::WRITE, &module, now);
    assert_eq!((s, fb::parse_write_response(&a).unwrap()), ([0xDF, 0x80, 0xB0, 0], [0xDF, 0x80, 0xB0, 0]));
    // Both in one: each has its own answer.
    let mut both = port.clone();
    both.push(0);
    both.extend(&module);
    let (s, a) = p.ask(&mut c, opnum::WRITE, &fb::write_request(3, &ar, 0xFFFF_FFFF, 0xFFFF, 0xFFFF, 0xE040, &both), now);
    assert_eq!((s, a.len()), (blocks::OK, 3 * 64));
    assert_eq!(fb::parse_write_response(&a[64..128]).unwrap(), blocks::OK);
    assert_eq!(fb::parse_write_response(&a[128..]).unwrap(), [0xDF, 0x80, 0xB0, 0]);
    // I&M0, also without a connection.
    let read = |index: u16| {
        let mut w = fieldlink_core::codec::W::new();
        w.block(blocks::READ_REQ, |w| {
            w.u16(1).uuid(&Uuid::NIL).u32(0).u16(0).u16(1).zeros(2).u16(index).u32(4096).zeros(24);
        });
        w.buf
    };
    let (s, a) = p.ask(&mut c, 5, &read(0xAFF0), now);
    assert_eq!((s, a.len(), &a[64..68]), (blocks::OK, 64 + 60, &[0, 0x20, 0, 0x38][..]));
    assert_eq!(&a[70..72], &[0x12, 0x34]);
    assert_eq!(&a[72..92], b"Test PLC            ");
    assert_eq!(&a[110..114], &[b'V', 0, 16, 0]);
    assert_eq!(p.ask(&mut c, opnum::READ, &read(0x1234), now).0, [0xDE, 0x80, 0xB0, 0]);
}

#[test]
fn a_controller_that_falls_silent_in_the_setup_is_let_go() {
    let (mut c, now) = core();
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    let args = p.connect_args();
    p.ask(&mut c, opnum::CONNECT, &args, now);
    c.poll(now + Duration::from_secs(59));
    assert!(c.ar.is_some());
    c.poll(now + Duration::from_secs(61));
    assert!(c.ar.is_none());
    // One that never says that it has heard "ready".
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    let args = p.connect_args();
    p.ask(&mut c, opnum::CONNECT, &args, now);
    p.ask(&mut c, opnum::CONTROL, &fb::control_block(bt::PRM_END_REQ, &p.ar.clone(), 1, cmd::PRM_END), now);
    let mut asked = 0;
    for ms in (0..8000).step_by(100) {
        asked += c.poll(now + Duration::from_millis(ms)).0.iter().filter(|o| matches!(o, Out::Udp(..))).count();
    }
    assert_eq!((asked, c.ar.is_none()), (READY_TRIES as usize, true));
    assert!(c.take_log().iter().any(|l| l.contains("34964")));
}

#[test]
fn damaged_packets_do_no_harm() {
    let (mut c, now) = core();
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    p.run(&mut c, now);
    let args = p.connect_args();
    let write = fb::write_request(1, &p.ar, 0, 0, 1, 0xE040, &fb::write_request(1, &p.ar, 0, 0, 1, 1, &[1, 2]));
    let udp = [p.packet(opnum::CONNECT, &args), p.packet(opnum::WRITE, &write), p.packet(opnum::CONTROL, &fb::control_block(bt::PRM_END_REQ, &p.ar, 1, 1)), p.packet(opnum::READ, &write)];
    let id = c.ar.as_ref().unwrap().output_frame;
    let frames = [p.data(id, 9, 0x35, 0x80), fdcp::set_request(&PI, &PLC, 1, &[fdcp::set_name("x", true)]), fdcp::identify_request(&PLC, 1, Some("rhubarbpi"))];
    let mut x = 0x1234_5678u32;
    let mut rnd = |n: usize| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as usize % n
    };
    for n in 0..60_000 {
        let now = now + Duration::from_millis(n / 10);
        let f = rnd(2) == 0;
        let mut b = if f { frames[rnd(3)].clone() } else { udp[rnd(4)].clone() };
        for _ in 0..1 + rnd(4) {
            let i = rnd(b.len());
            b[i] = [0, 0xFF, rnd(256) as u8][rnd(3)];
        }
        if rnd(4) == 0 {
            b.truncate(rnd(b.len()));
        }
        if f { c.on_frame(&b, now) } else { c.on_udp(&b, src(), now) };
        c.want(if rnd(50) == 0 { Want::Stop } else { Want::Run(vec![1, 2, 3, 4]) }, now);
        c.poll(now);
    }
    // Still there for a proper controller.
    let now = now + Duration::from_secs(200);
    c.poll(now);
    c.poll(now);
    let mut p = Peer::new(controller_config(&config(), PI_IP));
    p.run(&mut c, now);
    assert!(c.net().connected);
}
