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
        };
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
        *self = Sim::with_inputs(compiled, project, Some(inputs));
        self.period_ms = period;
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
        match self.plc.start(now, warm) {
            Ok(()) => self.next_cycle = now,
            Err(f) => self.record_fault(f),
        }
    }

    pub fn stop(&mut self) {
        self.plc.stop();
        for st in &mut self.steppers {
            st.speed = 0;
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
        if !self.running() {
            return;
        }
        let now = self.now();
        let mut n = 0;
        while self.next_cycle <= now && n < 200 {
            self.fast_inputs();
            let t = Instant::now();
            let r = self.plc.cycle(self.next_cycle);
            self.cycle_us = t.elapsed().as_secs_f64() * 1e6;
            if let Err(f) = r {
                self.record_fault(f);
                self.stop();
                return;
            }
            self.fast_outputs(self.period_ms as f64 / 1000.0);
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

/// The simulator panel.
pub fn panel(ui: &mut egui::Ui, sim: &mut Sim, project: &Project) -> Option<SimAction> {
    let pal = palette(ui);
    let mut action = None;
    ui.horizontal(|ui| {
        ui.heading("Simulation");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("✕").on_hover_text("Close the simulation").clicked() {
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
