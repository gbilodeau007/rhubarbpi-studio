//! The PLC simulator: runs the compiled program on the VM inside the IDE, in real
//! time, with a panel for inputs, outputs and run control.

use crate::app::Tab;
use crate::online::View;
use crate::style::palette;
use egui::{Color32, RichText, Sense, Vec2};
use plc_compiler::compile::{tag_address, SrcLoc};
use plc_compiler::Compiled;
use plc_core::io::IoMode;
use plc_core::{Id, Project};
use plc_link::Sample;
use plc_vm::layout::{I_SIZE, I_START};
use plc_vm::{Mode, Plc, Ty};
use std::time::Instant;

pub struct Sim {
    pub compiled: Compiled,
    pub plc: Plc,
    /// The project as downloaded, to notice later edits.
    pub downloaded: Project,
    t0: Instant,
    next_cycle: i64,
    /// Time between scan cycles, in ms.
    pub period_ms: i64,
    /// Values recorded after every cycle for a trend, and the samples not yet taken.
    pub probe: Vec<(u32, Ty)>,
    pub samples: Vec<Sample>,
    /// Wall time of the last cycle, in microseconds.
    pub cycle_us: f64,
    /// Program fault, described, with where it happened.
    pub fault: Option<(String, Option<(Id, SrcLoc)>)>,
    /// Simulated encoders and steppers, by first GPIO.
    pub encoders: Vec<SimEncoder>,
    pub steppers: Vec<SimStepper>,
    /// NeoPixel strings: GPIO and the address of their pixel buffer.
    pub leds: Vec<(u8, u32)>,
    /// Serial ports, with no device on the other end.
    pub serial: Vec<SimSerial>,
    /// The web server's page, served on this computer.
    pub web: Option<crate::sim_web::SimWeb>,
    /// The OPC UA server, served on this computer.
    pub opcua: Option<crate::sim_opcua::SimOpcUa>,
    /// The Modbus server (on this computer) and clients (from this computer).
    pub modbus: Option<crate::sim_modbus::SimModbus>,
    pub csv: Option<crate::sim_csv::SimCsv>,
}

/// A serial port in the simulation. With loopback on, its telegrams come back to it,
/// as with TX wired to RX; otherwise what it sends goes nowhere.
pub struct SimSerial {
    pub point: plc_vm::image::IoPoint,
    pub loopback: bool,
    incoming: std::collections::VecDeque<u8>,
}

/// An encoder in the simulation: turned by hand from the panel, or spinning.
pub struct SimEncoder {
    pub gpio: u8,
    addr: u32,
    pub count: i32,
    /// Counts per second while spinning.
    pub spin: f64,
    frac: f64,
}

/// A stepper in the simulation: steps towards its target at the commanded speed.
pub struct SimStepper {
    pub gpio: u8,
    out: u32,
    pos_addr: u32,
    pub pos: i32,
    pub target: i32,
    pub speed: u32,
    frac: f64,
}

impl SimStepper {
    /// Steps made in `dt` seconds, like the device's step generator.
    fn advance(&mut self, dt: f64) {
        let left = (self.target as i64 - self.pos as i64).unsigned_abs();
        if left == 0 || self.speed == 0 {
            self.frac = 0.0;
            return;
        }
        self.frac += self.speed.min(plc_vm::hsio::MAX_STEP_HZ) as f64 * dt;
        let n = (self.frac.floor() as u64).min(left);
        self.frac -= n as f64;
        let n = n as i64 * if self.target > self.pos { 1 } else { -1 };
        self.pos = (self.pos as i64 + n) as i32;
        if self.pos == self.target {
            self.frac = 0.0;
        }
    }
}

/// What the panel asks the app to do.
pub enum SimAction {
    Open(Tab, Option<SrcLoc>),
    Download,
    Close,
}

impl Sim {
    pub fn new(compiled: Compiled, project: &Project) -> Sim {
        Self::with_inputs(compiled, project, None)
    }

