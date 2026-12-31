//! The device side: answers requests and runs the PLC. Each runtime supplies the
//! pins, the program storage and a clock.

use crate::msg::*;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::collections::VecDeque;
use alloc::vec::Vec;
use plc_vm::image::{checksum, Family, Image};
use plc_vm::runtime::{outputs_off, Gpio, Runtime};
use plc_vm::Ty;

/// Bytes of the stored project in one answer.
const SOURCE_PIECE: usize = 4096;

/// Where the program survives a power cycle.
pub trait Storage {
    fn load(&mut self) -> Option<Vec<u8>>;
    fn save(&mut self, image: &[u8]) -> Result<(), String>;
    fn erase(&mut self);
    /// Whether the PLC was in RUN when power was lost; it then starts by itself.
    fn run_on_boot(&mut self) -> bool;
    fn set_run_on_boot(&mut self, run: bool);
    /// The largest project this device keeps beside the program; 0 if it keeps none.
    fn max_source(&self) -> u32 {
        0
    }
    /// The stored project, with the checksum of the program it belongs to.
    fn load_source(&mut self) -> Option<(u32, Vec<u8>)> {
        None
    }
    fn save_source(&mut self, _program: u32, _source: &[u8]) -> Result<(), String> {
        Err("this device doesn't store projects".into())
    }
    fn erase_source(&mut self) {}
}

pub struct Config {
    pub family: Family,
    /// e.g. "RhubarbPi Studio runtime 0.1.0 for Raspberry Pi"
    pub runtime: String,
    pub max_image: u32,
    pub max_mem: u32,
    /// Microseconds since boot.
    pub clock: fn() -> u64,
    /// Instructions one OB may run before it counts as an endless loop.
    pub budget: u64,
    /// Trend samples kept until the IDE fetches them.
    pub sample_capacity: usize,
    /// How this device takes new runtime firmware from the IDE.
    pub firmware: FirmwareUpdate,
}

/// How a device takes new runtime firmware.
#[derive(Clone, Copy)]
pub enum FirmwareUpdate {
    /// Not from the IDE.
    None,
    /// It restarts into its USB bootloader, and the IDE copies a UF2 file to it (Pico).
    Bootloader,
    /// It receives the new program, which this function checks and installs, then
    /// restarts into it (Raspberry Pi).
    Replace { install: fn(&[u8]) -> Result<(), String>, max_size: u32 },
}

/// What the runtime must do once the answer to the last request has gone out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterReply {
    /// Restart into the USB bootloader (Pico).
    Bootloader,
    /// Restart the runtime program, which was just replaced (Raspberry Pi).
    Restart,
}

/// Records values after every cycle for the IDE's trends.
#[derive(Default)]
struct Sampler {
    points: Vec<(u32, Ty)>,
    samples: VecDeque<Sample>,
    /// Number of the next sample recorded.
    next: u32,
}

pub struct Server<G: Gpio, S: Storage> {
    pub rt: Option<Runtime>,
    pub hw: G,
    storage: S,
    cfg: Config,
    download: Option<(u32, Vec<u8>)>,
    cycle_us: u32,
    max_cycle_us: u32,
    /// Something worth logging happened (boot, download, start, fault...).
    pub events: Vec<String>,
    sampler: Sampler,
    /// Whether the device is on the network, and its IPv4 address, for the web server.
    net: (bool, u32),
    /// What the device's network is doing, e.g. "Wi-Fi: joining …", added to its
    /// name in the Hello answer so the IDE shows it.
    note: String,
    /// Unix time (UTC, ms) minus `now_ms`, once the device knows the date and time.
    wall_offset: Option<i64>,
    /// Until when (ms since boot) the clock counts as network time, which the
    /// program's SET_CLOCK and the IDE's SetClock don't override.
    network_until: Option<i64>,
    /// New runtime firmware being received.
    firmware: Option<(u32, Vec<u8>)>,
    /// Profinet IO device states, set by the runtime, with the program they are for.
    profinet_status: (u32, Vec<PnDeviceStatus>),
    after_reply: Option<AfterReply>,
    /// The project being received.
    source_in: Option<(u32, Vec<u8>)>,
    /// The project the loaded program was made from, if it is stored here.
    source: Option<Vec<u8>>,
}

