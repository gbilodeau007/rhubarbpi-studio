//! The Profinet IO controller of the loaded program (fieldlink crates).
//!
//! A [`Bridge`] runs FieldLink's controller for the program's devices: it connects
//! them, tries again every few seconds while one is not exchanging data, and between
//! two cycles copies their input data into the inputs (`%I`) and the outputs (`%Q`)
//! into their output data ([`Bridge::exchange`]). In STOP the devices get zeros.

use fieldlink_core::config::{DeviceConfig, SlotCfg, SubslotCfg};
use fieldlink_core::controller::{Controller, DeviceState, Network};
use plc_vm::profinet::{self as pn, Profinet};
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a device that is not exchanging data waits before the next try.
pub const RETRY: Duration = Duration::from_secs(5);
/// IOPS / IOCS "good".
const GOOD: u8 = 0x80;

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
    let udp = fnet::OsUdpSocket::bind(ip, fieldlink_core::rpc::RPC_PORT)
        .map_err(|e| format!("cannot open UDP port {} on {ip}: {e}", fieldlink_core::rpc::RPC_PORT))?;
    Ok(Network { link, udp: Arc::new(udp), ip, station_name: cfg.station_name.clone() })
}

pub struct Bridge {
    /// Checksum of the program it runs for.
    pub id: u32,
    cfg: Profinet,
    ctrl: Controller,
    /// Last state seen of each device, and when it last left "running" (or started).
    seen: Vec<(DeviceState, Instant)>,
    log_at: usize,
}

impl Bridge {
    /// Starts the controller and connects every device.
    pub fn start(id: u32, cfg: &Profinet, net: Network) -> Result<Bridge, String> {
        let devices = cfg.devices.iter().map(device_config).collect();
        let ctrl = Controller::start(net, devices).map_err(|e| format!("{e:#}"))?;
        ctrl.connect_all();
        let now = Instant::now();
        let seen = cfg.devices.iter().map(|_| (DeviceState::Offline, now)).collect();
        Ok(Bridge { id, cfg: cfg.clone(), ctrl, seen, log_at: 0 })
    }

    /// Between two cycles: inputs of the devices that exchange data (zeros for the
    /// others) into `mem`, and the outputs to the devices (zeros when not `running`).
    pub fn exchange(&self, mem: &mut [u8], running: bool) {
        for (d, rt) in self.cfg.devices.iter().zip(self.ctrl.devices()) {
            let live = rt.state() == DeviceState::Running;
            for s in d.slots.iter() {
                for ss in &s.subslots {
                    if ss.input_len > 0 {
                        let data = live.then(|| rt.input(s.slot, ss.subslot)).flatten().filter(|(_, iops)| iops & GOOD != 0);
                        pn::put_inputs(mem, ss, data.as_ref().map(|(v, _)| v.as_slice()));
                    }
                    if ss.output_len > 0 {
                        let out = if running { pn::outputs(mem, ss) } else { None };
                        let out = out.unwrap_or_else(|| vec![0; ss.output_len as usize]);
                        let _ = rt.set_output(s.slot, ss.subslot, 0, &out);
                    }
                }
            }
        }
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
                    log(format!("Profinet {}: {}", rt.cfg.station_name, st.label()));
                }
                *last = st.clone();
                *since = now;
            }
            if matches!(st, DeviceState::Offline | DeviceState::Error(_)) && now.duration_since(*since) >= RETRY {
                *since = now;
                self.ctrl.connect(i);
            }
        }
        for l in self.ctrl.log_lines(self.log_at) {
            self.log_at += 1;
            log(format!("Profinet: {}", l.text));
        }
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

        // STOP: zeros go out (and come back).
        assert!(wait(|| {
            b.exchange(&mut mem, false);
            mem[i..i + 2] == [0, 0]
        }));

        // The device goes away: inputs read 0, and the bridge connects it again.
        sim.stop();
        mem[q..q + 2].copy_from_slice(&[1, 2]);
        assert!(wait(|| {
            b.supervise(|_| {});
            b.states()[0] != DeviceState::Running
        }));
        b.exchange(&mut mem, true);
        assert_eq!(mem[i..i + 2], [0, 0]);
        b.stop();
    }
}
