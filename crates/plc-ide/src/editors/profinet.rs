//! Profinet IO: the devices a Raspberry Pi connects as an IO controller, configured
//! from their GSDML files, and where their data sits in the process images.

use super::EditCtx;
use crate::profinet::{self as pn, Catalog};
use crate::style::palette;
use crate::widgets::{diag_list, editor_header};
use egui::{RichText, TextEdit};
use plc_core::io::Family;
use plc_core::profinet::{PnDevice, ProfinetConfig, AREA_SIZE};
use plc_core::Project;
use std::net::Ipv4Addr;

/// Editor state that is not part of the project.
#[derive(Default)]
pub struct PnState {
    catalog: Option<Catalog>,
    selected: Option<usize>,
    /// Text of the address fields of the selected device, while typed.
    edit: Option<(usize, [String; 3])>,
    message: Option<(bool, String)>,
}

impl PnState {
    fn catalog(&mut self) -> &mut Catalog {
        self.catalog.get_or_insert_with(Catalog::load)
    }

    fn ok(&mut self, m: impl Into<String>) {
        self.message = Some((false, m.into()));
    }

    fn fail(&mut self, m: impl Into<String>) {
        self.message = Some((true, m.into()));
    }
}

/// The next free IP address after the devices' (in the first device's subnet), and
/// a name of station that is not taken.
fn next_free(cfg: &ProfinetConfig, base: &str) -> (Ipv4Addr, String) {
    let mut ip = cfg.devices.iter().map(|d| u32::from(d.ip)).max().map_or(Ipv4Addr::new(192, 168, 0, 10), |m| Ipv4Addr::from(m + 1));
    while cfg.devices.iter().any(|d| d.ip == ip) {
        ip = Ipv4Addr::from(u32::from(ip) + 1);
    }
    let base: String = base.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let base = base.trim_matches('-').split("--").filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
    let base = if base.is_empty() || base.starts_with(|c: char| c.is_ascii_digit()) { format!("io-{base}") } else { base };
    let base: String = base.chars().take(40).collect::<String>().trim_end_matches('-').to_string();
    let mut n = 1;
    let mut name = format!("{base}-{n}");
    while cfg.devices.iter().any(|d| d.station_name == name) {
        n += 1;
        name = format!("{base}-{n}");
    }
    (ip, name)
}