impl<G: Gpio, S: Storage> Server<G, S> {
    pub fn new(hw: G, storage: S, cfg: Config) -> Self {
        let mut s = Server { rt: None, hw, storage, cfg, download: None, cycle_us: 0, max_cycle_us: 0, events: Vec::new(), sampler: Sampler::default(), net: (false, 0), note: String::new(), wall_offset: None, network_until: None, firmware: None, profinet_status: (0, Vec::new()), after_reply: None, source_in: None, source: None };
        s.boot();
        s
    }

    fn now_ms(&self) -> i64 {
        ((self.cfg.clock)() / 1000) as i64
    }

    fn boot(&mut self) {
        let Some(bytes) = self.storage.load() else {
            self.events.push("no program stored".into());
            return;
        };
        match self.load_image(&bytes) {
            Ok(()) => {
                // Only the project of this very program: not one left by an earlier one.
                let id = self.rt.as_ref().map(|rt| rt.id);
                self.source = self.storage.load_source().filter(|s| Some(s.0) == id).map(|s| s.1);
                if self.storage.run_on_boot() {
                    let r = self.start(true);
                    self.events.push(match r {
                        Ok(()) => "started in RUN after power-on".into(),
                        Err(e) => format!("start after power-on failed: {e}"),
                    });
                }
            }
            Err(e) => self.events.push(format!("stored program ignored: {e}")),
        }
    }

    /// Decodes an image and checks it fits this device, without changing anything.
    fn check(&self, bytes: &[u8]) -> Result<Runtime, String> {
        let image = Image::decode(bytes).map_err(|e| e.to_string())?;
        if image.family != self.cfg.family {
            return Err(format!("this program was built for {}, not for this device", image.device));
        }
        let mut rt = Runtime::load(image, checksum(bytes), self.cfg.max_mem)?;
        rt.plc.budget = self.cfg.budget;
        Ok(rt)
    }

    fn load_image(&mut self, bytes: &[u8]) -> Result<(), String> {
        let rt = self.check(bytes)?;
        self.install(rt);
        Ok(())
    }

    fn install(&mut self, rt: Runtime) {
        let name = rt.name.clone();
        if let Some(old) = &self.rt {
            outputs_off(&old.io, &mut self.hw);
        }
        self.hw.configure(&rt.io);
        outputs_off(&rt.io, &mut self.hw);
        let mut rt = rt;
        rt.set_network(self.net.0, self.net.1);
        self.rt = Some(rt);
        self.max_cycle_us = 0;
        // Addresses mean something else in the new program.
        self.sampler = Sampler::default();
        self.events.push(format!("loaded program \"{name}\""));
    }

    fn start(&mut self, warm: bool) -> Result<(), String> {
        let now = self.now_ms();
        let rt = self.rt.as_mut().ok_or("no program loaded")?;
        self.max_cycle_us = 0;
        rt.start(now, warm, &mut self.hw).map_err(|f| format!("startup failed: {}", f.at.fault))
    }

    pub fn status(&self) -> Status {
        let uptime_ms = self.now_ms() as u64;
        match &self.rt {
            None => Status {
                state: PlcState::NoProgram,
                program: None,
                fault: None,
                cycle_count: 0,
                overruns: 0,
                cycle_us: 0,
                max_cycle_us: 0,
                uptime_ms,
            },
            Some(rt) => Status {
                state: if rt.running() { PlcState::Run } else { PlcState::Stop },
                program: Some(ProgramInfo { name: rt.name.clone(), id: rt.id }),
                fault: rt.plc.fault.map(|f| FaultInfo { text: f.at.fault.to_string(), pc: f.at.pc, func: f.func }),
                cycle_count: rt.plc.cycle_count,
                overruns: rt.plc.overruns,
                cycle_us: self.cycle_us,
                max_cycle_us: self.max_cycle_us,
                uptime_ms,
            },
        }
    }

