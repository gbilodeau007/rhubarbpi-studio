//! The Profinet IO controller of the loaded program (fieldlink crates).
//!
//! A [`Bridge`] runs FieldLink's controller for the program's devices: it connects
//! them, tries again every few seconds while one is not exchanging data, and between
//! two cycles copies their input data into the inputs (`%I`) and the outputs (`%Q`)
//! into their output data ([`Bridge::exchange`]). In STOP the devices get zeros marked
//! invalid, so that a drive stops instead of keeping its last command.
//!
//! [`open_device`] is the other side: the PLC as a device of another controller, on the
//! same network interface or another.

use fieldlink_core::config::{DeviceConfig, SlotCfg, SubslotCfg};
use fieldlink_core::controller::{Controller, DeviceState, Network};
use plc_link::msg::{pn_state, PnDeviceStatus};
use plc_profinet::device::{Config, Device, Host};
use plc_profinet::udp::{Ports, Role};
use plc_vm::profinet::{self as pn, Profinet};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a device that is not exchanging data waits before the next try.
pub const RETRY: Duration = Duration::from_secs(5);
/// IOPS / IOCS "good".
const GOOD: u8 = 0x80;

/// FieldLink's messages in RhubarbPi's words: its "Network tab" is FieldLink's own
/// app; here a device gets its name from CommTest's Profinet tab.
pub fn reword(msg: &str) -> String {
    msg.replace("Assign the name in the Network tab.", "Name it with CommTest's Profinet tab.")
}

