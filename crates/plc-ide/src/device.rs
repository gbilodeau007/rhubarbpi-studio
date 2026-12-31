//! Talking to a real PLC: connection, download, start/stop and status, from a
//! background thread so the window never waits on the network or USB.

use crate::style::palette;
use egui::{Color32, RichText};
use plc_core::io::Family;
use plc_core::Project;
use plc_link::client::Client;
use crate::online::Snapshot;
use plc_link::{DeviceInfo, PlcState, Request, Response, Sample, Status};
use plc_vm::Ty;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Why a device can't run a program's web server, if it can't: a Pico whose firmware
/// was built without Wi-Fi (its runtime name says "Pico W" or "Pico 2 W" when it has it).
pub fn web_server_problem(info: &DeviceInfo) -> Option<String> {
    let wifi = info.runtime.contains("Pico W") || info.runtime.contains("Pico 2 W");
    (info.family == 1 && !wifi).then(|| {
        format!(
            "This program has a web server, but the device runs firmware without Wi-Fi ({}). \
             Flash the Pico W firmware (rhubarbpi-picow-rp2040 or rhubarbpi-pico2w-rp2350) onto a Pico W or Pico 2 W, then download again.",
            info.runtime
        )
    })
}

/// Why a device can't run a program's OPC UA server, if it can't: a Pico.
pub fn opcua_problem(info: &DeviceInfo) -> Option<String> {
    (info.family == 1).then(|| {
        format!(
            "This program has an OPC UA server (TPO_OPCUA), which runs only on a Raspberry Pi; the device is a Pico ({}).",
            info.runtime
        )
    })
}

/// Why a device can't run a program's Modbus server or clients, if it can't: a Pico.
pub fn modbus_problem(info: &DeviceInfo) -> Option<String> {
    (info.family == 1).then(|| {
        format!(
            "This program has a Modbus TCP server or client (TPO_ModbusServer, TPO_ModbusClient), which run only on a Raspberry Pi; the device is a Pico ({}).",
            info.runtime
        )
    })
}

/// Why a device can't run a program's Modbus RTU objects, if it can't: a Pico.
pub fn rtu_problem(info: &DeviceInfo) -> Option<String> {
    (info.family == 1).then(|| {
        format!(
            "This program has a Modbus RTU master or slave (TPO_ModbusRTUMaster, TPO_ModbusRTUSlave), which run only on a Raspberry Pi; the device is a Pico ({}).",
            info.runtime
        )
    })
}

/// Why a device can't run a program's EtherNet/IP clients, if it can't: a Pico.
pub fn logix_problem(info: &DeviceInfo) -> Option<String> {
    (info.family == 1).then(|| {
        format!(
            "This program has an EtherNet/IP client (TPO_LogixClient), which runs only on a Raspberry Pi; the device is a Pico ({}).",
            info.runtime
        )
    })
}

/// Why a device can't be a program's EtherNet/IP adapter, if it can't: a Pico.
pub fn enip_problem(info: &DeviceInfo) -> Option<String> {
    (info.family == 1).then(|| {
        format!(
            "This program makes the PLC an EtherNet/IP adapter (TPO_EtherNetIP), which only a Raspberry Pi can be; the device is a Pico ({}).",
            info.runtime
        )
    })
}

/// Why a device can't be a program's PROFINET device, if it can't: a Pico.
pub fn pn_device_problem(info: &DeviceInfo) -> Option<String> {
    (info.family == 1).then(|| {
        format!(
            "This program makes the PLC a PROFINET device (TPO_Profinet), which only a Raspberry Pi can be; the device is a Pico ({}).",
            info.runtime
        )
    })
}