    fn with_inputs(compiled: Compiled, project: &Project, inputs: Option<Vec<u8>>) -> Sim {
        let mut plc = Plc::new(compiled.program.clone());
        if let Some(i) = inputs {
            plc.vm.mem[I_START as usize..(I_START + I_SIZE) as usize].copy_from_slice(&i);
        }
        let mut s = Sim {
            compiled,
            plc,
            downloaded: project.clone(),
            t0: Instant::now(),
            next_cycle: 0,
            period_ms: 10,
            probe: Vec::new(),
            samples: Vec::new(),
            cycle_us: 0.0,
            fault: None,
            encoders: Vec::new(),
            steppers: Vec::new(),
            leds: Vec::new(),
            serial: Vec::new(),
            web: None,
            opcua: None,
            modbus: None,
            csv: None,
        };
        if let Ok(image) = plc_compiler::build_image(project, &s.compiled) {
            s.leds = image.io.iter().filter(|p| p.kind == plc_vm::image::IoKind::NeoPixel).map(|p| (p.gpio, p.addr)).collect();
            s.serial = image
                .io
                .iter()
                .filter(|p| matches!(p.kind, plc_vm::image::IoKind::Serial { .. }))
                .map(|p| SimSerial { point: *p, loopback: true, incoming: Default::default() })
                .collect();
            s.web = image.web.map(crate::sim_web::SimWeb::start);
            s.opcua = image.opcua.map(|o| crate::sim_opcua::SimOpcUa::start(o, &project.name));
            if image.modbus_server.is_some() || !image.modbus_clients.is_empty() || !image.logix_clients.is_empty() || !image.rtu_masters.is_empty() || !image.rtu_slaves.is_empty() || image.enip.is_some() {
                let mut m = crate::sim_modbus::SimModbus::start(image.modbus_server, image.modbus_clients, image.logix_clients, image.rtu_masters, image.rtu_slaves);
                if let Some(a) = image.enip {
                    m.start_adapter(a, plc_logix::adapter::PORTS);
                }
                s.modbus = Some(m);
            }
        }
        if let Ok(image) = plc_compiler::build_image(project, &s.compiled)
            && !image.csv.is_empty()
            && let Some(dir) = crate::sim_csv::folder()
        {
            s.csv = Some(crate::sim_csv::SimCsv::start(image.csv, dir));
        }
        // Encoder counts and stepper positions carry over a download, as in the field.
        for ch in &project.io {
            let addrs: Vec<u32> = ch.addresses().iter().filter_map(|a| tag_address(&a.0).ok()).collect();
            let read = |plc: &Plc, a: u32| plc.vm.read(Ty::I32, a).unwrap_or(0) as i32;
            match ch.mode {
                IoMode::Encoder { .. } if !addrs.is_empty() => {
                    let count = read(&s.plc, addrs[0]);
                    s.encoders.push(SimEncoder { gpio: ch.gpio, addr: addrs[0], count, spin: 0.0, frac: 0.0 });
                }
                IoMode::Stepper { .. } if addrs.len() == 3 => {
                    let pos = read(&s.plc, addrs[2]);
                    s.steppers.push(SimStepper { gpio: ch.gpio, out: addrs[0], pos_addr: addrs[2], pos, target: pos, speed: 0, frac: 0.0 });
                }
                _ => {}
            }
        }
        s.start(false);
        s
    }

    /// Replaces the program (after a download), keeping the state of the simulated
    /// inputs, as the field wiring of a real PLC would.
    pub fn reload(&mut self, compiled: Compiled, project: &Project) {
        let period = self.period_ms;
        let inputs = self.plc.vm.mem[I_START as usize..(I_START + I_SIZE) as usize].to_vec();
        let loopback: Vec<(u8, bool)> = self.serial.iter().map(|p| (p.point.gpio, p.loopback)).collect();
        // Frees the web, OPC UA and Modbus servers' ports for the new program.
        self.web = None;
        self.opcua = None;
        self.modbus = None;
        *self = Sim::with_inputs(compiled, project, Some(inputs));
        self.period_ms = period;
        for p in &mut self.serial {
            if let Some((_, on)) = loopback.iter().find(|l| l.0 == p.point.gpio) {
                p.loopback = *on;
            }
        }
    }