/// The fieldlink configuration of a device of the image. The data items are left
/// out: the controller only needs the lengths.
pub fn device_config(d: &pn::Device) -> DeviceConfig {
    DeviceConfig {
        station_name: d.station_name.clone(),
        ip: Ipv4Addr::from(d.ip),
        netmask: Ipv4Addr::from(d.netmask),
        gateway: Ipv4Addr::from(d.gateway),
        vendor_id: d.vendor_id,
        device_id: d.device_id,
        type_name: d.type_name.clone(),
        send_clock_factor: d.send_clock_factor.max(1),
        reduction_ratio: d.reduction_ratio.max(1),
        watchdog_factor: d.watchdog_factor.max(3),
        rt_class: d.rt_class,
        slots: d
            .slots
            .iter()
            .map(|s| SlotCfg {
                slot: s.slot,
                module_ident: s.module_ident,
                name: s.name.clone(),
                subslots: s
                    .subslots
                    .iter()
                    .map(|ss| SubslotCfg {
                        subslot: ss.subslot,
                        api: ss.api,
                        ident: ss.ident,
                        name: ss.name.clone(),
                        inputs: Vec::new(),
                        outputs: Vec::new(),
                        input_len: ss.input_len as usize,
                        output_len: ss.output_len as usize,
                        records: ss.records.clone(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Opens the network interface the program names (raw Ethernet needs root or
/// CAP_NET_RAW) and the RPC socket on its IPv4 address.
pub fn open_network(cfg: &Profinet) -> Result<Network, String> {
    use fieldlink_core::net as fnet;
    let adapters = fnet::list_adapters().map_err(|e| format!("cannot list the network interfaces: {e}"))?;
    let a = adapters.into_iter().find(|a| a.name == cfg.interface).ok_or_else(|| format!("there is no network interface '{}'", cfg.interface))?;
    let ip = a.ipv4.ok_or_else(|| format!("{} has no IPv4 address", cfg.interface))?;
    let link = fnet::open_link(&a).map_err(|e| format!("cannot open {} for raw Ethernet: {e}", cfg.interface))?;
    let udp = udp_part(ip, Role::Controller)?;
    Ok(Network { link, udp: Arc::new(udp), ip, station_name: cfg.station_name.clone() })
}

/// The UDP port of PROFINET, which the controller and the device share.
static PORTS: Ports = Ports::new();

fn udp_part(ip: Ipv4Addr, role: Role) -> Result<plc_profinet::udp::Part, String> {
    use fieldlink_core::{net::OsUdpSocket, rpc::RPC_PORT};
    PORTS.part(ip, role, || Ok(Box::new(OsUdpSocket::bind(ip, RPC_PORT)?))).map_err(|e| format!("cannot open UDP port {RPC_PORT} on {ip}: {e}"))
}

/// The PLC as a PROFINET device, on its network interface.
pub struct PnDevice {
    device: Device,
    interface: String,
    host: Host,
    _multicast: std::os::fd::OwnedFd,
}

/// The addresses of a network interface.
fn host_of(interface: &str) -> Result<(fieldlink_core::net::AdapterInfo, Host), String> {
    let adapters = fieldlink_core::net::list_adapters().map_err(|e| format!("cannot list the network interfaces: {e}"))?;
    let a = adapters.into_iter().find(|a| a.name == interface).ok_or_else(|| format!("there is no network interface '{interface}'"))?;
    let ip = a.ipv4.ok_or_else(|| format!("{interface} has no IPv4 address"))?;
    let netmask = Ipv4Addr::from(u32::MAX.checked_shl(32 - a.prefix_len.min(32) as u32).unwrap_or(0));
    let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let host = Host { mac: a.mac, ip, netmask, gateway: gateway(&routes, interface).unwrap_or(ip) };
    Ok((a, host))
}

/// The default gateway behind an interface, from the kernel's list of routes.
fn gateway(routes: &str, interface: &str) -> Option<Ipv4Addr> {
    routes.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() > 7 && f[0] == interface && f[1] == "00000000" && f[7] == "00000000").then_some(())?;
        // In the byte order of the network, read as a number of this computer.
        u32::from_str_radix(f[2], 16).ok().filter(|g| *g != 0).map(|g| Ipv4Addr::from(g.to_ne_bytes()))
    })
}

/// Has the network interface take the frames controllers look for devices with. They go
/// to a group address, and FieldLink's link takes only what is for this computer: all a
/// controller needs. It holds as long as the socket is open.
fn join_multicast(interface: &str) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let name = std::ffi::CString::new(interface)?;
    // SAFETY: plain calls into libc, with pointers to values that live through them.
    unsafe {
        let index = libc::if_nametoindex(name.as_ptr());
        // Protocol 0: it gets no frames itself.
        let fd = libc::socket(libc::AF_PACKET, libc::SOCK_RAW | libc::SOCK_CLOEXEC, 0);
        if index == 0 || fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd);
        let mut m: libc::packet_mreq = std::mem::zeroed();
        m.mr_ifindex = index as i32;
        m.mr_type = libc::PACKET_MR_MULTICAST as u16;
        m.mr_alen = 6;
        m.mr_address[..6].copy_from_slice(&fieldlink_core::frames::DCP_MULTICAST);
        let size = std::mem::size_of_val(&m) as libc::socklen_t;
        if libc::setsockopt(fd.as_raw_fd(), libc::SOL_PACKET, libc::PACKET_ADD_MEMBERSHIP, (&raw const m).cast(), size) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(fd)
    }
}

/// Puts the PLC on the network as a device (raw Ethernet needs root or CAP_NET_RAW).
pub fn open_device(d: &plc_vm::pndev::Device, serial: String, version: (u8, u8, u8)) -> Result<PnDevice, String> {
    let (adapter, host) = host_of(&d.interface)?;
    let raw = |e: std::io::Error| format!("cannot open {} for raw Ethernet: {e}", d.interface);
    let link = fieldlink_core::net::open_link(&adapter).map_err(raw)?;
    let multicast = join_multicast(&d.interface).map_err(raw)?;
    let device = Device::start(Config::new(d, serial, version), host, link, Box::new(udp_part(host.ip, Role::Device)?))?;
    Ok(PnDevice { device, interface: d.interface.clone(), host, _multicast: multicast })
}

impl PnDevice {
    pub fn ip(&self) -> Ipv4Addr {
        self.host.ip
    }

    /// Whether the interface still has the addresses the device tells.
    pub fn still_there(&self) -> bool {
        host_of(&self.interface).is_ok_and(|(_, h)| (h.mac, h.ip, h.netmask) == (self.host.mac, self.host.ip, self.host.netmask))
    }
}

impl std::ops::Deref for PnDevice {
    type Target = Device;
    fn deref(&self) -> &Device {
        &self.device
    }
}

pub struct Bridge {
    /// Checksum of the program it runs for.
    pub id: u32,
    cfg: Profinet,
    ctrl: Controller,
    /// Last state seen of each device, and when it last left "running" (or started).
    seen: Vec<(DeviceState, Instant)>,
    /// The last error of each device, kept while it tries again (cleared once running).
    last_error: Vec<String>,
    log_at: usize,
}

/// Every device of `cfg` offline, with why (the controller could not start).
pub fn all_offline(cfg: &Profinet, why: &str) -> Vec<PnDeviceStatus> {
    cfg.devices
        .iter()
        .map(|d| PnDeviceStatus { station_name: d.station_name.clone(), state: pn_state::OFFLINE, detail: why.into(), inputs_good: false, rx_frames: 0, tx_frames: 0 })
        .collect()
}

impl Bridge {
    /// Starts the controller and connects every device.
    pub fn start(id: u32, cfg: &Profinet, net: Network) -> Result<Bridge, String> {
        let devices = cfg.devices.iter().map(device_config).collect();
        let ctrl = Controller::start(net, devices).map_err(|e| format!("{e:#}"))?;
        ctrl.connect_all();
        let now = Instant::now();
        let seen = cfg.devices.iter().map(|_| (DeviceState::Offline, now)).collect();
        Ok(Bridge { id, cfg: cfg.clone(), ctrl, seen, last_error: vec![String::new(); cfg.devices.len()], log_at: 0 })
    }

    /// Between two cycles: inputs of the devices that exchange data (zeros for the
    /// others) into `mem`, and the outputs to the devices. When not `running` they get
    /// zeros marked bad (IOPS), as from a PLC in STOP. Zeros alone would not stop a
    /// PROFIdrive drive: they clear "control by PLC" (control word bit 10), and it then
    /// ignores the control word and keeps its last command.
    /// Gives the bytes that have no good data.
    pub fn exchange(&self, mem: &mut [u8], running: bool) -> pn::IoFaults {
        let mut faults = pn::IoFaults::default();
        for (d, rt) in self.cfg.devices.iter().zip(self.ctrl.devices()) {
            let live = rt.state() == DeviceState::Running;
            for s in d.slots.iter() {
                for ss in &s.subslots {
                    if ss.input_len > 0 {
                        let data = live.then(|| rt.input(s.slot, ss.subslot)).flatten().filter(|(_, iops)| iops & GOOD != 0);
                        if data.is_none() {
                            faults.set_inputs(ss);
                        }
                        pn::put_inputs(mem, ss, data.as_ref().map(|(v, _)| v.as_slice()));
                    }
                    if ss.output_len > 0 {
                        if !live {
                            faults.set_outputs(ss);
                        }
                        let out = if running { pn::outputs(mem, ss) } else { None };
                        let out = out.unwrap_or_else(|| vec![0; ss.output_len as usize]);
                        let _ = rt.set_output(s.slot, ss.subslot, 0, &out);
                    }
                }
            }
            // After the data, so that going to RUN never marks old data good.
            rt.set_outputs_valid(running);
        }
        faults
    }

    /// Reconnects devices that stopped exchanging data, and reports what happened:
    /// state changes and the controller's log.
    pub fn supervise(&mut self, mut log: impl FnMut(String)) {
        let now = Instant::now();
        for (i, rt) in self.ctrl.devices().iter().enumerate() {
            let st = rt.state();
            let (last, since) = &mut self.seen[i];
            if st != *last {
                if !matches!(st, DeviceState::Resolving | DeviceState::Connecting | DeviceState::Parameterizing | DeviceState::WaitingAppReady) {
                    log(reword(&format!("Profinet {}: {}", rt.cfg.station_name, st.label())));
                }
                *last = st.clone();
                *since = now;
                match &st {
                    DeviceState::Error(e) => self.last_error[i] = reword(e),
                    DeviceState::Running => self.last_error[i].clear(),
                    _ => {}
                }
            }
            if matches!(st, DeviceState::Offline | DeviceState::Error(_)) && now.duration_since(*since) >= RETRY {
                *since = now;
                self.ctrl.connect(i);
            }
        }
        for l in self.ctrl.log_lines(self.log_at) {
            self.log_at += 1;
            log(reword(&format!("Profinet: {}", l.text)));
        }
    }

    /// What each device is doing, for the IDE. A device trying again after an error
    /// keeps that error as its detail.
    pub fn status(&self) -> Vec<PnDeviceStatus> {
        self.cfg
            .devices
            .iter()
            .zip(self.ctrl.devices())
            .enumerate()
            .map(|(i, (d, rt))| {
                let st = rt.state();
                let state = match &st {
                    DeviceState::Offline => pn_state::OFFLINE,
                    DeviceState::Resolving => pn_state::RESOLVING,
                    DeviceState::Connecting => pn_state::CONNECTING,
                    DeviceState::Parameterizing => pn_state::PARAMETERIZING,
                    DeviceState::WaitingAppReady => pn_state::WAITING_APP_READY,
                    DeviceState::Running => pn_state::RUNNING,
                    DeviceState::Error(_) => pn_state::ERROR,
                };
                let detail = match &st {
                    DeviceState::Error(e) => reword(e),
                    DeviceState::Running => String::new(),
                    _ => self.last_error.get(i).cloned().unwrap_or_default(),
                };
                let running = st == DeviceState::Running;
                let inputs_good = running
                    && d.slots.iter().all(|s| {
                        s.subslots.iter().filter(|ss| ss.input_len > 0).all(|ss| rt.input(s.slot, ss.subslot).is_some_and(|(_, iops)| iops & GOOD != 0))
                    });
                let io = rt.snapshot();
                PnDeviceStatus {
                    station_name: d.station_name.clone(),
                    state,
                    detail,
                    inputs_good,
                    rx_frames: io.rx_frames.min(u32::MAX as u64) as u32,
                    tx_frames: io.tx_frames.min(u32::MAX as u64) as u32,
                }
            })
            .collect()
    }

    #[cfg(test)]
    pub fn states(&self) -> Vec<DeviceState> {
        self.ctrl.devices().iter().map(|d| d.state()).collect()
    }

    /// Releases the connections and stops the controller.
    pub fn stop(self) {
        self.ctrl.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fieldlink_core::net::memory::MemoryHub;
    use fieldlink_core::rpc::RPC_PORT;
    use fieldlink_core::sim::{SimConfig, SimDevice};
    use std::net::SocketAddrV4;

    /// The sample GSDML's simulated device with a 16-bit output module (slot 1) and a
    /// 16-bit input module (slot 2), as the IDE would configure it.
    fn config() -> Profinet {
        use fieldlink_core::config::DeviceEntry;
        use fieldlink_core::gsd::GsdFile;
        let xml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/GSDML-V2.35-FieldLink-SimDevice-20261217.xml")).unwrap();
        let gsd = GsdFile::parse(&xml, "sim.xml").unwrap();
        let mut e = DeviceEntry::new(&gsd, "DAP_1", "sim-dev-1", Ipv4Addr::new(192, 168, 0, 10));
        e.reduction_ratio = 4;
        e.slots = vec![fieldlink_core::config::SlotEntry::new(1, "IDM_DO16"), fieldlink_core::config::SlotEntry::new(2, "IDM_DI16")];
        let c = DeviceConfig::resolve(&e, std::slice::from_ref(&gsd)).unwrap();
        let mut next_i = 10u16;
        let mut next_q = 20u16;
        let device = pn::Device {
            station_name: c.station_name.clone(),
            ip: u32::from(c.ip),
            netmask: u32::from(c.netmask),
            gateway: u32::from(c.gateway),
            vendor_id: c.vendor_id,
            device_id: c.device_id,
            type_name: c.type_name.clone(),
            send_clock_factor: c.send_clock_factor,
            reduction_ratio: c.reduction_ratio,
            watchdog_factor: c.watchdog_factor,
            rt_class: c.rt_class,
            slots: c
                .slots
                .iter()
                .map(|s| pn::Slot {
                    slot: s.slot,
                    module_ident: s.module_ident,
                    name: s.name.clone(),
                    subslots: s
                        .subslots
                        .iter()
                        .map(|ss| {
                            let addr = |len: usize, next: &mut u16| {
                                if len == 0 {
                                    pn::NO_ADDR
                                } else {
                                    let a = *next;
                                    *next += len as u16;
                                    a
                                }
                            };
                            pn::Subslot {
                                subslot: ss.subslot,
                                api: ss.api,
                                ident: ss.ident,
                                name: ss.name.clone(),
                                input_len: ss.input_len as u16,
                                output_len: ss.output_len as u16,
                                i_addr: addr(ss.input_len, &mut next_i),
                                q_addr: addr(ss.output_len, &mut next_q),
                                records: ss.records.clone(),
                                in_swap: Vec::new(),
                                out_swap: Vec::new(),
                            }
                        })
                        .collect(),
                })
                .collect(),
        };
        Profinet { interface: "sim".into(), station_name: "rhubarbpi-controller".into(), devices: vec![device] }
    }

    #[test]
    fn finds_the_gateway() {
        let routes = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                      wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
                      eth0\t0000000A\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n\
                      eth0\t00000000\t0100000A\t0003\t0\t0\t100\t00000000\t0\t0\t0\n";
        assert_eq!(gateway(routes, "eth0"), Some(Ipv4Addr::new(10, 0, 0, 1)));
        assert_eq!(gateway(routes, "eth1"), None);
    }

    fn wait(mut f: impl FnMut() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn connects_and_exchanges_with_a_simulated_device() {
        let cfg = config();
        let d = &cfg.devices[0];
        let out = d.slots.iter().flat_map(|s| &s.subslots).find(|s| s.output_len == 2).unwrap().clone();
        let inp = d.slots.iter().flat_map(|s| &s.subslots).find(|s| s.input_len == 2).unwrap().clone();

        let hub = MemoryHub::new();
        let sim = SimDevice::spawn(
            hub.port([2, 0, 0, 0, 0x10, 1]),
            hub.udp_socket(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, RPC_PORT)),
            SimConfig {
                station_name: "sim-dev-1".into(),
                ip: Ipv4Addr::UNSPECIFIED,
                netmask: Ipv4Addr::UNSPECIFIED,
                vendor_id: d.vendor_id,
                device_id: d.device_id,
                type_name: "sim".into(),
                instance: 1,
                report_instance: true,
            },
        );
        let ip = Ipv4Addr::new(192, 168, 0, 1);
        let net = Network { link: hub.port([2, 0, 0, 0, 0, 1]), udp: hub.udp_socket(SocketAddrV4::new(ip, RPC_PORT)), ip, station_name: cfg.station_name.clone() };
        let mut b = Bridge::start(7, &cfg, net).unwrap();
        let mut logs = Vec::new();
        assert!(wait(|| {
            b.supervise(|l| logs.push(l));
            b.states()[0] == DeviceState::Running
        }), "{:?} {logs:?}", b.states());
        assert!(logs.iter().any(|l| l.contains("sim-dev-1: running")), "{logs:?}");

        // RUN: %QW20 goes out; the simulated device loops its outputs back to its inputs.
        let mut mem = vec![0u8; 4096];
        let q = (plc_vm::layout::Q_START + out.q_addr as u32) as usize;
        mem[q..q + 2].copy_from_slice(&[0xA5, 0x3C]);
        assert!(wait(|| {
            b.exchange(&mut mem, true);
            sim.outputs().windows(2).any(|w| w == [0xA5, 0x3C])
        }), "device outputs {:02x?}", sim.outputs());
        let i = (plc_vm::layout::I_START + inp.i_addr as u32) as usize;
        assert!(wait(|| {
            b.exchange(&mut mem, true);
            mem[i..i + 2] == [0xA5, 0x3C]
        }), "inputs {:02x?}", &mem[i..i + 2]);
        // COM_Read and COM_Write see good data.
        assert_eq!(b.exchange(&mut mem, true), pn::IoFaults::default());

        // The IDE's view: running, inputs good, frames flowing.
        let st = b.status();
        assert_eq!((st.len(), st[0].station_name.as_str(), st[0].state, st[0].inputs_good), (1, "sim-dev-1", pn_state::RUNNING, true), "{st:?}");
        assert!(st[0].rx_frames > 0 && st[0].tx_frames > 0 && st[0].detail.is_empty(), "{st:?}");

        // STOP: zeros go out (and come back), marked bad; the inputs stay good.
        let iops = {
            let o = b.ctrl.devices()[0].layout.output.object(1, out.subslot).unwrap();
            o.offset + o.len
        };
        assert_eq!(sim.outputs()[iops], GOOD);
        assert!(wait(|| {
            b.exchange(&mut mem, false);
            mem[i..i + 2] == [0, 0] && sim.outputs()[iops] == 0
        }));
        assert!(b.status()[0].inputs_good);
        // Back to RUN: good again, with the program's outputs.
        assert!(wait(|| {
            b.exchange(&mut mem, true);
            sim.outputs()[iops] == GOOD && mem[i..i + 2] == [0xA5, 0x3C]
        }));

        // The device goes away: inputs read 0, and the bridge connects it again.
        sim.stop();
        mem[q..q + 2].copy_from_slice(&[1, 2]);
        assert!(wait(|| {
            b.supervise(|_| {});
            b.states()[0] != DeviceState::Running
        }));
        let faults = b.exchange(&mut mem, true);
        assert_eq!(faults.status(i as u32, 2), pn::COM_READ_FAULT);
        assert_eq!(faults.status(q as u32, 2), pn::COM_WRITE_FAULT);
        assert_eq!(mem[i..i + 2], [0, 0]);
        // While it tries again, the IDE sees that it isn't running, and why.
        assert!(wait(|| {
            b.supervise(|_| {});
            let st = b.status();
            st[0].state != pn_state::RUNNING && !st[0].detail.is_empty()
        }), "{:?}", b.status());
        assert!(!b.status()[0].inputs_good);
        let off = all_offline(&cfg, "no eth0");
        assert_eq!((off[0].state, off[0].detail.as_str()), (pn_state::OFFLINE, "no eth0"));
        b.stop();
    }
}