/// Why a device can't keep a program's CSV files, if it can't: a Pico.
pub fn csv_problem(info: &DeviceInfo) -> Option<String> {
    (info.family == 1).then(|| {
        format!(
            "This program keeps CSV files (TPO_CSV), which only a Raspberry Pi can; the device is a Pico ({}).",
            info.runtime
        )
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Tcp { host: String, port: u16 },
    Serial { path: String },
}

impl Target {
    pub fn describe(&self) -> String {
        match self {
            Target::Tcp { host, port } => format!("{host}:{port}"),
            Target::Serial { path } => path.clone(),
        }
    }
}

enum Cmd {
    Connect(Target),
    Disconnect,
    /// Image bytes, and whether to start (cold) afterwards.
    /// The project comes along for a Raspberry Pi to keep.
    Download { image: Vec<u8>, source: Option<Vec<u8>>, start: bool },
    /// Reads the project stored on the device.
    Upload,
    Start(bool),
    Stop,
    /// A watch table "modify": bit address, type, raw value, and the operand for messages.
    WriteValue(u32, Ty, u64, String),
    /// Record these values every cycle for a trend; empty stops recording.
    Sample(Vec<(u32, Ty)>),
    /// New runtime firmware (checked already) for a device of this family, at this
    /// target (to reconnect afterwards).
    UpdateRuntime { bytes: Vec<u8>, family: Family, target: Option<Target> },
}

/// What the worker knows, shared with the UI.
#[derive(Default)]
pub struct LinkState {
    pub target: Option<Target>,
    pub connecting: bool,
    pub info: Option<DeviceInfo>,
    pub status: Option<Status>,
    /// A running operation, with progress 0..1.
    pub busy: Option<(String, f32)>,
    pub error: Option<String>,
    pub log: Vec<String>,
    /// Set by the UI while it monitors: how many bytes of PLC memory to read (the
    /// static area of the program it expects to find).
    pub monitor: Option<u32>,
    /// Device memory as last read while monitoring.
    pub snapshot: Option<Snapshot>,
    /// Trend samples fetched and not yet taken by the UI.
    pub samples: Vec<Sample>,
    /// Some samples were dropped on the device before they could be fetched.
    pub samples_lost: bool,
    /// Last failed watch table write.
    pub write_error: Option<String>,
    /// The Profinet IO devices' states, while a Raspberry Pi with a program is connected.
    pub profinet: Option<PnOnline>,
    /// A project read from the device and not yet taken by the UI.
    pub uploaded: Option<Vec<u8>>,
}

/// What the device says about its Profinet IO devices.
#[derive(Debug, Clone, PartialEq)]
pub enum PnOnline {
    /// The states, in the order of the program's configuration (empty: no devices),
    /// for the program with this checksum.
    Devices { program: u32, list: Vec<plc_link::msg::PnDeviceStatus> },
    /// The runtime doesn't report them; why.
    Unsupported(String),
}

/// How often a Raspberry Pi is asked for its Profinet IO devices' states.
const PROFINET_EVERY: Duration = Duration::from_secs(1);

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub struct DeviceLink {
    tx: Sender<Cmd>,
    pub state: Arc<Mutex<LinkState>>,
}

impl DeviceLink {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        let state = Arc::new(Mutex::new(LinkState::default()));
        let st = state.clone();
        std::thread::Builder::new().name("device-link".into()).spawn(move || worker(rx, st, ctx)).expect("spawn device thread");
        DeviceLink { tx, state }
    }

    fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    pub fn connect(&self, t: Target) {
        self.send(Cmd::Connect(t));
    }
    pub fn disconnect(&self) {
        self.send(Cmd::Disconnect);
    }
    pub fn download(&self, image: Vec<u8>, source: Option<Vec<u8>>, start: bool) {
        self.send(Cmd::Download { image, source, start });
    }
    pub fn upload(&self) {
        self.send(Cmd::Upload);
    }
    pub fn start(&self, warm: bool) {
        self.send(Cmd::Start(warm));
    }
    pub fn stop(&self) {
        self.send(Cmd::Stop);
    }
    pub fn write_value(&self, addr: u32, ty: Ty, raw: u64, operand: &str) {
        self.send(Cmd::WriteValue(addr, ty, raw, operand.into()));
    }
    pub fn sample(&self, points: Vec<(u32, Ty)>) {
        self.send(Cmd::Sample(points));
    }
    pub fn update_runtime(&self, bytes: Vec<u8>, family: Family, target: Option<Target>) {
        self.send(Cmd::UpdateRuntime { bytes, family, target });
    }
    pub fn connected(&self) -> bool {
        self.state.lock().unwrap().info.is_some()
    }
    /// What the connected device said about itself.
    pub fn info(&self) -> Option<DeviceInfo> {
        self.state.lock().unwrap().info.clone()
    }
    /// Image id of the program on the device, if it has one.
    pub fn program_id(&self) -> Option<u32> {
        self.state.lock().unwrap().status.as_ref()?.program.as_ref().map(|p| p.id)
    }
}

/// What to add to a refused download when the runtime is older than the program needs:
/// it doesn't know a newer instruction, or a newer block.
fn older_runtime_hint(e: &str) -> &'static str {
    if e.contains("unknown instruction") || e.contains("invalid function block") {
        ". The program uses something this runtime is too old for (SET_CLOCK needs runtime 0.7 or later, RET_VAL of COM_Read and COM_Write 0.10, TPO_LogixClient 0.15, TPO_CSV, Modbus RTU, TPO_EtherNetIP and TPO_Profinet 0.16): update it with ⬆ Update runtime…"
    } else {
        ""
    }
}

/// Reads the memory monitoring needs.
fn snapshot(c: &mut Client<Box<dyn Stream>>, program: u32, bytes: u32) -> std::io::Result<Snapshot> {
    let mut mem = Vec::with_capacity(bytes as usize);
    while (mem.len() as u32) < bytes {
        let len = (bytes - mem.len() as u32).min(4096) as u16;
        mem.extend(c.data(&Request::Read { addr: mem.len() as u32, len })?);
    }
    let traces = c.data(&Request::ReadTraces)?;
    let inst = c.data(&Request::ReadInstances)?;
    let instances = inst.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
    Ok(Snapshot { program, mem, traces, instances })
}

fn open(t: &Target) -> std::io::Result<Box<dyn Stream>> {
    match t {
        Target::Tcp { host, port } => {
            let addr = (host.as_str(), *port)
                .to_socket_addrs()?
                .next()
                .ok_or_else(|| std::io::Error::other(format!("cannot resolve {host}")))?;
            let s = TcpStream::connect_timeout(&addr, Duration::from_secs(3))?;
            s.set_read_timeout(Some(Duration::from_millis(100)))?;
            s.set_nodelay(true)?;
            Ok(Box::new(s))
        }
        Target::Serial { path } => {
            let port = serialport::new(path, 115_200).timeout(Duration::from_millis(100)).open().map_err(std::io::Error::other)?;
            Ok(Box::new(port))
        }
    }
}

