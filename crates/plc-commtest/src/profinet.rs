//! The Profinet tab: find devices (DCP), name them and give them addresses, blink
//! their LED, connect one as an IO controller from its GSDML file, and watch and
//! set its IO data. Built on the fieldlink crates; a built-in simulation network
//! with FieldLink's simulated device works without hardware.

use crate::log::Log;
use egui::{Color32, RichText, TextEdit};
use fieldlink_core::config::{DeviceConfig, DeviceEntry};
use fieldlink_core::controller::{Controller, DeviceState, Network};
use fieldlink_core::dcp::{self, DcpDevice};
use fieldlink_core::gsd::{GsdFile, Module};
use fieldlink_core::net::memory::MemoryHub;
use fieldlink_core::net::{self as fnet, AdapterInfo};
use fieldlink_core::rpc::RPC_PORT;
use fieldlink_core::sim::{SimConfig, SimDevice};
use fieldlink_core::value;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

/// The adapter name of the built-in simulation network.
pub const SIMULATION: &str = "Simulation";
const SAMPLE_NAME: &str = "GSDML-V2.35-FieldLink-SimDevice-20261217.xml";
const SAMPLE_XML: &str = include_str!("../../plc-ide/assets/GSDML-V2.35-FieldLink-SimDevice-20261217.xml");
const SIM_CTRL_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 0, 1);
const UPDATE_TIMES_MS: [u16; 10] = [1, 2, 4, 8, 16, 32, 64, 128, 256, 512];
const OK_GREEN: Color32 = Color32::from_rgb(60, 170, 80);
const ERR_RED: Color32 = Color32::from_rgb(210, 80, 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Network adapter name, or [`SIMULATION`].
    pub adapter: String,
    pub controller_name: String,
    /// The device to connect (FieldLink's description), if one was set up.
    pub device: Option<DeviceEntry>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { adapter: SIMULATION.into(), controller_name: "commtest-controller".into(), device: None }
    }
}

/// GSDML files: the sample, then RhubarbPi Studio's and FieldLink's libraries.
pub struct Catalog {
    pub files: Vec<GsdFile>,
    pub errors: Vec<String>,
}

fn config_base() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
}

/// RhubarbPi Studio's GSDML library (shared with the IDE).
fn library_dir() -> Option<PathBuf> {
    config_base().map(|b| b.join("rhubarbpi-studio").join("gsdml"))
}

fn fieldlink_library_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    base.map(|b| b.join("FieldLink").join("gsd"))
}

impl Catalog {
    pub fn load() -> Catalog {
        let mut c = Catalog { files: Vec::new(), errors: Vec::new() };
        match GsdFile::parse(SAMPLE_XML, SAMPLE_NAME) {
            Ok(g) => c.files.push(g),
            Err(e) => c.errors.push(format!("built-in sample: {e}")),
        }
        for dir in [library_dir(), fieldlink_library_dir()].into_iter().flatten() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml"))).collect();
            paths.sort();
            for p in paths {
                match GsdFile::load(&p) {
                    Ok(g) if !c.files.iter().any(|f| f.file_name == g.file_name) => c.files.push(g),
                    Ok(_) => {}
                    Err(e) => c.errors.push(format!("{}: {e}", p.display())),
                }
            }
        }
        c
    }

    fn install(&mut self, path: &Path) -> Result<String, String> {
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

    fn file(&self, name: &str) -> Option<&GsdFile> {
        self.files.iter().find(|f| f.file_name == name)
    }

    /// The GSDML file (and its first device access point) of a found device.
    fn for_device(&self, d: &DcpDevice) -> Option<(&GsdFile, String)> {
        let g = self.files.iter().find(|g| g.vendor_id == d.vendor_id && g.device_id == d.device_id)?;
        Some((g, g.daps.first()?.id.clone()))
    }
}

/// The network the tab is on: its controller, and the simulated device on the
/// simulation network.
struct Online {
    ctrl: Arc<Controller>,
    label: String,
    /// The simulation network and its device.
    sim: Option<(Arc<MemoryHub>, Arc<SimDevice>)>,
    /// Whether the controller was started with the configured device.
    with_device: bool,
    log_at: usize,
    alarm_at: u64,
    /// MACs given to controllers on the simulation network (each restart takes a new one).
    next_mac: u8,
}

