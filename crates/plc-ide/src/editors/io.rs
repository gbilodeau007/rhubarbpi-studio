//! Device configuration: map the board's GPIOs to process-image addresses.

use super::EditCtx;
use crate::style::palette;
use crate::widgets::{diag_list, editor_header};
use egui::{RichText, TextEdit};
use plc_core::io::{Device, Family, IoChannel, IoMode, Pull};
use plc_core::{Project, Tag};

#[derive(Clone, Copy, PartialEq)]
enum ModeChoice {
    Unused,
    In,
    Out,
    Analog,
    Pwm,
    Servo,
}

impl ModeChoice {
    fn of(m: Option<&IoMode>) -> Self {
        match m {
            None => ModeChoice::Unused,
            Some(IoMode::DigitalIn { .. }) => ModeChoice::In,
            Some(IoMode::DigitalOut) => ModeChoice::Out,
            Some(IoMode::AnalogIn) => ModeChoice::Analog,
            Some(IoMode::PwmOut { .. }) => ModeChoice::Pwm,
            Some(IoMode::ServoOut) => ModeChoice::Servo,
        }
    }

    fn mode(self) -> Option<IoMode> {
        match self {
            ModeChoice::Unused => None,
            ModeChoice::In => Some(IoMode::DigitalIn { pull: Pull::None, inverted: false }),
            ModeChoice::Out => Some(IoMode::DigitalOut),
            ModeChoice::Analog => Some(IoMode::AnalogIn),
            ModeChoice::Pwm => Some(IoMode::PwmOut { freq_hz: 1000 }),
            ModeChoice::Servo => Some(IoMode::ServoOut),
        }
    }

    fn label(self) -> &'static str {
        match self {
            ModeChoice::Unused => "—",
            ModeChoice::In => "Digital input",
            ModeChoice::Out => "Digital output",
            ModeChoice::Analog => "Analog input",
            ModeChoice::Pwm => "PWM output",
            ModeChoice::Servo => "Servo output",
        }
    }
}