/// Opens the connection and greets the device. A runtime that knows the time
/// request gets this computer's clock, for the date and time tags of a device
/// that can't get it from the network.
fn connect(t: &Target) -> std::io::Result<(Client<Box<dyn Stream>>, DeviceInfo)> {
    let mut c = Client::new(open(t)?);
    let info = c.hello()?;
    if crate::firmware::knows_v04_requests(&info.runtime)
        && let Ok(unix) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
    {
        c.ok(&Request::SetClock { unix_ms: unix.as_millis() as u64 })?;
    }
    Ok((c, info))
}

const NO_SOURCES: &str = "this runtime can't store projects: update it to 0.15 or newer";

/// Whether an answer means that the runtime is too old to know the request.
fn unknown_request(e: &str) -> bool {
    e.starts_with("bad request")
}

/// Gives the device the project its program was made from. The inner error says why it
/// doesn't keep it, which is no reason for the download to fail.
fn store_source<T: Read + Write>(c: &mut Client<T>, program: u32, source: &[u8]) -> std::io::Result<Result<(), String>> {
    if !crate::firmware::knows_v04_requests(&c.hello()?.runtime) {
        return Ok(Err(NO_SOURCES.into()));
    }
    Ok(c.store_source(program, source)?.map_err(|e| if unknown_request(&e) { NO_SOURCES.into() } else { e }))
}

/// Reads the project stored on the device.
fn read_source<T: Read + Write>(c: &mut Client<T>, progress: impl FnMut(usize, usize)) -> std::io::Result<Vec<u8>> {
    let err = |m: &str| std::io::Error::other(format!("Upload: {m}"));
    if !crate::firmware::knows_v04_requests(&c.hello()?.runtime) {
        return Err(err(NO_SOURCES));
    }
    match c.read_source(progress) {
        Ok(Some(source)) => Ok(source),
        Ok(None) => Err(err("there is no project on the device. It is stored with a download from RhubarbPi Studio 0.15 or newer to a runtime 0.15 or newer")),
        Err(e) if e.kind() != std::io::ErrorKind::Other => Err(e),
        Err(e) if unknown_request(&e.to_string()) => Err(err(NO_SOURCES)),
        Err(e) => Err(err(&e.to_string())),
    }
}

/// How often a connected device is asked again for its description.
const INFO_EVERY: Duration = Duration::from_secs(5);