    /// Online access to the simulated program.
    pub fn view(&self) -> View<'_> {
        View { compiled: &self.compiled, project: &self.downloaded, mem: &self.plc.vm, label: "simulation" }
    }

    fn now(&self) -> i64 {
        self.t0.elapsed().as_millis() as i64
    }

    pub fn start(&mut self, warm: bool) {
        let now = self.now();
        self.fault = None;
        if let Some(c) = &mut self.csv {
            c.restart();
        }
        match self.plc.start(now, warm) {
            Ok(()) => {
                self.next_cycle = now;
                if let Some(c) = &mut self.csv {
                    c.requests(&mut self.plc.vm.mem);
                }
            }
            Err(f) => self.record_fault(f),
        }
    }

    pub fn stop(&mut self) {
        self.plc.stop();
        for st in &mut self.steppers {
            st.speed = 0;
        }
    }

    /// Hands what the serial ports received to their objects.
    fn serial_inputs(&mut self, now: i64) {
        for p in &mut self.serial {
            let bytes: Vec<u8> = p.incoming.drain(..).collect();
            plc_vm::serial::receive(&mut self.plc.vm, &p.point, &bytes, false, now);
        }
    }

    /// Sends the telegrams the program asked for: back to the port with loopback on.
    fn serial_outputs(&mut self) {
        for p in &mut self.serial {
            if let Some(t) = plc_vm::serial::telegram(&self.plc.vm, &p.point) {
                if p.loopback {
                    p.incoming.extend(t);
                }
                plc_vm::serial::sent(&mut self.plc.vm, &p.point);
            }
        }
    }

    /// Copies encoder counts and stepper positions into the inputs.
    fn fast_inputs(&mut self) {
        for e in &self.encoders {
            let _ = self.plc.vm.write(Ty::I32, e.addr, e.count as u32 as u64);
        }
        for st in &self.steppers {
            let _ = self.plc.vm.write(Ty::I32, st.pos_addr, st.pos as u32 as u64);
        }
    }

    /// Takes the stepper targets and speeds from the outputs, then lets `dt` seconds
    /// of motion and spinning pass.
    fn fast_outputs(&mut self, dt: f64) {
        for st in &mut self.steppers {
            st.target = self.plc.vm.read(Ty::I32, st.out).unwrap_or(0) as i32;
            st.speed = (self.plc.vm.read(Ty::I32, st.out + 32).unwrap_or(0) as i32).max(0) as u32;
            st.advance(dt);
        }
        for e in &mut self.encoders {
            e.frac += e.spin * dt;
            let n = e.frac.trunc();
            e.frac -= n;
            e.count = e.count.wrapping_add(n as i32);
        }
    }

    pub fn running(&self) -> bool {
        self.plc.mode == Mode::Run
    }

    fn record_fault(&mut self, f: plc_vm::PlcFault) {
        let loc = self.compiled.debug.locate(f.at.pc);
        let place = match loc {
            Some((id, l)) => {
                let block = self.downloaded.block(id).map_or("?".into(), |b| b.title());
                match l {
                    SrcLoc::Line(n) => format!(" in {block}, line {n}"),
                    SrcLoc::Network(n) => format!(" in {block}, network {}", n + 1),
                }
            }
            None => String::new(),
        };
        self.fault = Some((format!("{}{place}", f.at.fault), loc));
    }

    /// Runs the cycles that are due. Call once per frame.
    pub fn tick(&mut self, ctx: &egui::Context) {
        let now = self.now();
        let running = self.running();
        // The date and time tags follow this computer's clock, which counts as network
        // time: SET_CLOCK in the program answers 1 and changes nothing.
        if let Ok(unix) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            self.plc.vm.wall_offset = Some(unix.as_millis() as i64 - now);
            self.plc.vm.network_time = true;
        }
        if let Some(w) = &mut self.web {
            w.serve(ctx, &mut self.plc.vm.mem, &self.downloaded.name, running, now);
        }
        if let Some(o) = &self.opcua {
            o.exchange(&mut self.plc.vm.mem, running);
        }
        if let Some(m) = &self.modbus {
            m.serve(ctx, &mut self.plc.vm.mem, running);
        }
        if !running {
            return;
        }
        let mut n = 0;
        while self.next_cycle <= now && n < 200 {
            if let Some(c) = &mut self.csv {
                c.results(&mut self.plc.vm.mem);
            }
            self.fast_inputs();
            if let Some(w) = &self.web {
                // On this computer: up, at 127.0.0.1.
                plc_vm::web::network(&mut self.plc.vm, &w.server, w.url.is_ok(), 0x7F00_0001);
            }
            if let Some(o) = &self.opcua {
                plc_vm::opcua::network(&mut self.plc.vm.mem, &o.server, o.up(), 0x7F00_0001);
            }
            if let Some((cfg, _)) = self.modbus.as_ref().and_then(|m| m.server.as_ref()) {
                let up = self.modbus.as_ref().is_some_and(|m| m.server_up());
                plc_vm::modbus::server_network(&mut self.plc.vm.mem, cfg, up, 0x7F00_0001);
            }
            self.serial_inputs(self.next_cycle);
            let t = Instant::now();
            let r = self.plc.cycle(self.next_cycle);
            self.cycle_us = t.elapsed().as_secs_f64() * 1e6;
            if let Err(f) = r {
                self.record_fault(f);
                self.stop();
                return;
            }
            if let Some(c) = &mut self.csv {
                c.requests(&mut self.plc.vm.mem);
            }
            self.fast_outputs(self.period_ms as f64 / 1000.0);
            self.serial_outputs();
            if !self.probe.is_empty() {
                let values = self.probe.iter().map(|(a, t)| self.plc.vm.read(*t, *a).unwrap_or(0)).collect();
                self.samples.push(Sample { t_ms: self.next_cycle as u32, values });
            }
            self.next_cycle += self.period_ms;
            n += 1;
        }
        if self.next_cycle < now {
            // Too far behind (the window was hidden, or cycles are slow): skip ahead.
            self.next_cycle = now;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(self.period_ms.max(5) as u64));
    }

    fn read_bit(&self, addr: &str) -> Option<bool> {
        let a = tag_address(addr).ok()?;
        self.plc.vm.read(Ty::Bool, a).ok().map(|v| v != 0)
    }

    fn write_raw(&mut self, addr: &str, ty: Ty, v: u64) {
        if let Ok(a) = tag_address(addr) {
            let _ = self.plc.vm.write(ty, a, v);
        }
    }

    fn read_word(&self, addr: &str) -> Option<i64> {
        let a = tag_address(addr).ok()?;
        self.plc.vm.read(Ty::I16, a).ok().map(|v| v as i64)
    }
}