pub fn show(ui: &mut egui::Ui, p: &mut Project, st: &mut PnState, ctx: &mut EditCtx) {
    editor_header(ui, "Profinet IO", "The Pi as IO controller: devices from GSDML files, mapped to %I and %Q");
    if p.device.family() != Family::RaspberryPi {
        ui.label(format!("Profinet IO needs a Raspberry Pi; this project is for a {}. Change the target in Device configuration.", p.device.label()));
        return;
    }
    let pal = palette(ui);
    let mut cfg = p.profinet.clone().unwrap_or_default();
    let before = cfg.clone();
    let mut discrete = false;

    ui.horizontal(|ui| {
        ui.label("Interface:");
        ui.add(TextEdit::singleline(&mut cfg.interface).desired_width(70.0)).on_hover_text("The Pi's network interface the devices are on (eth0: the wired port)");
        ui.label("Controller name:");
        ui.add(TextEdit::singleline(&mut cfg.station_name).desired_width(170.0)).on_hover_text("The Pi's name of station on the Profinet network");
        ui.separator();
        if ui.button("📦 Install GSDML…").on_hover_text("Add a device description file (GSDML-*.xml) to the catalog").clicked()
            && let Some(paths) = rfd::FileDialog::new().add_filter("GSDML", &["xml", "XML"]).pick_files()
        {
            for path in paths {
                match st.catalog().install(&path) {
                    Ok(n) => st.ok(format!("Installed {n}")),
                    Err(e) => st.fail(e),
                }
            }
        }
        if ui.button("⬇ Import FieldLink project…").on_hover_text("Take the devices of a FieldLink project (.flproj), with their modules and parameters").clicked()
            && let Some(path) = rfd::FileDialog::new().add_filter("FieldLink project", &["flproj"]).pick_file()
        {
            let catalog = st.catalog();
            match pn::import_flproj(&path, catalog) {
                Ok((_, devices, problems)) => {
                    let mut added = 0;
                    for d in devices {
                        if cfg.devices.iter().any(|o| o.station_name == d.station_name) {
                            continue;
                        }
                        cfg.devices.push(d);
                        let i = cfg.devices.len() - 1;
                        cfg.assign_addresses(i, &p.io);
                        added += 1;
                    }
                    discrete = true;
                    if problems.is_empty() {
                        st.ok(format!("Imported {added} devices"));
                    } else {
                        st.fail(format!("Imported {added} devices. Not imported: {}", problems.join("; ")));
                    }
                }
                Err(e) => st.fail(e),
            }
        }
    });
    if let Some((err, m)) = &st.message {
        ui.label(RichText::new(m).color(if *err { pal.error } else { pal.wire }));
    }
    diag_list(ui, ctx.diags);
    ui.separator();

    let catalog = st.catalog.get_or_insert_with(Catalog::load);
    let mut add: Option<(String, String)> = None;
    egui::Panel::left("pn_catalog").resizable(true).default_size(260.0).show(ui, |ui| {
        ui.strong("Catalog");
        egui::ScrollArea::vertical().id_salt("pn_cat").show(ui, |ui| {
            for g in &catalog.files {
                let title = if g.vendor_name.is_empty() { g.file_name.clone() } else { format!("{} · {}", g.vendor_name, g.family.trim_matches([' ', '/'])) };
                egui::CollapsingHeader::new(title).id_salt(("pn_gsd", &g.file_name)).show(ui, |ui| {
                    ui.label(RichText::new(&g.file_name).small().weak());
                    for dap in &g.daps {
                        ui.horizontal(|ui| {
                            if ui.small_button("➕").on_hover_text("Add a device of this kind").clicked() {
                                add = Some((g.file_name.clone(), dap.id.clone()));
                            }
                            ui.label(&dap.name).on_hover_text(&dap.info);
                        });
                    }
                });
            }
            for e in &catalog.errors {
                ui.label(RichText::new(e).small().color(pal.warning));
            }
            ui.add_space(6.0);
            ui.label(RichText::new("GSDML files installed here or in FieldLink are listed.").small().weak());
        });
    });
    if let Some((file, dap)) = add {
        let g = catalog.file(&file).expect("listed");
        let dap_name = g.dap(&dap).map_or("io", |d| d.dns_name.as_str()).to_string();
        let (ip, name) = next_free(&cfg, if dap_name.is_empty() { &file } else { &dap_name });
        match pn::new_device(g, &dap, &name, ip, catalog) {
            Ok(d) => {
                cfg.devices.push(d);
                let i = cfg.devices.len() - 1;
                cfg.assign_addresses(i, &p.io);
                st.selected = Some(i);
                st.edit = None;
                discrete = true;
            }
            Err(e) => st.message = Some((true, e)),
        }
    }

    let catalog = st.catalog.get_or_insert_with(Catalog::load);
    egui::ScrollArea::vertical().id_salt("pn_main").auto_shrink([false, false]).show(ui, |ui| {
        if cfg.devices.is_empty() {
            ui.label("No devices yet. Add one from the catalog (➕), or import a FieldLink project.");
        } else {
            device_table(ui, &cfg, &mut st.selected);
        }
        let Some(i) = st.selected.filter(|&i| i < cfg.devices.len()) else { return };
        ui.separator();
        let mut remove = false;
        let mut tags = false;
        let mut changed = false;
        let mut msg: Option<(bool, String)> = None;
        {
            let d = &mut cfg.devices[i];
            if st.edit.as_ref().is_none_or(|(n, _)| *n != i) {
                st.edit = Some((i, [d.ip.to_string(), d.netmask.to_string(), d.gateway.to_string()]));
            }
            let texts = &mut st.edit.as_mut().unwrap().1;
            ui.horizontal(|ui| {
                ui.heading(&d.station_name);
                ui.label(RichText::new(format!("{} ({})", d.type_name, d.gsd)).weak());
            });
            egui::Grid::new("pn_dev").num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
                ui.label("Name of station");
                ui.add_sized([200.0, 20.0], TextEdit::singleline(&mut d.station_name));
                ui.label("Update time");
                let ms = d.cycle_ms();
                egui::ComboBox::from_id_salt("pn_update").selected_text(format!("{ms} ms")).show_ui(ui, |ui| {
                    for t in pn::UPDATE_TIMES_MS {
                        if ui.selectable_label(ms == t as f64, format!("{t} ms")).clicked() {
                            d.send_clock_factor = 32;
                            d.reduction_ratio = t;
                        }
                    }
                });
                ui.end_row();
                for (k, label) in ["IP address", "Subnet mask", "Router"].iter().enumerate() {
                    ui.label(*label);
                    let ok = texts[k].trim().parse::<Ipv4Addr>();
                    let r = ui.add_sized([200.0, 20.0], TextEdit::singleline(&mut texts[k]).text_color_opt(ok.is_err().then_some(pal.error)));
                    if r.changed()
                        && let Ok(a) = texts[k].trim().parse::<Ipv4Addr>()
                    {
                        *[&mut d.ip, &mut d.netmask, &mut d.gateway][k] = a;
                    }
                    if k == 0 {
                        ui.label("Watchdog");
                        ui.add(egui::DragValue::new(&mut d.watchdog_factor).range(3..=255).suffix(" cycles"))
                            .on_hover_text("Missed updates before the device drops the connection");
                    }
                    ui.end_row();
                }
            });
            ui.horizontal(|ui| {
                tags = ui.button("🏷 Create tags").on_hover_text("A PLC tag for every data item, at its address").clicked();
                remove = ui.button("🗑 Remove device").clicked();
                ui.label(RichText::new(format!("{} input bytes, {} output bytes", d.input_bytes(), d.output_bytes())).weak());
            });
            ui.add_space(4.0);
            match catalog.file(&d.gsd) {
                Some(g) => changed |= modules(ui, d, g),
                None => {
                    ui.label(RichText::new(format!("{} is not installed: install it to change the modules. The addresses can still be changed.", d.gsd)).color(pal.warning));
                }
            }
            if addresses(ui, d) {
                discrete = true;
            }
        }
        if changed {
            discrete = true;
            if let Err(e) = pn::update(&mut cfg, i, &p.io, catalog) {
                msg = Some((true, e));
            }
        }
        if msg.is_some() {
            st.message = msg;
        }
        if remove {
            cfg.devices.remove(i);
            st.selected = None;
            st.edit = None;
            discrete = true;
        }
        if tags {
            p.profinet = Some(cfg.clone());
            let n = pn::make_tags(p, i);
            st.message = Some((false, format!("{n} tags added")));
            discrete = true;
        }
    });

    if cfg != before || discrete {
        let empty = cfg.devices.is_empty() && cfg == ProfinetConfig::default();
        p.profinet = if empty { None } else { Some(cfg) };
        if discrete {
            ctx.discrete = true;
        }
    }
}