fn worker(rx: Receiver<Cmd>, st: Arc<Mutex<LinkState>>, ctx: egui::Context) {
    let mut client: Option<Client<Box<dyn Stream>>> = None;
    let set = |f: &mut dyn FnMut(&mut LinkState)| {
        f(&mut st.lock().unwrap());
        ctx.request_repaint();
    };
    let log = |msg: String| {
        let mut s = st.lock().unwrap();
        s.log.push(msg);
        if s.log.len() > 100 {
            s.log.remove(0);
        }
        ctx.request_repaint();
    };
    let mut last_status = Instant::now();
    let mut last_snapshot = Instant::now();
    let mut last_info = Instant::now();
    let mut last_pn = Instant::now();
    // Cleared when the runtime turns out not to report Profinet states.
    let mut ask_pn = true;
    // Number of the next trend sample to fetch, while sampling.
    let mut sampling: Option<u32> = None;
    loop {
        let cmd = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let had_cmd = cmd.is_some();
        if had_cmd && !matches!(cmd, Some(Cmd::WriteValue(..) | Cmd::Sample(_))) {
            set(&mut |s| s.error = None);
        }
        let not_connected = || std::io::Error::other("not connected");
        let result: std::io::Result<()> = match cmd {
            Some(Cmd::Connect(t)) => {
                client = None;
                sampling = None;
                ask_pn = true;
                set(&mut |s| {
                    *s = LinkState { log: std::mem::take(&mut s.log), monitor: s.monitor, target: Some(t.clone()), connecting: true, ..Default::default() };
                });
                match connect(&t) {
                    Ok((c, info)) => {
                        log(format!("Connected to {} ({})", t.describe(), info.runtime));
                        set(&mut |s| {
                            s.connecting = false;
                            s.info = Some(info.clone());
                        });
                        client = Some(c);
                        Ok(())
                    }
                    Err(e) => {
                        set(&mut |s| s.connecting = false);
                        Err(std::io::Error::other(format!("Cannot connect to {}: {e}", t.describe())))
                    }
                }
            }
            Some(Cmd::Disconnect) => {
                client = None;
                sampling = None;
                set(&mut |s| {
                    s.info = None;
                    s.status = None;
                    s.target = None;
                    s.snapshot = None;
                    s.profinet = None;
                });
                log("Disconnected".into());
                Ok(())
            }
            Some(Cmd::Download { image, source, start }) => match &mut client {
                None => Err(not_connected()),
                Some(c) => {
                    set(&mut |s| s.busy = Some(("Downloading".into(), 0.0)));
                    let r = c.download(&image, |done, total| {
                        let p = done as f32 / total as f32;
                        set(&mut |s| s.busy = Some(("Downloading".into(), p)));
                    });
                    let r = r.and_then(|()| {
                        log(format!("Downloaded {} bytes", image.len()));
                        // The device forgets what it was recording when the program changes.
                        sampling = None;
                        if let Some(source) = &source {
                            // The program is there: it runs with or without its project.
                            match store_source(c, plc_vm::image::checksum(&image), source)? {
                                Ok(()) => log("Project stored on the device, without passwords".into()),
                                Err(e) => log(format!("Project not stored on the device: {e}")),
                            }
                        }
                        if start {
                            c.ok(&Request::Start { warm: false })?;
                            log("Started (cold restart)".into());
                        }
                        Ok(())
                    });
                    set(&mut |s| {
                        s.busy = None;
                        s.snapshot = None;
                    });
                    r.map_err(|e| {
                        let hint = older_runtime_hint(&e.to_string());
                        std::io::Error::other(format!("Download failed: {e}{hint}"))
                    })
                }
            },
            Some(Cmd::Upload) => match &mut client {
                None => Err(not_connected()),
                Some(c) => {
                    let r = read_source(c, |done, total| set(&mut |s| s.busy = Some(("Reading the project".into(), done as f32 / total.max(1) as f32))));
                    set(&mut |s| s.busy = None);
                    r.map(|source| {
                        log(format!("Read the project from the device ({} bytes)", source.len()));
                        set(&mut |s| s.uploaded = Some(source.clone()));
                    })
                }
            },
            Some(Cmd::Start(warm)) => match &mut client {
                None => Err(not_connected()),
                Some(c) => c.ok(&Request::Start { warm }).map(|()| log(format!("Started ({} restart)", if warm { "warm" } else { "cold" }))),
            },
            Some(Cmd::Stop) => match &mut client {
                None => Err(not_connected()),
                Some(c) => c.ok(&Request::Stop).map(|()| log("Stopped".into())),
            },
            Some(Cmd::WriteValue(addr, ty, raw, operand)) => match &mut client {
                None => Err(not_connected()),
                Some(c) => {
                    let r = c.ok(&Request::WriteValue { addr, ty, value: raw });
                    let msg = r.as_ref().err().map(|e| format!("Cannot write {operand}: {e}"));
                    set(&mut |s| s.write_error = msg.clone());
                    // Show the new value right away.
                    last_snapshot -= Duration::from_secs(1);
                    r.or_else(|e| if e.kind() == std::io::ErrorKind::Other { Ok(()) } else { Err(e) })
                }
            },
            Some(Cmd::Sample(points)) => match &mut client {
                None => Err(not_connected()),
                Some(c) => {
                    let start = !points.is_empty();
                    let r = c.ok(&Request::SampleConfig { points });
                    sampling = (start && r.is_ok()).then_some(0);
                    set(&mut |s| {
                        s.samples.clear();
                        s.samples_lost = false;
                    });
                    r
                }
            },
            Some(Cmd::UpdateRuntime { bytes, family, target }) => {
                let busy = |what: &str, p: f32| set(&mut |s| s.busy = Some((what.to_string(), p)));
                let r = update_runtime(&mut client, &bytes, family, &busy, &log);
                if client.is_none() {
                    sampling = None;
                    set(&mut |s| {
                        s.info = None;
                        s.status = None;
                        s.snapshot = None;
                    });
                }
                // Reconnect to the restarted device.
                let r = r.and_then(|()| {
                    let Some(t) = target else { return Ok(()) };
                    busy("Waiting for the device to restart", 0.0);
                    let started = Instant::now();
                    loop {
                        std::thread::sleep(Duration::from_millis(1000));
                        match connect(&t) {
                            Ok((c, info)) => {
                                log(format!("Connected again: {}", info.runtime));
                                set(&mut |s| {
                                    s.info = Some(info.clone());
                                    s.target = Some(t.clone());
                                });
                                client = Some(c);
                                return Ok(());
                            }
                            Err(_) if started.elapsed() < Duration::from_secs(30) => {
                                busy("Waiting for the device to restart", (started.elapsed().as_secs_f32() / 30.0).min(1.0));
                            }
                            Err(e) => return Err(std::io::Error::other(format!("the new runtime didn't answer: {e}; connect again by hand"))),
                        }
                    }
                });
                set(&mut |s| s.busy = None);
                r.map_err(|e| std::io::Error::other(format!("Runtime update: {e}")))
            }
            None => Ok(()),
        };
        // Status after every command and twice a second; memory five times a second
        // while monitoring; trend samples as they come; the device's description
        // (which carries the Pico W's Wi-Fi state) every five seconds.
        let result = result.and_then(|()| {
            let Some(c) = &mut client else {
                last_info = Instant::now();
                return Ok(());
            };
            if last_info.elapsed() >= INFO_EVERY {
                last_info = Instant::now();
                let info = c.hello()?;
                let changed = st.lock().unwrap().info.as_ref().is_some_and(|old| old.runtime != info.runtime);
                if changed {
                    log(format!("Device: {}", info.runtime));
                    set(&mut |s| s.info = Some(info.clone()));
                }
            }
            if had_cmd || last_status.elapsed() >= Duration::from_millis(500) {
                last_status = Instant::now();
                let s = c.status()?;
                set(&mut |st| st.status = Some(s.clone()));
            }
            let (monitor, program) = {
                let s = st.lock().unwrap();
                (s.monitor, s.status.as_ref().and_then(|x| x.program.as_ref()).map(|p| p.id))
            };
            if let (Some(bytes), Some(program)) = (monitor, program)
                && last_snapshot.elapsed() >= Duration::from_millis(200)
            {
                last_snapshot = Instant::now();
                let snap = snapshot(c, program, bytes)?;
                set(&mut |s| s.snapshot = Some(snap.clone()));
            }
            // Profinet IO devices of a Raspberry Pi's program. Runtimes before 0.4 never
            // answer a request they don't know, so they aren't asked.
            let (pi_v04, program) = {
                let s = st.lock().unwrap();
                let pi = s.info.as_ref().is_some_and(|i| i.family == 0 && crate::firmware::knows_v04_requests(&i.runtime));
                (pi, s.status.as_ref().and_then(|x| x.program.as_ref()).map(|p| p.id))
            };
            match program.filter(|_| pi_v04 && ask_pn) {
                Some(program) if had_cmd || last_pn.elapsed() >= PROFINET_EVERY => {
                    last_pn = Instant::now();
                    let pn = match c.profinet_status()? {
                        Ok(list) => PnOnline::Devices { program, list },
                        Err(_) => {
                            ask_pn = false;
                            PnOnline::Unsupported("this runtime doesn't report Profinet device states: update it to 0.9.1 or newer".into())
                        }
                    };
                    if st.lock().unwrap().profinet.as_ref() != Some(&pn) {
                        set(&mut |s| s.profinet = Some(pn.clone()));
                    }
                }
                Some(_) => {}
                None if ask_pn && st.lock().unwrap().profinet.is_some() => set(&mut |s| s.profinet = None),
                None => {}
            }
            if let Some(next) = &mut sampling
                && let Response::Samples(got) = c.call(&Request::ReadSamples { from: *next })?
            {
                let lost = got.first != *next;
                *next = got.first.wrapping_add(got.samples.len() as u32);
                if !got.samples.is_empty() || lost {
                    set(&mut |s| {
                        s.samples.extend(got.samples.iter().cloned());
                        s.samples_lost |= lost;
                    });
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            let msg = e.to_string();
            let lost = matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset);
            if lost {
                client = None;
                sampling = None;
            }
            set(&mut |s| {
                s.error = Some(msg.clone());
                if lost {
                    s.info = None;
                    s.status = None;
                    s.snapshot = None;
                    s.profinet = None;
                }
            });
            log(msg);
        }
    }
}

/// Puts new runtime firmware on the device. A Pico restarts into its bootloader (or the
/// user does it, for firmware before 0.4), and the UF2 file goes onto its drive; a
/// Raspberry Pi receives the program and restarts into it. Leaves `client` empty
/// when the device restarts.
fn update_runtime(
    client: &mut Option<Client<Box<dyn Stream>>>,
    bytes: &[u8],
    family: Family,
    busy: &dyn Fn(&str, f32),
    log: &dyn Fn(String),
) -> std::io::Result<()> {
    let err = |m: &str| std::io::Error::other(m.to_string());
    match family {
        Family::RaspberryPi => {
            let c = client.as_mut().ok_or_else(|| err("connect to the Raspberry Pi first"))?;
            busy("Sending the runtime", 0.0);
            c.firmware(bytes, |done, total| busy("Sending the runtime", done as f32 / total as f32))?;
            log(format!("Runtime sent ({} KiB); the Raspberry Pi restarts it", bytes.len() / 1024));
            *client = None;
            Ok(())
        }
        Family::Pico => {
            if crate::firmware::find_bootloader_drive().is_none() {
                match client.as_mut() {
                    Some(c) => {
                        let knows = c.hello().map(|i| crate::firmware::knows_v04_requests(&i.runtime)).unwrap_or(false);
                        if knows {
                            c.ok(&Request::Bootloader)?;
                            log("The Pico restarts into its USB bootloader".into());
                        } else {
                            log("This firmware can't restart into the bootloader by itself: unplug the Pico, hold its BOOTSEL button and plug it in again".into());
                        }
                    }
                    None => log("Waiting for a Pico in bootloader mode: hold its BOOTSEL button while plugging it in".into()),
                }
                *client = None;
            }
            // Wait for its drive to be mounted.
            let started = Instant::now();
            let (dir, chip) = loop {
                if let Some(d) = crate::firmware::find_bootloader_drive() {
                    break d;
                }
                if started.elapsed() > Duration::from_secs(60) {
                    return Err(err(
                        "no RPI-RP2 drive showed up in 60 s. Hold BOOTSEL while plugging the Pico in, and open the drive in the file manager if it isn't mounted by itself",
                    ));
                }
                busy("Waiting for the Pico's RPI-RP2 drive", (started.elapsed().as_secs_f32() / 60.0).min(1.0));
                std::thread::sleep(Duration::from_millis(500));
            };
            log(format!("Found the bootloader drive at {} ({chip:?})", dir.display()));
            // Copy in pieces, for the progress bar; the Pico restarts once it has all blocks.
            let path = dir.join("rhubarbpi-runtime.uf2");
            let mut f = std::fs::File::create(&path).map_err(|e| err(&format!("cannot write to {}: {e}", dir.display())))?;
            for (i, chunk) in bytes.chunks(64 * 1024).enumerate() {
                f.write_all(chunk)?;
                busy("Copying the firmware", ((i * 64 * 1024 + chunk.len()) as f32 / bytes.len() as f32).min(1.0));
            }
            // The Pico may restart (and the drive vanish) before the last flush.
            let _ = f.sync_all();
            log(format!("Firmware copied ({} KiB); the Pico restarts", bytes.len() / 1024));
            Ok(())
        }
    }
}

/// Serial ports that may be a Pico.
#[cfg(windows)]
pub fn serial_ports() -> Vec<String> {
    // COM1, COM3...: Windows names a Pico's USB serial port COMn
    let mut v: Vec<String> = serialport::available_ports().map(|p| p.into_iter().map(|p| p.port_name).collect()).unwrap_or_default();
    v.sort_by_key(|n| (n.len(), n.clone()));
    v
}

/// Serial ports that may be a Pico.
#[cfg(not(windows))]
pub fn serial_ports() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/dev")
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                // Linux: ttyACM0 (a Pico), ttyUSB0 (USB serial adapters); macOS: cu.usbmodem1101, cu.usbserial-...
                .filter(|n| n.starts_with("ttyACM") || n.starts_with("ttyUSB") || n.starts_with("cu.usbmodem") || n.starts_with("cu.usbserial"))
                .map(|n| format!("/dev/{n}"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// What the panel asks the app to do.
pub enum DeviceAction {
    /// Compile and download; start afterwards if true.
    Download(bool),
    /// Read the project stored on the device and open it.
    Upload,
    Close,
    Show(plc_link::FaultInfo),
    /// Pick a firmware file and put it on the device.
    UpdateRuntime,
    /// Open the Profinet IO page.
    OpenProfinet,
}

/// One line on the Profinet IO devices: how many exchange data, and those that don't.
fn profinet_summary(ui: &mut egui::Ui, pn: &PnOnline, action: &mut Option<DeviceAction>) {
    use plc_link::msg::pn_state;
    let pal = palette(ui);
    match pn {
        PnOnline::Devices { list, .. } if list.is_empty() => {}
        PnOnline::Devices { list, .. } => {
            let running = list.iter().filter(|d| d.state == pn_state::RUNNING).count();
            let all = running == list.len() && list.iter().all(|d| d.inputs_good);
            ui.horizontal_wrapped(|ui| {
                let color = if all { Color32::from_rgb(40, 200, 70) } else if running == 0 { pal.error } else { pal.warning };
                ui.label(RichText::new(format!("Profinet: {running} of {} devices exchanging data", list.len())).color(color));
                if ui.link("Show").on_hover_text("Open the Profinet IO page").clicked() {
                    *action = Some(DeviceAction::OpenProfinet);
                }
            });
            for d in list.iter().filter(|d| d.state != pn_state::RUNNING || !d.inputs_good).take(4) {
                let (text, color) = crate::editors::profinet::state_text(ui, d);
                let mut line = format!("{}: {}", d.station_name, text.trim_start_matches(['●', '○', '◌', ' ']));
                if !d.detail.is_empty() {
                    line.push_str(&format!(" ({})", d.detail));
                }
                ui.label(RichText::new(line).small().color(color)).on_hover_text(crate::editors::profinet::state_hint(d));
            }
        }
        PnOnline::Unsupported(why) => {
            ui.label(RichText::new(format!("Profinet: {why}")).small().color(pal.muted));
        }
    }
}

pub fn target_of(p: &Project) -> Option<Target> {
    match p.device.family() {
        Family::RaspberryPi => (!p.connection.host.trim().is_empty()).then(|| Target::Tcp { host: p.connection.host.trim().into(), port: p.connection.port }),
        Family::Pico => (!p.connection.serial.trim().is_empty()).then(|| Target::Serial { path: p.connection.serial.trim().into() }),
    }
}

fn fmt_us(us: u32) -> String {
    if us >= 1000 { format!("{:.1} ms", us as f64 / 1000.0) } else { format!("{us} µs") }
}

/// The device panel. `local_id` is the checksum of the project's compiled image, if
/// it compiles, to tell whether the device runs the same program.
pub fn panel(ui: &mut egui::Ui, link: &DeviceLink, p: &mut Project, local_id: Option<u32>, start_after: &mut bool) -> Option<DeviceAction> {
    let pal = palette(ui);
    let mut action = None;
    let st = link.state.lock().unwrap();
    ui.horizontal(|ui| {
        ui.heading("Device");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("×").on_hover_text("Close the device panel").clicked() {
                action = Some(DeviceAction::Close);
            }
        });
    });
    ui.label(RichText::new(p.device.label()).weak());
    ui.separator();

    // Connection settings.
    let connected = st.info.is_some();
    ui.add_enabled_ui(!connected && !st.connecting, |ui| match p.device.family() {
        Family::RaspberryPi => {
            ui.horizontal(|ui| {
                ui.label("Address");
                ui.add(egui::TextEdit::singleline(&mut p.connection.host).hint_text("raspberrypi.local or 192.168.1.20").desired_width(180.0));
                ui.label("Port");
                ui.add(egui::DragValue::new(&mut p.connection.port).range(1..=65535));
            });
        }
        Family::Pico => {
            ui.horizontal(|ui| {
                ui.label("USB port");
                egui::ComboBox::from_id_salt("serial")
                    .selected_text(if p.connection.serial.is_empty() { "choose…" } else { p.connection.serial.as_str() })
                    .show_ui(ui, |ui| {
                        let ports = serial_ports();
                        if ports.is_empty() {
                            ui.label(RichText::new("No USB serial device found. Is the Pico plugged in with the PLC firmware?").weak());
                        }
                        for port in ports {
                            ui.selectable_value(&mut p.connection.serial, port.clone(), port);
                        }
                    });
            });
        }
    });
    ui.horizontal(|ui| {
        if connected {
            if ui.button("Disconnect").clicked() {
                link.disconnect();
            }
        } else if st.connecting {
            ui.spinner();
            ui.label("Connecting…");
        } else {
            let target = target_of(p);
            if ui.add_enabled(target.is_some(), egui::Button::new("🔌 Connect")).clicked() {
                link.connect(target.unwrap());
            }
        }
    });
    if let Some(e) = &st.error {
        ui.label(RichText::new(format!("⛔ {e}")).color(pal.error));
    }
    if let Some(info) = &st.info {
        ui.label(RichText::new(format!("{} · {} KiB for data", info.runtime, info.max_mem / 1024)).weak().small());
    }
    {
        // A Pico can also be updated unconnected: new, or already in its bootloader.
        let pico = p.device.family() == Family::Pico;
        let can = st.busy.is_none() && !st.connecting && (connected || pico);
        let tip = if pico {
            "Put new runtime firmware (a .uf2 file from the release page) on the Pico. It restarts into its bootloader by itself (firmware 0.4 or later); otherwise hold BOOTSEL while plugging it in. The program stored on it stays."
        } else {
            "Send a new runtime program (plc-runtime for aarch64 or armv7, from the release page) to the Raspberry Pi; it restarts into it. The program stored on it stays."
        };
        if ui
            .add_enabled(can, egui::Button::new("⬆ Update runtime…").small())
            .on_hover_text(tip)
            .on_disabled_hover_text("Connect to the Raspberry Pi first")
            .clicked()
        {
            action = Some(DeviceAction::UpdateRuntime);
        }
    }
    ui.separator();

    if let Some(s) = &st.status {
        ui.horizontal(|ui| {
            let (text, color) = match (s.state, &s.fault) {
                (PlcState::Run, _) => ("RUN", Color32::from_rgb(40, 200, 70)),
                (PlcState::Stop, Some(_)) => ("STOP (fault)", pal.error),
                (PlcState::Stop, None) => ("STOP", Color32::from_rgb(230, 170, 0)),
                (PlcState::NoProgram, _) => ("NO PROGRAM", pal.muted),
            };
            ui.label(RichText::new(format!("● {text}")).strong().color(color));
            ui.separator();
            let busy = st.busy.is_some();
            let has_prog = s.state != PlcState::NoProgram;
            if ui.add_enabled(!busy && has_prog && s.state != PlcState::Run, egui::Button::new("▶ Run")).on_hover_text("Warm restart").clicked() {
                link.start(true);
            }
            if ui.add_enabled(!busy && s.state == PlcState::Run, egui::Button::new("⏹ Stop")).clicked() {
                link.stop();
            }
            if ui.add_enabled(!busy && has_prog, egui::Button::new("⟲ Reset")).on_hover_text("Cold restart").clicked() {
                link.start(false);
            }
        });
        match &s.program {
            Some(prog) => {
                let same = local_id == Some(prog.id);
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Program: \"{}\"", prog.name));
                    if same {
                        ui.label(RichText::new("✔ same as the project").color(Color32::from_rgb(40, 200, 70)));
                    } else {
                        ui.label(RichText::new("⚠ differs from the project").color(pal.warning));
                    }
                });
            }
            None => {
                ui.label(RichText::new("No program on the device yet.").weak());
            }
        }
        if let Some(f) = &s.fault {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("⛔ {}", f.text)).color(pal.error));
                if s.program.as_ref().is_some_and(|prog| local_id == Some(prog.id)) && ui.link("Show").clicked() {
                    action = Some(DeviceAction::Show(f.clone()));
                }
            });
        }
        ui.label(
            RichText::new(format!(
                "cycles: {} · cycle {} (max {}) · overruns {} · up {} s",
                s.cycle_count,
                fmt_us(s.cycle_us),
                fmt_us(s.max_cycle_us),
                s.overruns,
                s.uptime_ms / 1000
            ))
            .weak()
            .small(),
        );
        if let Some(pn) = &st.profinet
            && (matches!(pn, PnOnline::Devices { .. }) || p.profinet.as_ref().is_some_and(|c| !c.devices.is_empty()))
        {
            profinet_summary(ui, pn, &mut action);
        }
        ui.separator();
        ui.horizontal(|ui| {
            let busy = st.busy.is_some();
            let label = if s.state == PlcState::Run { "⬇ Download (stops the PLC)" } else { "⬇ Download" };
            if ui.add_enabled(!busy, egui::Button::new(label)).on_hover_text("Compile the project and load it into the device").clicked() {
                action = Some(DeviceAction::Download(*start_after));
            }
            ui.checkbox(start_after, "then start");
        });
        if p.device.family() == Family::RaspberryPi {
            let can = st.busy.is_none() && s.state != PlcState::NoProgram;
            if ui
                .add_enabled(can, egui::Button::new("📂 Upload from Pi"))
                .on_hover_text("Open the project that was stored on the Raspberry Pi with its program. The PLC keeps running. Passwords and PINs are not stored there: they must be typed again.")
                .clicked()
            {
                action = Some(DeviceAction::Upload);
            }
        }
    }
    if let Some((what, p)) = &st.busy {
        ui.add(egui::ProgressBar::new(*p).text(format!("{what} {:.0}%", p * 100.0)));
    }
    if !st.log.is_empty() {
        ui.separator();
        egui::CollapsingHeader::new("Log").default_open(true).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(160.0).stick_to_bottom(true).show(ui, |ui| {
                for l in &st.log {
                    ui.label(RichText::new(l).small().monospace());
                }
            });
        });
    }
    action
}