    /// Handles one received payload; returns the payload of the answer.
    pub fn handle(&mut self, payload: &[u8]) -> Vec<u8> {
        match Request::decode(payload) {
            Ok((seq, req)) => self.request(req).encode(seq),
            // Answered with the request's number, so that a newer IDE asking for something
            // this runtime doesn't know gets an error instead of waiting for a timeout.
            Err(e) => {
                let seq = payload.get(..2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
                Response::Error(format!("bad request: {e}")).encode(seq)
            }
        }
    }

    pub fn request(&mut self, req: Request) -> Response {
        let err = |m: &str| Response::Error(m.into());
        match req {
            Request::Hello => Response::Info(DeviceInfo {
                protocol: PROTOCOL_VERSION,
                runtime: if self.note.is_empty() { self.cfg.runtime.clone() } else { format!("{} · {}", self.cfg.runtime, self.note) },
                family: match self.cfg.family {
                    Family::RaspberryPi => 0,
                    Family::Pico => 1,
                },
                max_image: self.cfg.max_image,
                max_mem: self.cfg.max_mem,
            }),
            Request::Status => Response::Status(self.status()),
            Request::Start { warm } => match self.start(warm) {
                Ok(()) => {
                    self.storage.set_run_on_boot(true);
                    self.events.push(format!("RUN ({} restart)", if warm { "warm" } else { "cold" }));
                    Response::Ok
                }
                Err(e) => Response::Error(e),
            },
            Request::Stop => {
                if let Some(rt) = &mut self.rt {
                    rt.stop(&mut self.hw);
                }
                self.storage.set_run_on_boot(false);
                self.events.push("STOP".into());
                Response::Ok
            }
            Request::DownloadBegin { size } => {
                if size > self.cfg.max_image {
                    return Response::Error(format!("the program is {size} bytes; this device takes at most {}", self.cfg.max_image));
                }
                self.download = Some((size, Vec::with_capacity(size as usize)));
                Response::Ok
            }
            Request::DownloadChunk { offset, data } => {
                let Some((size, buf)) = &mut self.download else { return err("no download in progress") };
                if offset as usize != buf.len() || buf.len() + data.len() > *size as usize {
                    self.download = None;
                    return err("download chunks out of order; start again");
                }
                buf.extend_from_slice(&data);
                Response::Ok
            }
            Request::DownloadEnd => {
                let Some((size, buf)) = self.download.take() else { return err("no download in progress") };
                if buf.len() != size as usize {
                    return err("download incomplete");
                }
                // Check before touching the running program.
                let new = match self.check(&buf) {
                    Ok(rt) => rt,
                    Err(e) => return Response::Error(e),
                };
                if let Some(rt) = &mut self.rt {
                    rt.stop(&mut self.hw);
                }
                self.rt = None;
                self.storage.set_run_on_boot(false);
                self.forget_source();
                self.install(new);
                match self.storage.save(&buf) {
                    Ok(()) => Response::Ok,
                    Err(e) => Response::Error(format!("loaded, but could not be stored: {e}")),
                }
            }
            Request::Erase => {
                if let Some(rt) = &mut self.rt {
                    rt.stop(&mut self.hw);
                }
                self.rt = None;
                self.storage.erase();
                self.forget_source();
                self.storage.set_run_on_boot(false);
                self.events.push("program erased".into());
                Response::Ok
            }
            Request::Read { addr, len } => {
                let Some(rt) = &self.rt else { return err("no program loaded") };
                let mem = &rt.plc.vm.mem;
                let (a, n) = (addr as usize, len as usize);
                match mem.get(a..a.saturating_add(n)) {
                    Some(bytes) if n <= 4096 => Response::Data(bytes.to_vec()),
                    _ => err("address outside PLC memory"),
                }
            }
            Request::Write { addr, data } => {
                let Some(rt) = &mut self.rt else { return err("no program loaded") };
                let a = addr as usize;
                match rt.plc.vm.mem.get_mut(a..a.saturating_add(data.len())) {
                    Some(dst) => {
                        dst.copy_from_slice(&data);
                        Response::Ok
                    }
                    None => err("address outside PLC memory"),
                }
            }
            Request::ReadTraces => match &self.rt {
                Some(rt) => Response::Data(rt.plc.vm.traces.clone()),
                None => err("no program loaded"),
            },
            Request::ReadInstances => match &self.rt {
                Some(rt) => Response::Data(rt.plc.vm.last_instance.iter().flat_map(|a| a.to_le_bytes()).collect()),
                None => err("no program loaded"),
            },
            Request::WriteValue { addr, ty, value } => {
                let Some(rt) = &mut self.rt else { return err("no program loaded") };
                match rt.plc.vm.write(ty, addr, value) {
                    Ok(()) => Response::Ok,
                    Err(e) => Response::Error(e.to_string()),
                }
            }
            Request::SampleConfig { points } => {
                let Some(rt) = &self.rt else { return err("no program loaded") };
                if let Some((a, _)) = points.iter().find(|(a, t)| rt.plc.vm.read(*t, *a).is_err()) {
                    return Response::Error(format!("bit address {a} is outside PLC memory"));
                }
                self.sampler = Sampler { points, ..Sampler::default() };
                Response::Ok
            }
            Request::ProfinetStatus => {
                // Only the states for the program that is loaded now.
                let (id, list) = &self.profinet_status;
                let current = self.rt.as_ref().filter(|rt| rt.id == *id && rt.profinet.is_some());
                Response::Profinet(if current.is_some() { list.clone() } else { Vec::new() })
            }
            Request::SourceBegin { size } => match self.storage.max_source() {
                0 => err("this device doesn't store projects"),
                max if size > max => Response::Error(format!("the project is {size} bytes; this device stores at most {max}")),
                _ => {
                    self.source_in = Some((size, Vec::with_capacity(size as usize)));
                    Response::Ok
                }
            },
            Request::SourceChunk { offset, data } => {
                let Some((size, buf)) = &mut self.source_in else { return err("no project transfer in progress") };
                if offset as usize != buf.len() || buf.len() + data.len() > *size as usize {
                    self.source_in = None;
                    return err("project chunks out of order; start again");
                }
                buf.extend_from_slice(&data);
                Response::Ok
            }
            Request::SourceEnd { program } => {
                let Some((size, buf)) = self.source_in.take() else { return err("no project transfer in progress") };
                if buf.len() != size as usize || buf.is_empty() {
                    return err("project transfer incomplete");
                }
                if self.rt.as_ref().map(|rt| rt.id) != Some(program) {
                    return err("the project belongs to another program than the one loaded");
                }
                match self.storage.save_source(program, &buf) {
                    Ok(()) => {
                        self.source = Some(buf);
                        self.events.push("project stored with the program".into());
                        Response::Ok
                    }
                    Err(e) => Response::Error(e),
                }
            }
            Request::ReadSource { offset } => {
                let source = self.source.as_deref().unwrap_or(&[]);
                let from = (offset as usize).min(source.len());
                let to = (from + SOURCE_PIECE).min(source.len());
                Response::Source { program: self.rt.as_ref().map_or(0, |rt| rt.id), size: source.len() as u32, data: source[from..to].to_vec() }
            }
            Request::SetClock { unix_ms } => {
                self.set_wall_clock(unix_ms as i64);
                Response::Ok
            }
            Request::Bootloader => match self.cfg.firmware {
                FirmwareUpdate::Bootloader => {
                    if let Some(rt) = &mut self.rt {
                        rt.stop(&mut self.hw);
                    }
                    self.events.push("restarting into the USB bootloader".into());
                    self.after_reply = Some(AfterReply::Bootloader);
                    Response::Ok
                }
                _ => err("this device has no USB bootloader"),
            },
            Request::FirmwareBegin { size } => match self.cfg.firmware {
                FirmwareUpdate::Replace { max_size, .. } if size <= max_size => {
                    self.firmware = Some((size, Vec::with_capacity(size as usize)));
                    Response::Ok
                }
                FirmwareUpdate::Replace { max_size, .. } => Response::Error(format!("the runtime is {size} bytes; at most {max_size} can be sent")),
                FirmwareUpdate::Bootloader => err("this device takes new firmware through its USB bootloader"),
                FirmwareUpdate::None => err("this device can't take new firmware from the IDE"),
            },
            Request::FirmwareChunk { offset, data } => {
                let Some((size, buf)) = &mut self.firmware else { return err("no firmware transfer in progress") };
                if offset as usize != buf.len() || buf.len() + data.len() > *size as usize {
                    self.firmware = None;
                    return err("firmware chunks out of order; start again");
                }
                buf.extend_from_slice(&data);
                Response::Ok
            }
            Request::FirmwareEnd => {
                let Some((size, buf)) = self.firmware.take() else { return err("no firmware transfer in progress") };
                let FirmwareUpdate::Replace { install, .. } = self.cfg.firmware else { return err("no firmware transfer in progress") };
                if buf.len() != size as usize {
                    return err("firmware transfer incomplete");
                }
                match install(&buf) {
                    Ok(()) => {
                        if let Some(rt) = &mut self.rt {
                            rt.stop(&mut self.hw);
                        }
                        self.events.push("new runtime installed; restarting".into());
                        self.after_reply = Some(AfterReply::Restart);
                        Response::Ok
                    }
                    Err(e) => Response::Error(e),
                }
            }
            Request::ReadSamples { from } => {
                let s = &self.sampler;
                let len = s.samples.len() as u32;
                // Samples from `from` up to now; fewer if the oldest were dropped (or
                // `from` is in the future, after a restart of the device).
                let wanted = s.next.wrapping_sub(from);
                let n = if wanted > len { len } else { wanted };
                let first = s.next.wrapping_sub(n);
                // Stay well inside one frame.
                let per = 4 + 8 * s.points.len();
                let max = (crate::frame::MAX_PAYLOAD - 64) / per;
                let samples = s.samples.iter().skip((len - n) as usize).take(max).cloned().collect();
                Response::Samples(Samples { first, samples })
            }
        }
    }

    fn forget_source(&mut self) {
        self.source_in = None;
        self.source = None;
        self.storage.erase_source();
    }

    /// The web server of the loaded program, if it has one: its port and Wi-Fi.
    pub fn web(&self) -> Option<&plc_vm::web::WebServer> {
        self.rt.as_ref()?.web.as_ref()
    }

    /// Answers a request to the program's web server (empty if it has none).
    pub fn web_request(&mut self, req: &[u8]) -> Vec<u8> {
        let now = self.now_ms();
        self.rt.as_mut().map(|rt| rt.web_request(req, now)).unwrap_or_default()
    }

    /// The OPC UA server of the loaded program, if it has one, with the image's
    /// checksum (it changes with every download).
    pub fn opcua(&self) -> Option<(u32, &str, &plc_vm::opcua::OpcUaServer)> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, rt.name.as_str(), rt.opcua.as_ref()?))
    }

    /// Exchanges values with the program's OPC UA server between two cycles: see
    /// [`plc_vm::runtime::Runtime::opcua_exchange`]. Also gives the image's checksum,
    /// so the caller notices a new program.
    pub fn opcua_exchange(&mut self, writes: &[(usize, u64)]) -> Option<(u32, plc_vm::runtime::OpcUaExchange)> {
        let rt = self.rt.as_mut()?;
        let x = rt.opcua_exchange(writes)?;
        Some((rt.id, x))
    }

    /// The Modbus server and clients of the loaded program, with the image's checksum
    /// (it changes with every download).
    pub fn modbus(&self) -> Option<(u32, Option<&plc_vm::modbus::ModbusServer>, &[plc_vm::modbus::ModbusClient])> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, rt.modbus_server.as_ref(), &rt.modbus_clients))
    }

    /// The Modbus RTU masters and slaves of the loaded program, with the image's checksum.
    pub fn rtu(&self) -> Option<(u32, &[plc_vm::rtu::RtuMaster], &[plc_vm::rtu::RtuSlave])> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, &rt.rtu_masters, &rt.rtu_slaves))
    }

    /// The EtherNet/IP adapter of the loaded program, if it has one, with the image's checksum.
    pub fn enip(&self) -> Option<(u32, Option<&plc_vm::enip::Adapter>)> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, rt.enip.as_ref()))
    }

    /// The PROFINET device of the loaded program, if it has one, with the image's checksum.
    pub fn pn_device(&self) -> Option<(u32, Option<&plc_vm::pndev::Device>)> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, rt.pndev.as_ref()))
    }

    /// The EtherNet/IP clients of the loaded program, with the image's checksum.
    pub fn logix(&self) -> Option<(u32, &[plc_vm::logix::LogixClient])> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, &rt.logix_clients))
    }

    /// The CSV file objects of the loaded program, with the image's checksum.
    pub fn csv(&self) -> Option<(u32, &[plc_vm::csv::CsvObject])> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, &rt.csv))
    }

    /// The CSV requests made since the last call, if the program with checksum `id` is
    /// loaded, with the run they are from: see [`plc_vm::runtime::Runtime::csv_take`].
    pub fn csv_take(&mut self, id: u32) -> Option<(u32, Vec<plc_vm::csv::Job>)> {
        self.rt.as_mut().filter(|rt| rt.id == id).map(|rt| rt.csv_take())
    }

    /// Gives a CSV object the result of its request, between two cycles.
    pub fn csv_finish(&mut self, id: u32, run: u32, object: usize, request: i32, r: &plc_vm::csv::Outcome) {
        if let Some(rt) = self.rt.as_mut().filter(|rt| rt.id == id) {
            rt.csv_finish(run, object, request, r);
        }
    }

    /// The Profinet IO devices of the loaded program, with the image's checksum.
    pub fn profinet(&self) -> Option<(u32, &plc_vm::profinet::Profinet)> {
        let rt = self.rt.as_ref()?;
        Some((rt.id, rt.profinet.as_ref()?))
    }

    /// Runs `f` on the PLC memory (between two cycles), with whether the PLC is in
    /// RUN, if the program with checksum `id` is loaded.
    pub fn with_memory<R>(&mut self, id: u32, f: impl FnOnce(&mut [u8], bool) -> R) -> Option<R> {
        let rt = self.rt.as_mut().filter(|rt| rt.id == id)?;
        let running = rt.running();
        Some(f(&mut rt.plc.vm.mem, running))
    }

    /// Like [`Server::with_memory`], for the Profinet controller: `f` also says which IO
    /// bytes have no good data, for COM_Read and COM_Write in the program.
    pub fn profinet_exchange(&mut self, id: u32, f: impl FnOnce(&mut [u8], bool) -> plc_vm::profinet::IoFaults) {
        if let Some(rt) = self.rt.as_mut().filter(|rt| rt.id == id) {
            let running = rt.running();
            rt.plc.vm.io_faults = f(&mut rt.plc.vm.mem, running);
        }
    }

    /// Tells the program's OPC UA block whether the server listens, and the IPv4 address.
    pub fn set_opcua_network(&mut self, up: bool, ip: u32) {
        if let Some(rt) = self.rt.as_mut() {
            rt.set_opcua_network(up, ip);
        }
    }

    /// Tells the program whether the device is on the network, and its IPv4 address
    /// (192.168.1.5 = 0xC0A80105; 0 when unknown).
    /// Sets the Profinet IO device states for the program with checksum `id`, in the
    /// order of its configuration, for the IDE to show.
    /// Names and details are shortened so 32 devices fit one answer.
    pub fn set_profinet_status(&mut self, id: u32, mut list: Vec<PnDeviceStatus>) {
        fn cut(s: &mut String, max: usize) {
            if s.len() > max {
                let mut end = max;
                while !s.is_char_boundary(end) {
                    end -= 1;
                }
                s.truncate(end);
            }
        }
        list.truncate(plc_vm::profinet::MAX_DEVICES);
        for d in &mut list {
            cut(&mut d.station_name, 64);
            cut(&mut d.detail, 128);
        }
        self.profinet_status = (id, list);
    }

    /// Sets the network note shown after the runtime's name (empty: none).
    pub fn set_note(&mut self, note: &str) {
        if self.note != note {
            self.note = note.into();
        }
    }

    /// Sets the date and time (Unix time, UTC, ms) for the date and time system tags,
    /// from a source without network time (the IDE's computer). Ignored while the
    /// device has network time.
    pub fn set_wall_clock(&mut self, unix_ms: i64) {
        if !self.has_network_time() {
            self.wall_offset = Some(unix_ms - self.now_ms());
        }
    }

    /// Sets the date and time (Unix time, UTC, ms) from the network (NTP, or a
    /// system clock kept by NTP). It wins over SET_CLOCK in the program for
    /// `valid_ms`; call again before that runs out.
    pub fn set_network_clock(&mut self, unix_ms: i64, valid_ms: i64) {
        let now = self.now_ms();
        self.wall_offset = Some(unix_ms - now);
        self.network_until = Some(now + valid_ms);
    }

    /// Whether the clock comes from the network just now.
    pub fn has_network_time(&self) -> bool {
        self.network_until.is_some_and(|t| self.now_ms() < t)
    }

    /// Whether the device knows the date and time.
    pub fn has_wall_clock(&self) -> bool {
        self.wall_offset.is_some()
    }

    /// Changes how the device takes new firmware.
    pub fn set_firmware(&mut self, f: FirmwareUpdate) {
        self.cfg.firmware = f;
    }

    /// What to do now that the last answer has been sent, if anything.
    pub fn take_after_reply(&mut self) -> Option<AfterReply> {
        self.after_reply.take()
    }

    pub fn set_network(&mut self, up: bool, ip: u32) {
        self.net = (up, ip);
        if let Some(rt) = &mut self.rt {
            rt.set_network(up, ip);
        }
    }

    /// Runs the PLC. Returns the time (ms since boot) it next needs attention.
    pub fn poll(&mut self) -> i64 {
        let t0 = (self.cfg.clock)();
        let now = (t0 / 1000) as i64;
        let Some(rt) = &mut self.rt else { return now + 100 };
        rt.plc.vm.wall_offset = self.wall_offset;
        rt.plc.vm.network_time = self.network_until.is_some_and(|t| now < t);
        let before = rt.plc.cycle_count;
        let had_fault = rt.plc.fault.is_some();
        let next = rt.poll(now, &mut self.hw);
        if core::mem::take(&mut rt.plc.vm.clock_set_by_program) {
            self.wall_offset = rt.plc.vm.wall_offset;
            self.events.push("clock set by the program (SET_CLOCK)".into());
        }
        if rt.plc.cycle_count != before {
            self.cycle_us = ((self.cfg.clock)() - t0) as u32;
            self.max_cycle_us = self.max_cycle_us.max(self.cycle_us);
            let s = &mut self.sampler;
            if !s.points.is_empty() {
                let values = s.points.iter().map(|(a, t)| rt.plc.vm.read(*t, *a).unwrap_or(0)).collect();
                s.samples.push_back(Sample { t_ms: now as u32, values });
                s.next = s.next.wrapping_add(1);
                while s.samples.len() > self.cfg.sample_capacity {
                    s.samples.pop_front();
                }
            }
        }
        if !had_fault && let Some(f) = rt.plc.fault {
            self.events.push(format!("STOP: {} (function {}, pc {})", f.at.fault, f.func, f.at.pc));
        }
        next
    }
}
