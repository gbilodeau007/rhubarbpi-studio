//! The Network scan tab: the Ethernet devices on one of the PC's network adapters, with
//! MAC, name and IP address, and which of them speak Profinet.

use crate::netscan::{self, Device, Scan};
use crate::rawlink;
use egui::{Color32, RichText, TextEdit};
use fieldlink_core::net::{self as fnet, AdapterInfo};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const OK_GREEN: Color32 = Color32::from_rgb(60, 170, 80);
const ERR_RED: Color32 = Color32::from_rgb(210, 80, 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Network adapter name; empty = the first one.
    pub adapter: String,
    /// Address ranges searched besides the adapter's own subnet.
    pub ranges: String,
    pub profinet_only: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { adapter: String::new(), ranges: "192.168.0.0/24, 192.168.1.0/24, 192.168.2.0/24, 10.0.0.0/24, 172.16.0.0/24".into(), profinet_only: false }
    }
}

pub struct ScanTab {
    cfg: Settings,
    adapters: Vec<AdapterInfo>,
    error: Option<String>,
    scan: Option<Scan>,
    /// The adapter of the results shown.
    scanned: Option<AdapterInfo>,
}

fn own(a: &AdapterInfo) -> Option<(std::net::Ipv4Addr, u8)> {
    a.ipv4.map(|ip| (ip, a.prefix_len))
}

impl ScanTab {
    pub fn new(cfg: Settings) -> Self {
        let mut t = ScanTab { cfg, adapters: Vec::new(), error: None, scan: None, scanned: None };
        t.refresh_adapters();
        t
    }

    pub fn settings(&self) -> Settings {
        self.cfg.clone()
    }

    fn refresh_adapters(&mut self) {
        self.error = None;
        match fnet::list_adapters() {
            Ok(a) => self.adapters = a.into_iter().filter(|a| a.mac != [0; 6]).collect(),
            Err(e) => {
                self.adapters.clear();
                self.error = Some(format!("No network adapters for raw Ethernet: {e}"));
            }
        }
        if !self.adapters.iter().any(|a| a.name == self.cfg.adapter) {
            let first = self.adapters.iter().find(|a| a.ipv4.is_some()).or(self.adapters.first());
            self.cfg.adapter = first.map(|a| a.name.clone()).unwrap_or_default();
        }
    }

    fn start(&mut self) -> Result<(), String> {
        let typed = netscan::parse_ranges(&self.cfg.ranges)?;
        // Listed again: the address may have changed since.
        self.refresh_adapters();
        if let Some(e) = &self.error {
            return Err(e.clone());
        }
        let a = self.adapters.iter().find(|a| a.name == self.cfg.adapter).ok_or("Choose a network adapter")?.clone();
        let link = rawlink::open(&a).map_err(|e| {
            if cfg!(target_os = "linux") && e.kind() == std::io::ErrorKind::PermissionDenied {
                let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
                format!("Raw Ethernet needs the CAP_NET_RAW capability. Close CommTest, run this once, and start it again:\nsudo setcap cap_net_raw+ep '{exe}'")
            } else {
                format!("Cannot open {} for raw Ethernet: {e}", a.description)
            }
        })?;
        let mut ips = own(&a).map(netscan::own_range).unwrap_or_default();
        ips.extend(typed);
        self.scan = Some(Scan::start(link, own(&a), ips));
        self.scanned = Some(a);
        Ok(())
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("scan_bar").show(ui, |ui| self.bar(ui));
        egui::CentralPanel::default().show(ui, |ui| self.results(ui));
    }