#[cfg(test)]
mod web_tests {
    use super::*;

    fn info(runtime: &str, family: u8) -> DeviceInfo {
        DeviceInfo { protocol: 2, runtime: runtime.into(), family, max_image: 0, max_mem: 0 }
    }

    #[test]
    fn a_program_too_new_for_the_runtime_says_so() {
        // The end of the block list, as an older runtime sees a newer block.
        let mut image = plc_compiler::build_image(&Project::new("t", plc_core::io::Device::RaspberryPi4), &plc_compiler::compile(&Project::new("t", plc_core::io::Device::RaspberryPi4)).ok().unwrap()).unwrap();
        image.program.code.push(plc_vm::Op::StdFb(plc_vm::StdFb::Profinet));
        let mut bytes = image.encode();
        let code = plc_vm::StdFb::ALL.len() as u8 - 1;
        let at = bytes.iter().rposition(|b| *b == code).unwrap();
        bytes[at] = code + 1;
        let n = bytes.len() - 4;
        let crc = plc_vm::image::crc32(&bytes[..n]);
        bytes[n..].copy_from_slice(&crc.to_le_bytes());
        let e = plc_vm::image::Image::decode(&bytes).unwrap_err().to_string();
        assert!(older_runtime_hint(&e).contains("TPO_CSV, Modbus RTU, TPO_EtherNetIP and TPO_Profinet 0.16"), "{e}");
        assert_eq!(older_runtime_hint("the program needs more memory than this device has"), "");
    }