enum Reply {
    Scan(Result<Vec<DcpDevice>, String>),
    Done(Result<String, String>),
}

pub struct ProfinetTab {
    pub cfg: Settings,
    catalog: Catalog,
    adapters: Vec<AdapterInfo>,
    adapter_error: Option<String>,
    online: Option<Online>,
    found: Vec<DcpDevice>,
    selected: Option<usize>,
    /// Name, IP, mask, gateway typed for the selected found device.
    set_texts: [String; 4],
    permanent: bool,
    /// IP, mask, gateway typed for the device to connect.
    dev_texts: Option<[String; 3]>,
    /// Output values typed, by (slot, subslot).
    out_texts: HashMap<(u16, u16), String>,
    busy: Option<(String, Receiver<Reply>)>,
    pub log: Log,
    ctx: egui::Context,
}

fn parse_ip(s: &str) -> Option<Ipv4Addr> {
    s.trim().parse().ok()
}

/// Opens a real adapter: raw Ethernet and the RPC socket on its IPv4 address. The
/// port of a controller just stopped may take a moment to be free.
fn open_adapter(a: &AdapterInfo, name: &str) -> Result<Network, String> {
    let ip = a.ipv4.ok_or_else(|| format!("{} has no IPv4 address: give it one in the devices' subnet", a.description))?;
    let link = fnet::open_link(a).map_err(|e| {
        if cfg!(target_os = "linux") && e.kind() == std::io::ErrorKind::PermissionDenied {
            format!("raw Ethernet on {} needs the CAP_NET_RAW capability: sudo setcap cap_net_raw+ep {}", a.name, std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default())
        } else {
            format!("cannot open {} for raw Ethernet: {e}", a.description)
        }
    })?;
    let mut last = None;
    for _ in 0..30 {
        match fnet::OsUdpSocket::bind(ip, RPC_PORT) {
            Ok(udp) => return Ok(Network { link, udp: Arc::new(udp), ip, station_name: name.into() }),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("cannot open UDP port {RPC_PORT} on {ip}: {}", last.map(|e| e.to_string()).unwrap_or_default()))
}

impl ProfinetTab {
    pub fn new(ctx: &egui::Context, cfg: Settings) -> Self {
        let mut t = ProfinetTab {
            cfg,
            catalog: Catalog::load(),
            adapters: Vec::new(),
            adapter_error: None,
            online: None,
            found: Vec::new(),
            selected: None,
            set_texts: Default::default(),
            permanent: true,
            dev_texts: None,
            out_texts: HashMap::new(),
            busy: None,
            log: Log::new(false),
            ctx: ctx.clone(),
        };
        t.refresh_adapters();
        t
    }

    pub fn settings(&self) -> Settings {
        self.cfg.clone()
    }

    fn refresh_adapters(&mut self) {
        match fnet::list_adapters() {
            Ok(a) => {
                self.adapters = a;
                self.adapter_error = None;
            }
            Err(e) => {
                self.adapters.clear();
                self.adapter_error = Some(format!("no network adapters for raw Ethernet: {e}"));
            }
        }
    }

    fn device_config(&self) -> Result<DeviceConfig, String> {
        let e = self.cfg.device.as_ref().ok_or("no device is set up")?;
        let g = self.catalog.file(&e.gsd).ok_or_else(|| format!("the GSDML file {} is not installed", e.gsd))?;
        DeviceConfig::resolve(e, std::slice::from_ref(g)).map_err(|x| format!("{x:#}"))
    }

    /// Starts the controller on the chosen network, with the configured device when
    /// `with_device` (and it resolves). A running controller is stopped first; the
    /// simulation network and its device stay.
    pub fn go_online(&mut self, with_device: bool) -> Result<(), String> {
        let devices = if with_device { vec![self.device_config()?] } else { Vec::new() };
        let mut sim = None;
        let mut next_mac = 1;
        if let Some(o) = self.online.take() {
            o.ctrl.stop();
            sim = o.sim;
            next_mac = o.next_mac;
        }
        let name = self.cfg.controller_name.clone();
        let (net, label) = if self.cfg.adapter == SIMULATION {
            let (hub, _) = sim.get_or_insert_with(|| {
                let hub = MemoryHub::new();
                let g = GsdFile::parse(SAMPLE_XML, SAMPLE_NAME).expect("sample");
                let dev = SimDevice::spawn(
                    hub.port([2, 0, 0, 0, 0x10, 1]),
                    hub.udp_socket(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, RPC_PORT)),
                    SimConfig {
                        station_name: String::new(),
                        ip: Ipv4Addr::UNSPECIFIED,
                        netmask: Ipv4Addr::UNSPECIFIED,
                        vendor_id: g.vendor_id,
                        device_id: g.device_id,
                        type_name: g.daps.first().map_or("sim".into(), |d| d.name.clone()),
                        instance: 1,
                        report_instance: true,
                    },
                );
                (hub, dev)
            });
            next_mac = next_mac.wrapping_add(1);
            let net = Network {
                link: hub.port([2, 0, 0, 0, 0, next_mac]),
                udp: hub.udp_socket(SocketAddrV4::new(SIM_CTRL_IP, RPC_PORT)),
                ip: SIM_CTRL_IP,
                station_name: name,
            };
            (net, format!("simulation network, controller {SIM_CTRL_IP}"))
        } else {
            let a = self.adapters.iter().find(|a| a.name == self.cfg.adapter).ok_or_else(|| format!("adapter {} is not there", self.cfg.adapter))?;
            (open_adapter(a, &name)?, a.label())
        };
        let ctrl = Controller::start(net, devices).map_err(|e| format!("{e:#}"))?;
        self.log.info(format!("online: {label}"));
        self.online = Some(Online { ctrl: Arc::new(ctrl), label, sim, with_device, log_at: 0, alarm_at: 0, next_mac });
        Ok(())
    }

    pub fn go_offline(&mut self) {
        if let Some(o) = self.online.take() {
            o.ctrl.stop();
            if let Some((_, d)) = o.sim {
                d.stop();
            }
            self.log.info("offline");
        }
    }

    /// Runs `f` on the controller in the background; its answer arrives in [`tick`].
    fn background(&mut self, what: &str, f: impl FnOnce(&Controller) -> Reply + Send + 'static) {
        let Some(o) = &self.online else { return };
        let ctrl = o.ctrl.clone();
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f(&ctrl));
            ctx.request_repaint();
        });
        self.busy = Some((what.into(), rx));
    }

    pub fn scan(&mut self) {
        self.log.info("DCP identify (all)");
        self.background("Scanning…", |c| Reply::Scan(c.dcp_identify(None, Duration::from_millis(1500)).map_err(|e| format!("{e:#}"))));
    }

    fn dcp_set(&mut self, what: String, mac: fnet::Mac, items: Vec<dcp::SetItem>) {
        self.log.info(format!("{what} → {}", fnet::format_mac(&mac)));
        let busy = format!("{what}…");
        self.background(&busy, move |c| Reply::Done(c.dcp_set(mac, &items).map(|_| format!("{what}: done")).map_err(|e| format!("{what}: {e:#}"))));
    }

    /// Connects the configured device (starting the controller with it first).
    pub fn connect(&mut self) -> Result<(), String> {
        if self.online.as_ref().is_none_or(|o| !o.with_device) {
            self.go_online(true)?;
        }
        if let Some(o) = &self.online {
            o.ctrl.connect(0);
        }
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.background("Disconnecting…", |c| {
            c.disconnect(0);
            Reply::Done(Ok("disconnected".into()))
        });
    }

    /// Takes answers from the background, and the controller's log and alarms.
    pub fn tick(&mut self) {
        if let Some((_, rx)) = &self.busy
            && let Ok(r) = rx.try_recv()
        {
            self.busy = None;
            match r {
                Reply::Scan(Ok(v)) => {
                    self.log.info(format!("{} devices answered", v.len()));
                    for d in &v {
                        self.log.info(format!(
                            "  {} {} {}  vendor {:#06x} device {:#06x}  {}",
                            fnet::format_mac(&d.mac),
                            if d.name.is_empty() { "(no name)" } else { &d.name },
                            d.ip,
                            d.vendor_id,
                            d.device_id,
                            d.type_of_station
                        ));
                    }
                    self.found = v;
                    self.selected = None;
                }
                Reply::Scan(Err(e)) | Reply::Done(Err(e)) => self.log.error(e),
                Reply::Done(Ok(m)) => self.log.info(m),
            }
        }
        if let Some(o) = &mut self.online {
            for l in o.ctrl.log_lines(o.log_at) {
                o.log_at += 1;
                let bad = l.text.contains("failed") || l.text.contains("error") || l.text.contains("expired");
                if bad {
                    self.log.error(l.text);
                } else {
                    self.log.info(l.text);
                }
            }
            for a in o.ctrl.alarms_since(o.alarm_at) {
                o.alarm_at = o.alarm_at.max(a.id);
                self.log.error(format!("alarm: {:?}", a.alarm));
            }
            if o.ctrl.devices().iter().any(|d| d.state().is_busy() || d.state() == DeviceState::Running) {
                self.ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.tick();
        egui::Panel::top("pn_connection").show(ui, |ui| self.connection_bar(ui));
        egui::Panel::bottom("pn_log").resizable(true).default_size(170.0).min_size(70.0).show(ui, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.strong("Log");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.log.buttons(ui, "profinet-log.txt"));
            });
            self.log.ui(ui);
        });
        egui::Panel::left("pn_network").resizable(true).default_size(470.0).min_size(320.0).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("pn_net").show(ui, |ui| self.network_ui(ui));
        });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("pn_main").show(ui, |ui| self.device_ui(ui));
        });
    }

    fn connection_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let off = self.online.is_none();
        ui.horizontal_wrapped(|ui| {
            ui.label("Adapter");
            ui.add_enabled_ui(off, |ui| {
                let shown = if self.cfg.adapter == SIMULATION {
                    "Simulation (no hardware)".to_string()
                } else {
                    self.adapters.iter().find(|a| a.name == self.cfg.adapter).map_or(self.cfg.adapter.clone(), |a| a.label())
                };
                egui::ComboBox::from_id_salt("pn_adapter").width(320.0).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.cfg.adapter, SIMULATION.to_string(), "Simulation (no hardware)");
                    for a in &self.adapters {
                        ui.selectable_value(&mut self.cfg.adapter, a.name.clone(), a.label());
                    }
                });
                if ui.small_button("⟳").on_hover_text("List the adapters again").clicked() {
                    self.refresh_adapters();
                }
                ui.label("Controller name");
                ui.add(TextEdit::singleline(&mut self.cfg.controller_name).desired_width(150.0));
            });
            ui.separator();
            if off {
                if ui.button("🔌 Go online").clicked()
                    && let Err(e) = self.go_online(false)
                {
                    self.log.error(e);
                }
            } else if ui.button("⏏ Go offline").clicked() {
                self.go_offline();
            }
            match &self.online {
                Some(o) => {
                    ui.label(RichText::new(format!("● {}", o.label)).color(OK_GREEN));
                }
                None => {
                    ui.label(RichText::new("○ offline").weak());
                }
            }
            if let Some((what, _)) = &self.busy {
                ui.spinner();
                ui.label(what);
            }
        });
        if let Some(e) = &self.adapter_error
            && self.cfg.adapter != SIMULATION
        {
            ui.label(RichText::new(e).color(ERR_RED));
        }
        ui.add_space(2.0);
    }

    fn network_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Devices on the network");
            let can = self.online.is_some() && self.busy.is_none();
            if ui.add_enabled(can, egui::Button::new("🔍 Scan")).on_hover_text("DCP identify: every device on the network answers").clicked() {
                self.scan();
            }
        });
        if self.online.is_none() {
            ui.label(RichText::new("Go online to scan.").weak());
            return;
        }
        let mut pick = None;
        egui::Grid::new("pn_found").striped(true).num_columns(4).spacing([10.0, 3.0]).show(ui, |ui| {
            for h in ["Name of station", "IP address", "MAC", "Type"] {
                ui.strong(h);
            }
            ui.end_row();
            for (i, d) in self.found.iter().enumerate() {
                let name = if d.name.is_empty() { "(no name)".to_string() } else { d.name.clone() };
                if ui.selectable_label(self.selected == Some(i), name).clicked() {
                    pick = Some(i);
                }
                ui.label(d.ip.to_string());
                ui.label(RichText::new(fnet::format_mac(&d.mac)).monospace());
                ui.label(&d.type_of_station).on_hover_text(format!("vendor {:#06x}, device {:#06x}", d.vendor_id, d.device_id));
                ui.end_row();
            }
        });
        if let Some(i) = pick {
            self.selected = Some(i);
            let d = &self.found[i];
            self.set_texts = [d.name.clone(), d.ip.to_string(), d.netmask.to_string(), d.gateway.to_string()];
        }
        let Some(d) = self.selected.and_then(|i| self.found.get(i)).cloned() else { return };
        ui.separator();
        ui.strong(format!("{}  {}", fnet::format_mac(&d.mac), d.type_of_station));
        let idle = self.busy.is_none();
        egui::Grid::new("pn_set").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Name of station");
            ui.add_sized([180.0, 20.0], TextEdit::singleline(&mut self.set_texts[0]));
            if ui.add_enabled(idle, egui::Button::new("Set name")).clicked() {
                let name = self.set_texts[0].trim().to_string();
                match dcp::validate_station_name(&name) {
                    Ok(()) => self.dcp_set(format!("set name '{name}'"), d.mac, vec![dcp::set_name(&name, self.permanent)]),
                    Err(e) => self.log.error(e),
                }
            }
            ui.end_row();
            for (k, label) in [(1, "IP address"), (2, "Subnet mask"), (3, "Router")] {
                ui.label(label);
                let bad = parse_ip(&self.set_texts[k]).is_none();
                ui.add_sized([180.0, 20.0], TextEdit::singleline(&mut self.set_texts[k]).text_color_opt(bad.then_some(ERR_RED)));
                if k == 1 && ui.add_enabled(idle, egui::Button::new("Set IP")).clicked() {
                    match (parse_ip(&self.set_texts[1]), parse_ip(&self.set_texts[2]), parse_ip(&self.set_texts[3])) {
                        (Some(ip), Some(m), Some(g)) => self.dcp_set(format!("set IP {ip}"), d.mac, vec![dcp::set_ip(ip, m, g, self.permanent)]),
                        _ => self.log.error("the IP address, mask and router must be IPv4 addresses"),
                    }
                }
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.permanent, "Permanent").on_hover_text("Off: the device forgets the name or address when it restarts");
            if ui.add_enabled(idle, egui::Button::new("💡 Blink LED")).on_hover_text("DCP signal: the device flashes its LED for a few seconds").clicked() {
                self.dcp_set("blink".into(), d.mac, vec![dcp::signal()]);
            }
            if ui.button("Use for connect ▶").on_hover_text("Set up this device for Connect: its GSDML file, and the name and address above").clicked() {
                // What is typed above (a name just set is not in the scan yet).
                let mut d = d.clone();
                if dcp::validate_station_name(self.set_texts[0].trim()).is_ok() {
                    d.name = self.set_texts[0].trim().to_string();
                }
                if let Some(ip) = parse_ip(&self.set_texts[1]).filter(|ip| !ip.is_unspecified()) {
                    d.ip = ip;
                }
                if let Some(m) = parse_ip(&self.set_texts[2]).filter(|m| !m.is_unspecified()) {
                    d.netmask = m;
                }
                self.use_found(&d);
            }
        });
    }

    /// Sets up a found device for Connect: the GSDML file with its vendor and device
    /// id (first device access point), its name and IP address.
    fn use_found(&mut self, d: &DcpDevice) {
        let Some((g, dap)) = self.catalog.for_device(d) else {
            self.log.error(format!("no GSDML file for vendor {:#06x} device {:#06x}: install it first", d.vendor_id, d.device_id));
            return;
        };
        let name = if d.name.is_empty() { "device-1".to_string() } else { d.name.clone() };
        let ip = if d.ip.is_unspecified() { Ipv4Addr::new(192, 168, 0, 10) } else { d.ip };
        let keep = self.cfg.device.as_ref().filter(|e| e.gsd == g.file_name && e.dap_id == dap).map(|e| e.slots.clone());
        let mut e = DeviceEntry::new(g, &dap, &name, ip);
        if !d.netmask.is_unspecified() {
            e.netmask = d.netmask;
        }
        e.reduction_ratio = 8;
        e.watchdog_factor = 3;
        if let Some(slots) = keep {
            e.slots = slots;
        }
        self.log.info(format!("device to connect: {name} ({})", g.file_name));
        self.cfg.device = Some(e);
        self.dev_texts = None;
    }

    fn device_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Device to connect");
            if ui.button("📦 Install GSDML…").clicked()
                && let Some(paths) = rfd::FileDialog::new().add_filter("GSDML", &["xml", "XML"]).pick_files()
            {
                for p in paths {
                    match self.catalog.install(&p) {
                        Ok(n) => self.log.info(format!("installed {n}")),
                        Err(e) => self.log.error(e),
                    }
                }
            }
        });
        for e in &self.catalog.errors {
            ui.label(RichText::new(e).small().color(ERR_RED));
        }
        // The GSDML file and device access point.
        let mut pick: Option<(String, String)> = None;
        let cur = self.cfg.device.as_ref().map(|e| (e.gsd.clone(), e.dap_id.clone()));
        let shown = cur.as_ref().and_then(|(f, d)| self.catalog.file(f).and_then(|g| g.dap(d)).map(|d| d.name.clone())).unwrap_or_else(|| "choose a device type".into());
        ui.horizontal(|ui| {
            ui.label("Type");
            egui::ComboBox::from_id_salt("pn_dap").width(380.0).selected_text(shown).show_ui(ui, |ui| {
                for g in &self.catalog.files {
                    for d in &g.daps {
                        let sel = cur.as_ref().is_some_and(|(f, i)| *f == g.file_name && *i == d.id);
                        if ui.selectable_label(sel, format!("{}  ·  {}", d.name, g.file_name)).clicked() && !sel {
                            pick = Some((g.file_name.clone(), d.id.clone()));
                        }
                    }
                }
            });
        });
        if let Some((f, d)) = pick
            && let Some(g) = self.catalog.file(&f)
        {
            let (name, ip) = self.cfg.device.as_ref().map_or(("device-1".to_string(), Ipv4Addr::new(192, 168, 0, 10)), |e| (e.station_name.clone(), e.ip));
            let mut e = DeviceEntry::new(g, &d, &name, ip);
            e.reduction_ratio = 8;
            e.watchdog_factor = 3;
            self.cfg.device = Some(e);
            self.dev_texts = None;
        }
        let Some(mut e) = self.cfg.device.clone() else {
            ui.label(RichText::new("Choose a type, or select a scanned device and press \"Use for connect\".").weak());
            return;
        };
        let Some(g) = self.catalog.file(&e.gsd) else {
            ui.label(RichText::new(format!("{} is not installed.", e.gsd)).color(ERR_RED));
            return;
        };
        let state = self.online.as_ref().filter(|o| o.with_device).and_then(|o| o.ctrl.devices().first().map(|d| d.state()));
        let locked = state.as_ref().is_some_and(|s| s.is_busy() || *s == DeviceState::Running);
        let texts = self.dev_texts.get_or_insert_with(|| [e.ip.to_string(), e.netmask.to_string(), e.gateway.to_string()]);
        ui.add_enabled_ui(!locked, |ui| {
            egui::Grid::new("pn_dev").num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
                ui.label("Name of station");
                ui.add_sized([180.0, 20.0], TextEdit::singleline(&mut e.station_name));
                ui.label("Update time");
                let ms = e.cycle_time_ms();
                egui::ComboBox::from_id_salt("pn_upd").selected_text(format!("{ms} ms")).show_ui(ui, |ui| {
                    for t in UPDATE_TIMES_MS {
                        if ui.selectable_label(ms == t as f64, format!("{t} ms")).clicked() {
                            e.send_clock_factor = 32;
                            e.reduction_ratio = t;
                        }
                    }
                });
                ui.end_row();
                for (k, label) in ["IP address", "Subnet mask", "Router"].iter().enumerate() {
                    ui.label(*label);
                    let bad = parse_ip(&texts[k]).is_none();
                    if ui.add_sized([180.0, 20.0], TextEdit::singleline(&mut texts[k]).text_color_opt(bad.then_some(ERR_RED))).changed()
                        && let Some(a) = parse_ip(&texts[k])
                    {
                        *[&mut e.ip, &mut e.netmask, &mut e.gateway][k] = a;
                    }
                    ui.end_row();
                }
            });
            modules_ui(ui, &mut e, g);
        });
        let changed = Some(&e) != self.cfg.device.as_ref();
        self.cfg.device = Some(e);
        if changed && self.online.as_ref().is_some_and(|o| o.with_device) {
            // The controller has the old configuration: Connect starts it again.
            if let Some(o) = &mut self.online {
                o.with_device = false;
            }
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let can = self.busy.is_none();
            if locked {
                if ui.add_enabled(can, egui::Button::new("⏹ Disconnect")).clicked() {
                    self.disconnect();
                }
            } else if ui.add_enabled(can, egui::Button::new("▶ Connect")).on_hover_text("Name resolution, IP address, connect, parameters, then cyclic data").clicked()
                && let Err(x) = self.connect()
            {
                self.log.error(x);
            }
            if let Some(s) = &state {
                let color = match s {
                    DeviceState::Running => OK_GREEN,
                    DeviceState::Error(_) => ERR_RED,
                    _ => ui.visuals().text_color(),
                };
                ui.label(RichText::new(s.label()).color(color));
            }
        });
        if state == Some(DeviceState::Running) {
            ui.add_space(6.0);
            self.io_ui(ui);
        }
    }

    /// Inputs (decoded) and outputs (typed in hex) of every submodule with data.
    fn io_ui(&mut self, ui: &mut egui::Ui) {
        let Some(o) = &self.online else { return };
        let Some(rt) = o.ctrl.devices().first().cloned() else { return };
        let io = rt.snapshot();
        ui.label(RichText::new(format!("{} frames in, {} out", io.rx_frames, io.tx_frames)).weak());
        egui::Grid::new("pn_io").striped(true).num_columns(4).spacing([12.0, 4.0]).show(ui, |ui| {
            for h in ["Slot", "Submodule", "Inputs", "Outputs"] {
                ui.strong(h);
            }
            ui.end_row();
            for (slot, ss) in rt.cfg.subslots() {
                if ss.input_len == 0 && ss.output_len == 0 {
                    continue;
                }
                ui.label(format!("{}.{}", slot.slot, ss.subslot));
                ui.label(&ss.name);
                ui.vertical(|ui| {
                    if let Some((data, iops)) = rt.input(slot.slot, ss.subslot) {
                        let good = iops & 0x80 != 0;
                        ui.add(egui::Label::new(RichText::new(value::hex(&data)).monospace().color(if good { ui.visuals().text_color() } else { ERR_RED })).extend())
                            .on_hover_text(if good { "IOPS good" } else { "IOPS bad: the device marks the data invalid" });
                        let mut at = 0;
                        for item in &ss.inputs {
                            if let Some(b) = data.get(at..at + item.length) {
                                ui.add(egui::Label::new(RichText::new(format!("{} = {}", item.name, value::format(item, b))).small()).extend());
                            }
                            at += item.length;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if ss.output_len == 0 {
                        return;
                    }
                    let key = (slot.slot, ss.subslot);
                    let cur = rt.output(slot.slot, ss.subslot).map(|(d, _)| value::hex(&d)).unwrap_or_default();
                    let text = self.out_texts.entry(key).or_insert(cur);
                    let ok = value::parse_hex(text).ok().filter(|b| b.len() == ss.output_len);
                    ui.add(TextEdit::singleline(text).font(egui::TextStyle::Monospace).desired_width(14.0 + 22.0 * ss.output_len.min(16) as f32).text_color_opt(ok.is_none().then_some(ERR_RED)))
                        .on_hover_text(format!("{} bytes, in hex", ss.output_len));
                    if ui.add_enabled(ok.is_some(), egui::Button::new("Send")).clicked()
                        && let Some(b) = ok
                    {
                        match rt.set_output(slot.slot, ss.subslot, 0, &b) {
                            Ok(()) => self.log.info(format!("outputs {}.{} = {}", slot.slot, ss.subslot, value::hex(&b))),
                            Err(e) => self.log.error(format!("{e:#}")),
                        }
                    }
                });
                ui.end_row();
            }
        });
    }
}

/// The modules per slot (and the chosen submodules of selectable subslots).
fn modules_ui(ui: &mut egui::Ui, e: &mut DeviceEntry, g: &GsdFile) {
    let Some(dap) = g.dap(&e.dap_id) else { return };
    egui::CollapsingHeader::new(RichText::new("Modules").strong()).id_salt("pn_mods").default_open(true).show(ui, |ui| {
        egui::Grid::new("pn_slots").striped(true).num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
            for &slot in dap.physical_slots.iter().filter(|&&s| s != dap.fixed_in_slot) {
                let allowed: Vec<&Module> = dap
                    .useable_modules
                    .iter()
                    .filter(|r| r.allowed_in_slots.is_empty() || r.allowed_in_slots.contains(&slot))
                    .filter_map(|r| g.module(&r.target))
                    .collect();
                ui.label(format!("Slot {slot}"));
                let cur = e.module_in(g, slot);
                let text = cur.as_deref().and_then(|id| g.module(id)).map_or("—".to_string(), |m| m.name.clone());
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt(("pn_m", slot)).width(240.0).selected_text(text).show_ui(ui, |ui| {
                        if ui.selectable_label(cur.is_none(), "—").clicked() {
                            e.plug_module(g, slot, None);
                        }
                        for m in &allowed {
                            if ui.selectable_label(cur.as_deref() == Some(m.id.as_str()), &m.name).on_hover_text(&m.info).clicked() {
                                e.plug_module(g, slot, Some(&m.id));
                            }
                        }
                    });
                    if let Some(m) = cur.as_deref().and_then(|id| g.module(id)) {
                        for sub in m.selectable_subslots() {
                            let chosen = e.submodule_in(slot, sub).map(str::to_string);
                            let name = chosen.as_deref().and_then(|id| g.submodule(id)).map_or("—".to_string(), |s| s.name.clone());
                            egui::ComboBox::from_id_salt(("pn_s", slot, sub)).selected_text(name).show_ui(ui, |ui| {
                                if ui.selectable_label(chosen.is_none(), "—").clicked() {
                                    e.plug_submodule(slot, sub, None);
                                }
                                for id in m.allowed_in(sub) {
                                    if let Some(s) = g.submodule(id)
                                        && !s.profisafe
                                        && ui.selectable_label(chosen.as_deref() == Some(id), &s.name).clicked()
                                    {
                                        e.plug_submodule(slot, sub, Some(id));
                                    }
                                }
                            });
                        }
                    }
                });
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait(t: &mut ProfinetTab, mut f: impl FnMut(&mut ProfinetTab) -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            t.tick();
            if f(t) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn simulation_scan_name_connect_and_exchange() {
        let ctx = egui::Context::default();
        let mut t = ProfinetTab::new(&ctx, Settings::default());
        t.go_online(false).unwrap();
        t.scan();
        assert!(wait(&mut t, |t| t.busy.is_none() && !t.found.is_empty()), "nothing found");
        let d = t.found[0].clone();
        assert!(d.name.is_empty(), "the simulated device starts without a name");

        // Name it, then set it up for Connect from its GSDML file.
        t.dcp_set("set name".into(), d.mac, vec![dcp::set_name("sim-dev-1", true)]);
        assert!(wait(&mut t, |t| t.busy.is_none()));
        t.use_found(&DcpDevice { name: "sim-dev-1".into(), ..d });
        let e = t.cfg.device.as_mut().unwrap();
        let g = GsdFile::parse(SAMPLE_XML, SAMPLE_NAME).unwrap();
        e.plug_module(&g, 1, Some("IDM_DO16"));
        e.plug_module(&g, 2, Some("IDM_DI16"));
        t.connect().unwrap();
        assert!(
            wait(&mut t, |t| t.online.as_ref().unwrap().ctrl.devices()[0].state() == DeviceState::Running),
            "{:?}",
            t.online.as_ref().unwrap().ctrl.devices()[0].state()
        );

        // Outputs set by hand come back on the inputs (the device loops them).
        let rt = t.online.as_ref().unwrap().ctrl.devices()[0].clone();
        rt.set_output(1, 1, 0, &[0x12, 0x34]).unwrap();
        assert!(wait(&mut t, |_| rt.input(2, 1).is_some_and(|(v, _)| v == [0x12, 0x34])), "{:?}", rt.input(2, 1));
        t.go_offline();
        assert!(t.online.is_none());
    }
}