fn lamp(ui: &mut egui::Ui, on: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let c = rect.center();
    let fill = if on { Color32::from_rgb(40, 200, 70) } else { ui.visuals().extreme_bg_color };
    ui.painter().circle(c, 6.0, fill, egui::Stroke::new(1.0, ui.visuals().weak_text_color()));
}

/// The colours of a NeoPixel string as RGB, as the LEDs would show them.
fn led_colors(sim: &Sim, addr: u32) -> Vec<[u8; 3]> {
    if !sim.running() {
        return Vec::new();
    }
    let mem = &sim.plc.vm.mem;
    let base = addr - 8 * plc_vm::stdfb::NEO_HEADER;
    let rgb_order = sim.plc.vm.read(Ty::I16, base + 8 * 32).unwrap_or(0) == 1;
    plc_vm::runtime::pixel_bytes(mem, addr)
        .chunks(3)
        .map(|c| if rgb_order { [c[0], c[1], c[2]] } else { [c[1], c[0], c[2]] })
        .collect()
}

/// A row of LEDs, wrapping. The eye sees LED light roughly as gamma 1/2.2: a LED at
/// 30 % looks far brighter than 30 % grey, so the drawing applies it.
fn led_strip(ui: &mut egui::Ui, colors: &[[u8; 3]]) {
    let n = colors.len().max(1);
    let d = 11.0;
    let per_row = ((ui.available_width() / d) as usize).clamp(8, 40);
    let rows = n.div_ceil(per_row);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(per_row.min(n) as f32 * d, rows as f32 * d), Sense::hover());
    let shown = |v: u8| ((v as f32 / 255.0).powf(1.0 / 2.2) * 255.0) as u8;
    for i in 0..n {
        let c = rect.min + Vec2::new((i % per_row) as f32 * d + d / 2.0, (i / per_row) as f32 * d + d / 2.0);
        let fill = match colors.get(i) {
            Some(&[r, g, b]) if r | g | b != 0 => Color32::from_rgb(shown(r), shown(g), shown(b)),
            _ => ui.visuals().extreme_bg_color,
        };
        ui.painter().circle(c, d / 2.0 - 1.0, fill, egui::Stroke::new(0.5, ui.visuals().weak_text_color()));
    }
}