fn device_table(ui: &mut egui::Ui, cfg: &ProfinetConfig, selected: &mut Option<usize>) {
    egui::Grid::new("pn_devices").striped(true).num_columns(5).spacing([14.0, 4.0]).show(ui, |ui| {
        for h in ["Name of station", "IP address", "Device", "Update", "Data in / out"] {
            ui.strong(h);
        }
        ui.end_row();
        for (i, d) in cfg.devices.iter().enumerate() {
            if ui.selectable_label(*selected == Some(i), &d.station_name).clicked() {
                *selected = Some(i);
            }
            ui.label(d.ip.to_string());
            ui.label(&d.type_name);
            ui.label(format!("{} ms", d.cycle_ms()));
            ui.label(format!("{} / {} bytes", d.input_bytes(), d.output_bytes()));
            ui.end_row();
        }
    });
}

/// The modules per slot and the chosen submodules. Returns whether something
/// changed (the device must be resolved again).
fn modules(ui: &mut egui::Ui, d: &mut PnDevice, g: &fieldlink_core::gsd::GsdFile) -> bool {
    let mut changed = false;
    let plugged = pn::plugged(d);
    egui::CollapsingHeader::new(RichText::new("Modules").strong()).id_salt("pn_modules").default_open(true).show(ui, |ui| {
        egui::Grid::new("pn_slots").striped(true).num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
            for (slot, allowed) in pn::slot_choices(g, &d.dap_id) {
                ui.label(format!("Slot {slot}"));
                let cur = plugged.iter().find(|s| s.slot == slot).map(|s| s.module_id.clone());
                let text = cur.as_deref().and_then(|id| g.module(id)).map_or("—".to_string(), |m| m.name.clone());
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt(("pn_mod", slot)).width(260.0).selected_text(text).show_ui(ui, |ui| {
                        if ui.selectable_label(cur.is_none(), "—").clicked() && cur.is_some() {
                            pn::plug(d, g, slot, None);
                            changed = true;
                        }
                        for m in &allowed {
                            let r = ui.selectable_label(cur.as_deref() == Some(m.id.as_str()), &m.name).on_hover_text(format!("{}\n{} bytes in, {} bytes out", m.info, m.input_len(), m.output_len()));
                            if r.clicked() && cur.as_deref() != Some(m.id.as_str()) {
                                pn::plug(d, g, slot, Some(&m.id));
                                changed = true;
                            }
                        }
                    });
                    // Selectable subslots: drive telegrams and the like.
                    if let Some(m) = cur.as_deref().and_then(|id| g.module(id)) {
                        for sub in m.selectable_subslots() {
                            let chosen = pn::chosen(d, slot, sub);
                            let name = chosen.as_deref().and_then(|id| g.submodule(id)).map_or("—".to_string(), |s| s.name.clone());
                            egui::ComboBox::from_id_salt(("pn_sub", slot, sub)).selected_text(name).show_ui(ui, |ui| {
                                if ui.selectable_label(chosen.is_none(), "—").clicked() && chosen.is_some() {
                                    pn::choose_submodule(d, slot, sub, None);
                                    changed = true;
                                }
                                for id in m.allowed_in(sub) {
                                    let Some(s) = g.submodule(id) else { continue };
                                    let label = if s.profisafe { format!("{} (PROFIsafe: not supported)", s.name) } else { s.name.clone() };
                                    let r = ui.add_enabled_ui(!s.profisafe, |ui| ui.selectable_label(chosen.as_deref() == Some(id), label)).inner;
                                    if r.clicked() && chosen.as_deref() != Some(id) {
                                        pn::choose_submodule(d, slot, sub, Some(id));
                                        changed = true;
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
    changed
}

/// The submodules with data and their addresses. Returns whether one changed.
fn addresses(ui: &mut egui::Ui, d: &mut PnDevice) -> bool {
    let mut changed = false;
    egui::CollapsingHeader::new(RichText::new("Addresses").strong()).id_salt("pn_addr").default_open(true).show(ui, |ui| {
        egui::Grid::new("pn_addrs").striped(true).num_columns(4).spacing([12.0, 3.0]).show(ui, |ui| {
            for h in ["Slot", "Submodule", "Inputs", "Outputs"] {
                ui.strong(h);
            }
            ui.end_row();
            for s in d.slots.iter_mut() {
                for ss in s.subslots.iter_mut() {
                    if ss.input_len == 0 && ss.output_len == 0 {
                        continue;
                    }
                    ui.label(format!("{}.{}", s.slot, ss.subslot));
                    ui.label(&ss.name).on_hover_text(items_text(ss));
                    for (len, addr, p) in [(ss.input_len, &mut ss.i_addr, "I"), (ss.output_len, &mut ss.q_addr, "Q")] {
                        if len == 0 {
                            ui.label("");
                            continue;
                        }
                        ui.horizontal(|ui| {
                            let mut a = addr.unwrap_or(0);
                            let max = AREA_SIZE.saturating_sub(len as u32);
                            if ui.add(egui::DragValue::new(&mut a).range(0..=max).prefix(format!("%{p}B"))).changed() {
                                *addr = Some(a);
                                changed = true;
                            }
                            ui.label(RichText::new(format!("..%{p}B{}", a + len as u32 - 1)).weak());
                        });
                    }
                    ui.end_row();
                }
            }
        });
    });
    changed
}

fn items_text(ss: &plc_core::profinet::PnSubslot) -> String {
    let mut t = String::new();
    for (dir, list, base, p) in [("In", &ss.inputs, ss.i_addr, "I"), ("Out", &ss.outputs, ss.q_addr, "Q")] {
        let mut at = base.unwrap_or(0);
        for i in list {
            let area = if p == "I" { plc_core::address::Area::I } else { plc_core::address::Area::Q };
            let addr = base.and_then(|_| i.address(area, at)).unwrap_or_else(|| format!("%{p}B{at}"));
            t.push_str(&format!("{dir}: {addr}  {}  ({}, {} bytes)\n", i.name, i.data_type, i.length));
            at += i.length as u32;
        }
    }
    t.trim_end().to_string()
}
