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
    Encoder,
    Stepper,
    Leds,
    Serial,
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
            Some(IoMode::Encoder { .. }) => ModeChoice::Encoder,
            Some(IoMode::Stepper { .. }) => ModeChoice::Stepper,
            Some(IoMode::NeoPixel) => ModeChoice::Leds,
            Some(IoMode::Serial { .. }) => ModeChoice::Serial,
        }
    }

    const ALL: [ModeChoice; 10] = [
        ModeChoice::Unused,
        ModeChoice::In,
        ModeChoice::Out,
        ModeChoice::Analog,
        ModeChoice::Pwm,
        ModeChoice::Servo,
        ModeChoice::Encoder,
        ModeChoice::Stepper,
        ModeChoice::Leds,
        ModeChoice::Serial,
    ];

    /// The mode, with the second pin of two-pin modes left at 0 (see [`second_default`]).
    fn mode(self) -> Option<IoMode> {
        match self {
            ModeChoice::Unused => None,
            ModeChoice::In => Some(IoMode::DigitalIn { pull: Pull::None, inverted: false }),
            ModeChoice::Out => Some(IoMode::DigitalOut),
            ModeChoice::Analog => Some(IoMode::AnalogIn),
            ModeChoice::Pwm => Some(IoMode::PwmOut { freq_hz: 1000 }),
            ModeChoice::Servo => Some(IoMode::ServoOut),
            ModeChoice::Encoder => Some(IoMode::Encoder { b: 0 }),
            ModeChoice::Stepper => Some(IoMode::Stepper { dir: 0 }),
            ModeChoice::Leds => Some(IoMode::NeoPixel),
            ModeChoice::Serial => Some(IoMode::Serial { rx: 0 }),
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
            ModeChoice::Encoder => "Encoder (A/B)",
            ModeChoice::Stepper => "Stepper (STEP/DIR)",
            ModeChoice::Leds => "NeoPixel LEDs",
            ModeChoice::Serial => "Serial port (TX/RX)",
        }
    }
}

/// The digital mode the second pin of a two-pin mode works in.
fn second_mode(m: &IoMode) -> IoMode {
    match m {
        IoMode::Encoder { .. } => IoMode::DigitalIn { pull: Pull::Up, inverted: false },
        _ => IoMode::DigitalOut,
    }
}

/// Pins taken by a channel: first pins, and the second pins of two-pin channels.
fn taken(p: &Project) -> Vec<u8> {
    p.io.iter().flat_map(|c| std::iter::once(c.gpio).chain(c.mode.second_pin().map(|s| s.0))).collect()
}

/// Pins that can be the second pin of `mode` on `gpio`: free and able to do it.
fn second_choices(p: &Project, gpio: u8, mode: &IoMode, current: Option<u8>) -> Vec<u8> {
    let taken = taken(p);
    // A serial port's RX is fixed: the pin its UART has after TX.
    if let IoMode::Serial { .. } = mode {
        let rx = p.device.pin(gpio).and_then(|pin| pin.uart).map(|u| u.1);
        return rx.into_iter().filter(|r| Some(*r) == current || !taken.contains(r)).collect();
    }
    let digital = second_mode(mode);
    p.device
        .pins()
        .iter()
        .filter(|pin| pin.gpio != gpio && digital.supported_by(pin) && (Some(pin.gpio) == current || !taken.contains(&pin.gpio)))
        .map(|pin| pin.gpio)
        .collect()
}