    #[test]
    fn web_server_needs_wifi_firmware() {
        assert!(web_server_problem(&info("RhubarbPi Studio runtime 0.3.0 for Raspberry Pi Pico (RP2040)", 1)).is_some());
        assert!(web_server_problem(&info("RhubarbPi Studio runtime 0.3.0 for Raspberry Pi Pico 2 (RP2350)", 1)).is_some());
        assert!(web_server_problem(&info("RhubarbPi Studio runtime 0.3.0 for Raspberry Pi Pico W (RP2040)", 1)).is_none());
        assert!(web_server_problem(&info("RhubarbPi Studio runtime 0.3.0 for Raspberry Pi Pico 2 W (RP2350)", 1)).is_none());
        assert!(web_server_problem(&info("RhubarbPi Studio runtime 0.3.0 for Raspberry Pi", 0)).is_none());
        assert!(opcua_problem(&info("RhubarbPi Studio runtime 0.3.0 for Raspberry Pi Pico W (RP2040)", 1)).is_some());
        assert!(opcua_problem(&info("RhubarbPi Studio runtime 0.5.0 for Raspberry Pi", 0)).is_none());
        assert!(modbus_problem(&info("RhubarbPi Studio runtime 0.5.0 for Raspberry Pi Pico (RP2040)", 1)).is_some());
        assert!(modbus_problem(&info("RhubarbPi Studio runtime 0.6.0 for Raspberry Pi", 0)).is_none());
    }