    fn bar(&mut self, ui: &mut egui::Ui) {
        let running = self.scan.as_ref().is_some_and(|s| !s.progress().done);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!running, |ui| {
                ui.label("Network adapter (NIC)");
                let shown = self.adapters.iter().find(|a| a.name == self.cfg.adapter).map_or("none".to_string(), |a| a.label());
                egui::ComboBox::from_id_salt("scan_adapter").width(380.0).selected_text(shown).show_ui(ui, |ui| {
                    for a in &self.adapters {
                        ui.selectable_value(&mut self.cfg.adapter, a.name.clone(), a.label());
                    }
                });
                if ui.small_button("⟳").on_hover_text("List the adapters again").clicked() {
                    self.refresh_adapters();
                }
            });
            if running {
                if ui.button("⏹ Stop").clicked()
                    && let Some(s) = &self.scan
                {
                    s.stop();
                }
            } else if ui.button("🔍 Scan").on_hover_text("Find the Ethernet devices on this adapter's network. It only asks: nothing on the devices is changed.").clicked() {
                self.error = self.start().err();
            }
            ui.separator();
            ui.checkbox(&mut self.cfg.profinet_only, "Show Profinet devices only");
        });
        ui.horizontal(|ui| {
            ui.label("Also search");
            let bad = netscan::parse_ranges(&self.cfg.ranges).err();
            let edit = TextEdit::singleline(&mut self.cfg.ranges).desired_width(f32::INFINITY).text_color_opt(bad.is_some().then_some(ERR_RED));
            ui.add_enabled(!running, edit).on_hover_text(bad.unwrap_or_else(|| {
                "Subnets, ranges or addresses to search besides the adapter's own subnet: 192.168.0.0/24, 10.0.0.1-10.0.0.50, 172.16.5.9.\n\
                 The PC needs no address in them. Profinet devices are found in any subnet, listed here or not."
                    .into()
            }));
        });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(ERR_RED));
        }
        ui.add_space(2.0);
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        let (Some(scan), Some(adapter)) = (&self.scan, &self.scanned) else {
            ui.label(RichText::new("Choose the network adapter wired to the devices and press Scan. The devices do not have to be in the PC's subnet.").weak());
            return;
        };
        let p = scan.progress();
        if !p.done {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
        let profinet = p.devices.iter().filter(|d| d.profinet.is_some()).count();
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{} devices, {profinet} Profinet", p.devices.len()));
            ui.label(RichText::new(format!("on {}", adapter.description)).weak());
            if p.done {
                ui.label(RichText::new("scan ended").weak());
            } else {
                ui.spinner();
                let text = if p.listening { "listening for more devices…".into() } else { format!("searching addresses, {} of {}…", p.sent, p.total) };
                ui.label(text);
            }
        });
        if !p.learned.is_empty() {
            let nets: Vec<String> = p.learned.iter().map(|n| format!("{n}/24")).collect();
            ui.label(RichText::new(format!("Also searched, because a device there was found: {}", nets.join(", "))).weak());
        }
        if let Some(e) = &p.error {
            ui.label(RichText::new(format!("The scan stopped: {e}")).color(ERR_RED));
        }
        ui.separator();
        let mut rows: Vec<&Device> = p.devices.iter().filter(|d| d.profinet.is_some() || !self.cfg.profinet_only).collect();
        // By address; those without one last.
        rows.sort_by_key(|d| (d.ips.is_empty(), d.ips.iter().min().copied(), d.mac));
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("scan_found").striped(true).num_columns(5).spacing([22.0, 5.0]).show(ui, |ui| {
                for h in ["Profinet", "Name", "IP address", "MAC", "Details"] {
                    ui.strong(h);
                }
                ui.end_row();
                for d in rows {
                    row(ui, d, own(adapter));
                    ui.end_row();
                }
            });
        });
    }
}

fn row(ui: &mut egui::Ui, d: &Device, own: Option<(std::net::Ipv4Addr, u8)>) {
    match &d.profinet {
        Some(_) => ui.label(RichText::new("● Profinet").color(OK_GREEN).strong()).on_hover_text("It answered the Profinet (DCP) request"),
        None => ui.label(RichText::new("—").weak()).on_hover_text("No answer to the Profinet (DCP) request"),
    };
    if d.name.is_empty() {
        ui.label(RichText::new("(no name)").weak());
    } else {
        ui.label(&d.name).on_hover_text(d.name_source.text());
    }
    ui.horizontal(|ui| {
        if d.ips.is_empty() {
            let (text, hint) = if d.profinet.is_some() { ("not set", "The device has no IP address yet") } else { ("unknown", "It was heard on the network, but its IP address was not. Add its subnet to \"Also search\".") };
            ui.label(RichText::new(text).weak()).on_hover_text(hint);
            return;
        }
        // A router may answer for many addresses.
        const SHOWN: usize = 3;
        let mut ips = d.ips.clone();
        ips.sort();
        let list = |ips: &[std::net::Ipv4Addr], sep: &str| ips.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(sep);
        ui.label(RichText::new(list(&ips[..ips.len().min(SHOWN)], ", ")).monospace());
        if ips.len() > SHOWN {
            ui.label(format!("+{}", ips.len() - SHOWN)).on_hover_text(list(&ips[..ips.len().min(40)], "\n"));
        }
        if own.is_none_or(|o| !ips.iter().any(|ip| netscan::in_subnet(*ip, o))) {
            ui.label(RichText::new("other subnet").small().weak()).on_hover_text("Not in the subnet of this network adapter: to connect to it, give the PC or the device an address in the same subnet");
        }
    });
    ui.label(RichText::new(fnet::format_mac(&d.mac)).monospace());
    match &d.profinet {
        Some(p) => {
            let parts = [p.station_type.clone(), p.role_text(), format!("vendor {:#06x}, device {:#06x}", p.vendor_id, p.device_id)];
            ui.label(parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ·  "));
        }
        None => {
            ui.label("");
        }
    }
}