/// The simulator panel.
pub fn panel(ui: &mut egui::Ui, sim: &mut Sim, project: &Project) -> Option<SimAction> {
    let pal = palette(ui);
    let mut action = None;
    ui.horizontal(|ui| {
        ui.heading("Simulation");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("×").on_hover_text("Close the simulation").clicked() {
                action = Some(SimAction::Close);
            }
        });
    });
    ui.label(RichText::new(format!("Virtual {}", project.device.label())).weak());
    ui.separator();

    // Run control.
    ui.horizontal(|ui| {
        let (text, color) = match (sim.plc.mode, &sim.fault) {
            (Mode::Run, _) => ("RUN", Color32::from_rgb(40, 200, 70)),
            (_, Some(_)) => ("STOP (fault)", pal.error),
            _ => ("STOP", Color32::from_rgb(230, 170, 0)),
        };
        ui.label(RichText::new(format!("● {text}")).strong().color(color));
        ui.separator();
        if ui.add_enabled(!sim.running(), egui::Button::new("▶ Run")).on_hover_text("Warm restart: retentive data is kept").clicked() {
            sim.start(true);
        }
        if ui.add_enabled(sim.running(), egui::Button::new("⏹ Stop")).clicked() {
            sim.stop();
        }
        if ui.button("⟲ Reset").on_hover_text("Cold restart: all data back to its initial values").clicked() {
            sim.start(false);
        }
    });
    if let Some((msg, loc)) = sim.fault.clone() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("⛔ {msg}")).color(pal.error));
            if let Some((id, l)) = loc
                && ui.link("Show").clicked() {
                    action = Some(SimAction::Open(Tab::Block(id), Some(l)));
                }
        });
    }
    if !sim.downloaded.same_program(project) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("⚠ The project has changed since the last download.").color(pal.warning));
            if ui.button("⬇ Download").clicked() {
                action = Some(SimAction::Download);
            }
        });
    }
    if let Some(o) = &sim.opcua {
        ui.horizontal_wrapped(|ui| {
            ui.label("🔗 OPC UA:");
            match o.url() {
                Ok(Some(url)) => {
                    let mut text = url.clone();
                    ui.add(egui::TextEdit::singleline(&mut text).desired_width(200.0))
                        .on_hover_text("Connect an OPC UA client (UaExpert, pi_opcua_client…) to this address. Served on this computer only; the tags are ns=2;s=Tags.<name>.");
                    if ui.small_button("📋").on_hover_text("Copy").clicked() {
                        ui.ctx().copy_text(url);
                    }
                }
                Ok(None) => {
                    ui.label(RichText::new("starting… (the first start creates the certificate)").weak());
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                }
                Err(e) => {
                    ui.label(RichText::new(format!("not served: {e}")).color(pal.warning));
                }
            }
        });
    }
    if let Some(m) = &mut sim.modbus {
        if let Some(addr) = m.server_address() {
            ui.horizontal_wrapped(|ui| {
                ui.label("🔗 Modbus server:");
                match addr {
                    Ok(a) => {
                        let mut text = a.clone();
                        ui.add(egui::TextEdit::singleline(&mut text).desired_width(140.0)).on_hover_text(
                            "Connect a Modbus TCP client (a SCADA, mbpoll, QModMaster…) to this address. Served on this computer only; port 502 needs administrator rights, so the simulation may use 5020 or the next free port.",
                        );
                        if ui.small_button("📋").on_hover_text("Copy").clicked() {
                            ui.ctx().copy_text(a);
                        }
                    }
                    Err(e) => {
                        ui.label(RichText::new(format!("not served: {e}")).color(pal.warning));
                    }
                }
            });
        }
        if let Some((adapter, last)) = &m.adapter {
            let last = last.lock().map(|s| s.clone()).unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.label("🔗 EtherNet/IP adapter:")
                    .on_hover_text("A scanner on this computer reaches it at 127.0.0.1. It isn't served to the network: a real controller can only use the one on a Raspberry Pi.");
                match adapter {
                    Ok(a) => ui.label(RichText::new(format!("127.0.0.1:{} · {last}", a.ports().tcp)).weak()),
                    Err(e) => ui.label(RichText::new(format!("not served: {e}")).color(pal.warning)),
                };
            });
        }
        for c in &m.clients {
            let last = c.last.lock().map(|s| s.clone()).unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("🔗 {} → {}:", c.what, c.host)).on_hover_text("The simulation connects from this computer, so the other device must be reachable from here.");
                ui.label(RichText::new(last).weak());
            });
        }
        let mut picked = None;
        for (i, o) in m.rtu.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("🔌 {}:", o.what))
                    .on_hover_text("The project names a serial port of the Raspberry Pi. Pick one of this computer, with an RS-485 or RS-232 adapter, to try the object here. A master really writes to the devices on that line.");
                let shown = o.port.clone().unwrap_or_else(|| "not connected".into());
                egui::ComboBox::from_id_salt(("sim_rtu", i)).width(150.0).selected_text(shown).show_ui(ui, |ui| {
                    if ui.selectable_label(o.port.is_none(), "not connected").clicked() {
                        picked = Some((i, None));
                    }
                    for name in crate::device::serial_ports() {
                        if ui.selectable_label(o.port.as_ref() == Some(&name), &name).clicked() {
                            picked = Some((i, Some(name)));
                        }
                    }
                });
                let last = o.last.lock().map(|s| s.clone()).unwrap_or_default();
                ui.label(RichText::new(last).weak());
            });
        }
        if let Some((i, port)) = picked {
            m.pick_port(i, port);
        }
    }
    if let Some(c) = &sim.csv {
        ui.horizontal_wrapped(|ui| {
            ui.label("📄 CSV files:").on_hover_text(format!("The simulation keeps its files on this computer, in {}", c.dir().display()));
            ui.label(RichText::new(&c.last).weak());
            if ui.small_button("📂 Open folder").on_hover_text(c.dir().display().to_string()).clicked()
                && let Err(e) = crate::sim_csv::open_folder(c.dir())
            {
                eprintln!("{e}");
            }
        });
    }
    if let Some(w) = &sim.web {
        ui.horizontal_wrapped(|ui| {
            ui.label("🌐 Web page:");
            match &w.url {
                Ok(url) => {
                    ui.hyperlink_to(url, url).on_hover_text("Open the web server's page in your browser. It is served on this computer only.");
                }
                Err(e) => {
                    ui.label(RichText::new(format!("not served: {e}")).color(pal.warning));
                }
            }
        });
    }
    ui.horizontal(|ui| {
        ui.label("Cycle every");
        ui.add(egui::DragValue::new(&mut sim.period_ms).range(1..=1000).suffix(" ms"));
        ui.label(RichText::new(format!("cycles: {}  ·  {:.0} µs, {} steps", sim.plc.cycle_count, sim.cycle_us, sim.plc.last_steps)).weak().small());
    });
    ui.separator();

    egui::ScrollArea::vertical().id_salt("sim_scroll").auto_shrink([false, false]).show(ui, |ui| {
        let tag_at = |addr: &str| project.tags.iter().find(|t| t.address.eq_ignore_ascii_case(addr)).map(|t| t.name.clone());
        egui::CollapsingHeader::new(RichText::new("Inputs").strong()).default_open(true).show(ui, |ui| {
            let mut any = false;
            egui::Grid::new("sim_inputs").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                for ch in &project.io {
                    let label = format!("GPIO{} {}", ch.gpio, ch.address);
                    match ch.mode {
                        IoMode::DigitalIn { .. } => {
                            any = true;
                            ui.label(RichText::new(label).monospace());
                            ui.label(tag_at(&ch.address).unwrap_or_default());
                            let mut on = sim.read_bit(&ch.address).unwrap_or(false);
                            ui.horizontal(|ui| {
                                let text = if on { "1" } else { "0" };
                                if ui.toggle_value(&mut on, text).on_hover_text("Click to toggle").changed() {
                                    sim.write_raw(&ch.address, Ty::Bool, on as u64);
                                }
                                // A momentary push button: on while the mouse is held.
                                let push = ui.button("push").on_hover_text("Hold to press");
                                if push.is_pointer_button_down_on() {
                                    sim.write_raw(&ch.address, Ty::Bool, 1);
                                } else if push.drag_stopped() || push.clicked() {
                                    sim.write_raw(&ch.address, Ty::Bool, 0);
                                }
                            });
                            ui.end_row();
                        }
                        IoMode::Encoder { .. } => {
                            any = true;
                            ui.label(RichText::new(label).monospace()).on_hover_text("Encoder: count (4 per click of a knob)");
                            ui.label(tag_at(&ch.address).unwrap_or_default());
                            if let Some(e) = sim.encoders.iter_mut().find(|e| e.gpio == ch.gpio) {
                                ui.horizontal(|ui| {
                                    if ui.small_button("◀").on_hover_text("One click back (−4)").clicked() {
                                        e.count = e.count.wrapping_sub(4);
                                    }
                                    ui.add(egui::DragValue::new(&mut e.count).speed(1.0)).on_hover_text("The count: drag or type");
                                    if ui.small_button("▶").on_hover_text("One click forward (+4)").clicked() {
                                        e.count = e.count.wrapping_add(4);
                                    }
                                    ui.add(egui::DragValue::new(&mut e.spin).speed(10.0).range(-100_000.0..=100_000.0).prefix("spin ").suffix("/s"))
                                        .on_hover_text("Turn continuously, in counts per second (like an encoder on a motor)");
                                });
                            } else {
                                ui.label(RichText::new("download to simulate").weak());
                            }
                            ui.end_row();
                        }
                        IoMode::AnalogIn => {
                            any = true;
                            ui.label(RichText::new(label).monospace());
                            ui.label(tag_at(&ch.address).unwrap_or_default());
                            let mut v = sim.read_word(&ch.address).unwrap_or(0);
                            if ui.add(egui::Slider::new(&mut v, 0..=27648)).changed() {
                                sim.write_raw(&ch.address, Ty::I16, v as u64);
                            }
                            ui.end_row();
                        }
                        _ => {}
                    }
                }
            });
            if !any {
                ui.label(RichText::new("No inputs configured (see I/O configuration).").weak());
            }
        });
        egui::CollapsingHeader::new(RichText::new("Outputs").strong()).default_open(true).show(ui, |ui| {
            let mut any = false;
            egui::Grid::new("sim_outputs").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                for ch in &project.io {
                    let label = format!("GPIO{} {}", ch.gpio, ch.address);
                    match ch.mode {
                        IoMode::DigitalOut => {
                            any = true;
                            ui.label(RichText::new(label).monospace());
                            ui.label(tag_at(&ch.address).unwrap_or_default());
                            lamp(ui, sim.read_bit(&ch.address).unwrap_or(false));
                            ui.end_row();
                        }
                        IoMode::PwmOut { .. } => {
                            any = true;
                            ui.label(RichText::new(label).monospace());
                            ui.label(tag_at(&ch.address).unwrap_or_default());
                            let v = sim.read_word(&ch.address).unwrap_or(0);
                            ui.add(egui::ProgressBar::new((v as f32 / 27648.0).clamp(0.0, 1.0)).text(format!("{v}")).desired_width(140.0));
                            ui.end_row();
                        }
                        IoMode::ServoOut => {
                            any = true;
                            ui.label(RichText::new(label).monospace());
                            ui.label(tag_at(&ch.address).unwrap_or_default());
                            // Shown over the usual 500..2500 µs servo span.
                            let v = sim.read_word(&ch.address).unwrap_or(0);
                            let text = if v <= 0 { "no pulses".to_string() } else { format!("{v} µs") };
                            ui.add(egui::ProgressBar::new(((v as f32 - 500.0) / 2000.0).clamp(0.0, 1.0)).text(text).desired_width(140.0))
                                .on_hover_text("Servo pulse width; the bar spans 500..2500 µs");
                            ui.end_row();
                        }
                        IoMode::Stepper { dir } => {
                            any = true;
                            ui.label(RichText::new(label).monospace()).on_hover_text(format!("Stepper: STEP on GPIO{}, DIR on GPIO{dir}", ch.gpio));
                            ui.label(tag_at(&ch.address).unwrap_or_default());
                            match sim.steppers.iter().find(|st| st.gpio == ch.gpio) {
                                Some(st) => {
                                    let moving = st.speed > 0 && st.pos != st.target;
                                    let arrow = if !moving { "■" } else if st.target > st.pos { "▶" } else { "◀" };
                                    let text = if moving { format!("{arrow} {} · {}/s", st.pos, st.speed) } else { format!("{arrow} {} steps", st.pos) };
                                    ui.label(RichText::new(text).monospace().color(if moving { pal.live_on } else { pal.text }))
                                        .on_hover_text(format!("Position {} steps; target {}; speed {} steps/s", st.pos, st.target, st.speed));
                                }
                                None => {
                                    ui.label(RichText::new("download to simulate").weak());
                                }
                            }
                            ui.end_row();
                        }
                        IoMode::NeoPixel => {
                            any = true;
                            let strip = project.neopixels_on(ch.gpio).first().map(|b| b.name.clone());
                            ui.label(RichText::new(format!("GPIO{}", ch.gpio)).monospace()).on_hover_text("NeoPixel LED string");
                            ui.label(strip.map(|n| format!("\"{n}\"")).unwrap_or_default());
                            match sim.leds.iter().find(|l| l.0 == ch.gpio) {
                                Some(&(_, addr)) => led_strip(ui, &led_colors(sim, addr)),
                                None => {
                                    ui.label(RichText::new("download to simulate").weak());
                                }
                            }
                            ui.end_row();
                        }
                        IoMode::Serial { rx } => {
                            any = true;
                            let obj = project.serials_on(ch.gpio).first().map(|b| b.name.clone());
                            ui.label(RichText::new(format!("GPIO{}", ch.gpio)).monospace()).on_hover_text(format!("Serial port: TX GPIO{}, RX GPIO{rx}", ch.gpio));
                            ui.label(obj.as_ref().map(|n| format!("\"{n}\"")).unwrap_or_default());
                            let counts = obj.and_then(|n| {
                                let get = |f: &str| crate::online::Online::watch(&sim.view(), &format!("\"{n}\".{f}")).ok();
                                Some((get("GoodCount")?, get("BadCount")?, get("SentCount")?))
                            });
                            match sim.serial.iter_mut().find(|p| p.point.gpio == ch.gpio) {
                                Some(port) => {
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut port.loopback, "TX → RX").on_hover_text(
                                            "Loopback: telegrams sent come back to this port, as with TX wired to RX. Off: they go nowhere.",
                                        );
                                        if let Some((good, bad, sent)) = counts {
                                            ui.label(RichText::new(format!("sent {sent} · good {good} · bad {bad}")).monospace().small());
                                        }
                                    });
                                }
                                None => {
                                    ui.label(RichText::new("download to simulate").weak());
                                }
                            }
                            ui.end_row();
                        }
                        _ => {}
                    }
                }
            });
            if !any {
                ui.label(RichText::new("No outputs configured.").weak());
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("To watch and modify other values, open a watch table from the project tree.").weak().small());
    });
    action
}
