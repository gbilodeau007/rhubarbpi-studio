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
        };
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
            let t = Instant::now();
            let r = self.plc.cycle(self.next_cycle);
            self.cycle_us = t.elapsed().as_secs_f64() * 1e6;
            if let Err(f) = r {
                self.record_fault(f);
                return;
            }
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