pub fn show(ui: &mut egui::Ui, p: &mut Project, ctx: &mut EditCtx) {
    editor_header(ui, "Device configuration", "Assign GPIOs to the process image");
    ui.horizontal(|ui| {
        ui.label("Device:");
        let before = p.device;
        egui::ComboBox::from_id_salt("io_dev").selected_text(p.device.label()).show_ui(ui, |ui| {
            for d in Device::ALL {
                ui.selectable_value(&mut p.device, d, d.label());
            }
        });
        if p.device != before {
            ctx.discrete = true;
            ctx.status = Some(format!("Target changed to {}. Pins it lacks are flagged in the check results.", p.device.label()));
        }
        let note = match p.device.family() {
            Family::RaspberryPi => "Runs as a Linux process. No analog inputs; PWM on GPIO12/13/18/19.",
            Family::Pico => "Runs as firmware. ADC on GPIO26–28; PWM on every pin.",
        };
        ui.label(RichText::new(note).weak());
    });
    ui.label(
        RichText::new("Addresses are assigned in GPIO order: digital inputs %I0.0…, outputs %Q0.0…, analog inputs %IW64…, PWM outputs %QW64… (0–27648).")
            .weak()
            .small(),
    );
    diag_list(ui, ctx.diags);
    ui.separator();

    let pal = palette(ui);
    let mut changed = false;
    let mut add_tag: Option<(String, &'static str)> = None;
    let pins = p.device.pins();
    egui::ScrollArea::vertical().id_salt("io").auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("io_grid").striped(true).num_columns(8).spacing([8.0, 4.0]).show(ui, |ui| {
            for h in ["GPIO", "Pin", "Function", "Mode", "Options", "Address", "PLC tag", "Comment"] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for pin in &pins {
                let idx = p.io.iter().position(|c| c.gpio == pin.gpio);
                let cur = ModeChoice::of(idx.map(|i| &p.io[i].mode));
                ui.monospace(format!("GPIO{}", pin.gpio));
                ui.label(pin.header_pin.map_or("—".into(), |h| h.to_string()));
                ui.label(RichText::new(pin.note).color(pal.muted));

                let mut choice = cur;
                egui::ComboBox::from_id_salt(("io_mode", pin.gpio)).width(120.0).selected_text(cur.label()).show_ui(ui, |ui| {
                    for c in [ModeChoice::Unused, ModeChoice::In, ModeChoice::Out, ModeChoice::Analog, ModeChoice::Pwm, ModeChoice::Servo] {
                        let ok = c.mode().is_none_or(|m| m.supported_by(pin));
                        ui.add_enabled_ui(ok, |ui| ui.selectable_value(&mut choice, c, c.label()));
                    }
                });
                if choice != cur {
                    changed = true;
                    match (idx, choice.mode()) {
                        (Some(i), None) => {
                            p.io.remove(i);
                        }
                        (Some(i), Some(m)) => p.io[i].mode = m,
                        (None, Some(m)) => p.io.push(IoChannel::new(pin.gpio, m)),
                        (None, None) => {}
                    }
                }

                let idx = p.io.iter().position(|c| c.gpio == pin.gpio);
                match idx.map(|i| &mut p.io[i]) {
                    Some(ch) => {
                        ui.horizontal(|ui| match &mut ch.mode {
                            IoMode::DigitalIn { pull, inverted } => {
                                egui::ComboBox::from_id_salt(("pull", pin.gpio)).width(70.0).selected_text(format!("Pull: {pull:?}")).show_ui(ui, |ui| {
                                    for v in [Pull::None, Pull::Up, Pull::Down] {
                                        ui.selectable_value(pull, v, format!("{v:?}"));
                                    }
                                });
                                ui.checkbox(inverted, "Invert").on_hover_text("For active-low buttons: the input reads TRUE when the pin is low.");
                            }
                            IoMode::PwmOut { freq_hz } => {
                                ui.add(egui::DragValue::new(freq_hz).range(1..=100_000).suffix(" Hz"));
                            }
                            IoMode::ServoOut => {
                                ui.label(RichText::new("50 Hz, µs").weak()).on_hover_text(
                                    "Write the pulse width in µs (e.g. 1000..2000) to this word, or connect the Pulse output of a TPO_RCServo. 0 = no pulses.",
                                );
                            }
                            _ => {}
                        });
                        ui.monospace(&ch.address);
                        let addr = ch.address.clone();
                        let ty = if matches!(ch.mode, IoMode::AnalogIn | IoMode::PwmOut { .. } | IoMode::ServoOut) { "Int" } else { "Bool" };
                        match p.tags.iter_mut().find(|t| t.address.eq_ignore_ascii_case(&addr)) {
                            Some(t) => {
                                ui.add(TextEdit::singleline(&mut t.name).desired_width(130.0).min_size(egui::vec2(130.0, 0.0)));
                            }
                            None => {
                                if ui.small_button("➕ Tag").on_hover_text("Create a PLC tag for this address").clicked() {
                                    add_tag = Some((addr, ty));
                                }
                            }
                        }
                        ui.add(TextEdit::singleline(&mut ch.comment).desired_width(200.0).min_size(egui::vec2(200.0, 0.0)));
                    }
                    None => {
                        for _ in 0..4 {
                            ui.label("");
                        }
                    }
                }
                ui.end_row();
            }
        });
    });

    if changed {
        p.reassign_io();
        ctx.discrete = true;
    }
    if let Some((address, ty)) = add_tag {
        let gpio = p.io.iter().find(|c| c.address == address).map_or(0, |c| c.gpio);
        let base = format!("GPIO{gpio}");
        let name = std::iter::once(base.clone()).chain((1..).map(|i| format!("{base}_{i}"))).find(|n| p.tag(n).is_none()).unwrap();
        p.tags.push(Tag { name, data_type: ty.into(), address, ..Default::default() });
        ctx.discrete = true;
    }
}