/// The pin after `gpio` if it's free, else the first free one.
fn second_default(p: &Project, gpio: u8, mode: &IoMode) -> u8 {
    let c = second_choices(p, gpio, mode, None);
    c.iter().copied().find(|g| *g > gpio).or(c.first().copied()).unwrap_or(gpio.wrapping_add(1))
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
            Family::RaspberryPi => "Runs as a Linux process. No analog inputs; PWM on GPIO12/13/18/19; NeoPixels on GPIO10 (SPI0, enable SPI); serial port on GPIO14/15.",
            Family::Pico => "Runs as firmware. ADC on GPIO26–28; PWM on every pin; up to 4 NeoPixel strings; 2 serial ports (TX on GPIO0/12/16 or 4/8/20).",
        };
        ui.label(RichText::new(note).weak());
    });
    ui.label(
        RichText::new(
            "Addresses are assigned in GPIO order: digital inputs %I0.0…, outputs %Q0.0…, analog inputs %IW64…, PWM and servo outputs %QW64…, \
             encoders %ID128… (count) and steppers %QD128… (target, then speed; position at %ID of the same number).",
        )
            .weak()
            .small(),
    );
    diag_list(ui, ctx.diags);
    ui.separator();

    let pal = palette(ui);
    let mut changed = false;
    let mut add_tags: Vec<(String, &'static str, &'static str)> = Vec::new();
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

                // The second pin of an encoder or stepper is set on that channel's row.
                let owner = p.io.iter().find_map(|c| c.mode.second_pin().filter(|s| s.0 == pin.gpio && c.gpio != pin.gpio).map(|s| (c.gpio, s.1)));
                if let (Some((g, what)), None) = (owner, idx) {
                    ui.label(RichText::new(format!("{what} of GPIO{g}")).color(pal.muted)).on_hover_text("Change it on that pin's row");
                    for _ in 0..4 {
                        ui.label("");
                    }
                    ui.end_row();
                    continue;
                }

                let mut choice = cur;
                egui::ComboBox::from_id_salt(("io_mode", pin.gpio)).width(140.0).selected_text(cur.label()).show_ui(ui, |ui| {
                    for c in ModeChoice::ALL {
                        let ok = c.mode().is_none_or(|m| {
                            m.supported_by(pin) && (m.second_pin().is_none() || !second_choices(p, pin.gpio, &m, None).is_empty())
                        });
                        ui.add_enabled_ui(ok, |ui| ui.selectable_value(&mut choice, c, c.label()));
                    }
                });
                if choice != cur {
                    changed = true;
                    let mode = choice.mode().map(|mut m| {
                        let second = second_default(p, pin.gpio, &m);
                        if let Some(s) = m.second_pin_mut() {
                            *s = second;
                        }
                        if let IoMode::Serial { rx } = &mut m {
                            *rx = second;
                        }
                        m
                    });
                    match (idx, mode) {
                        (Some(i), None) => {
                            p.io.remove(i);
                        }
                        (Some(i), Some(m)) => p.io[i].mode = m,
                        (None, Some(m)) => p.io.push(IoChannel::new(pin.gpio, m)),
                        (None, None) => {}
                    }
                }

                let idx = p.io.iter().position(|c| c.gpio == pin.gpio);
                let choices = idx.and_then(|i| {
                    let m = p.io[i].mode;
                    m.second_pin().map(|s| second_choices(p, pin.gpio, &m, Some(s.0)))
                });
                let strip = p.neopixels_on(pin.gpio).first().map(|b| b.name.clone());
                let p_serial = p.serials_on(pin.gpio).first().map(|b| b.name.clone());
                match idx {
                    Some(i) => {
                        let ch = &mut p.io[i];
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
                            m @ (IoMode::Encoder { .. } | IoMode::Stepper { .. }) => {
                                let (role, help) = if matches!(m, IoMode::Encoder { .. }) {
                                    ("A here, B:", "A is this pin; pick the pin for B. Both get a pull-up. The count goes up when A leads B.")
                                } else {
                                    ("STEP here, DIR:", "STEP is this pin; pick the pin for DIR (high = forward).")
                                };
                                ui.label(RichText::new(role).weak()).on_hover_text(help);
                                if let Some(sp) = m.second_pin_mut() {
                                    let before = *sp;
                                    egui::ComboBox::from_id_salt(("second", pin.gpio)).width(80.0).selected_text(format!("GPIO{sp}")).show_ui(ui, |ui| {
                                        for g in choices.clone().unwrap_or_default() {
                                            ui.selectable_value(sp, g, format!("GPIO{g}"));
                                        }
                                    });
                                    if *sp != before {
                                        changed = true;
                                    }
                                }
                            }
                            IoMode::Serial { rx } => {
                                let uart = pin.uart.map_or(0, |u| u.0);
                                ui.label(RichText::new(format!("TX here, RX: GPIO{rx} (UART{uart})")).weak()).on_hover_text(
                                    "TTL levels (3.3 V): for RS232 put a level converter such as a MAX3232 between the pins and the cable. \
                                     Cross the lines: TX to the other device's RX, RX to its TX, and connect the grounds.",
                                );
                                match p_serial.as_ref() {
                                    Some(name) => ui.label(RichText::new(format!("used by \"{name}\"")).color(pal.live_on)),
                                    None => ui.label(RichText::new("no serial object yet").color(pal.warning)).on_hover_text(
                                        "Add a Serial communication object under Technology objects and pick this port on its page.",
                                    ),
                                };
                            }
                            IoMode::NeoPixel => match &strip {
                                Some(name) => {
                                    ui.label(RichText::new(format!("driven by \"{name}\"")).color(pal.live_on));
                                }
                                None => {
                                    ui.label(RichText::new("no NeoPixel object yet").color(pal.warning)).on_hover_text(
                                        "Add a NeoPixel LED string under Technology objects and pick this pin on its page.",
                                    );
                                }
                            },
                            _ => {}
                        });
                        let addrs = ch.addresses();
                        ui.vertical(|ui| {
                            for (a, role, _) in &addrs {
                                let text = if role.is_empty() { a.clone() } else { format!("{a} {role}") };
                                ui.add(egui::Label::new(RichText::new(text).monospace()).extend());
                            }
                        });
                        ui.vertical(|ui| {
                            for (a, role, ty) in &addrs {
                                match p.tags.iter_mut().find(|t| t.address.eq_ignore_ascii_case(a)) {
                                    Some(t) => {
                                        ui.add(TextEdit::singleline(&mut t.name).desired_width(130.0).min_size(egui::vec2(130.0, 0.0)));
                                    }
                                    None => {
                                        if ui.small_button("➕ Tag").on_hover_text(format!("Create a PLC tag for {a}")).clicked() {
                                            add_tags.push((a.clone(), ty, role));
                                        }
                                    }
                                }
                            }
                        });
                        let ch = &mut p.io[i];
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
    for (address, ty, role) in add_tags {
        let gpio = p.io.iter().find(|c| c.addresses().iter().any(|a| a.0 == address)).map_or(0, |c| c.gpio);
        let base = if role.is_empty() { format!("GPIO{gpio}") } else { format!("GPIO{gpio}_{role}") };
        let name = std::iter::once(base.clone()).chain((1..).map(|i| format!("{base}_{i}"))).find(|n| p.tag(n).is_none()).unwrap();
        p.tags.push(Tag { name, data_type: ty.into(), address, ..Default::default() });
        ctx.discrete = true;
    }
}