    /// A device that answers what it is asked at once. An `old` one runs a runtime 0.13:
    /// it doesn't know the requests about projects.
    struct Device {
        old: bool,
        version: &'static str,
        asked: Vec<u8>,
        dec: plc_link::frame::Decoder,
        out: Vec<u8>,
        source: Vec<u8>,
    }

    impl Device {
        fn new(old: bool, version: &'static str) -> Client<Device> {
            Client::new(Device { old, version, asked: vec![], dec: plc_link::frame::Decoder::new(), out: vec![], source: vec![] })
        }
    }

    impl Write for Device {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            for b in buf {
                let Some(p) = self.dec.push(*b) else { continue };
                let (seq, req) = Request::decode(&p).unwrap();
                self.asked.push(p[2]);
                let r = match req {
                    Request::Hello => Response::Info(info(self.version, 0)),
                    _ if self.old => Response::Error("bad request: invalid request".into()),
                    Request::SourceChunk { data, .. } => {
                        self.source.extend(data);
                        Response::Ok
                    }
                    Request::ReadSource { offset } => Response::Source { program: 1, size: self.source.len() as u32, data: self.source[offset as usize..].iter().copied().take(4096).collect() },
                    _ => Response::Ok,
                };
                self.out.extend(plc_link::frame::encode(&r.encode(seq)));
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Read for Device {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.out.len().min(buf.len());
            buf[..n].copy_from_slice(&self.out[..n]);
            self.out.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn projects_and_older_runtimes() {
        let (v3, v14, v15) = ("RhubarbPi Studio runtime 0.3.1 for Raspberry Pi", "RhubarbPi Studio runtime 0.14.0 for Raspberry Pi", "RhubarbPi Studio runtime 0.15.0 for Raspberry Pi");
        let source = vec![7u8; 9000];
        // Said, but no reason for the download to fail.
        let mut c = Device::new(true, v14);
        assert_eq!(store_source(&mut c, 1, &source).unwrap(), Err(NO_SOURCES.into()));
        assert!(read_source(&mut c, |_, _| {}).unwrap_err().to_string().contains("0.15"));
        // Before 0.4 an unknown request gets no answer at all, so nothing but Hello is asked.
        let mut c = Device::new(true, v3);
        assert_eq!(store_source(&mut c, 1, &source).unwrap(), Err(NO_SOURCES.into()));
        assert!(read_source(&mut c, |_, _| {}).is_err());
        assert_eq!(c.io_mut().asked, [0, 0]);

        let mut c = Device::new(false, v15);
        assert!(read_source(&mut c, |_, _| {}).unwrap_err().to_string().contains("no project"));
        assert_eq!(store_source(&mut c, 1, &source).unwrap(), Ok(()));
        assert_eq!(read_source(&mut c, |_, _| {}).unwrap(), source);
    }
}
