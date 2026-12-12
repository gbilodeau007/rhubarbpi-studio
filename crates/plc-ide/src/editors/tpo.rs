//! Configuration page of a technology object (TPO): what it is, how it is wired, its
//! settings (start values of its DB), and its live values when online.

use super::EditCtx;
use crate::app::Tab;
use crate::dialogs::Dialog;
use crate::style::{palette, Palette};
use crate::widgets::editor_header;
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, TextEdit, Vec2};
use plc_core::io::IoMode;
use plc_core::ladder::{BoxKind, LadElem};
use plc_core::tpo::{TpoParam, TpoType};
use plc_core::*;

pub fn show(ui: &mut egui::Ui, p: &mut Project, id: Id, t: TpoType, ctx: &mut EditCtx) {
    let pal = palette(ui);
    let Some(b) = p.block(id) else { return };
    let name = b.name.clone();
    let title = b.title();
    ui.horizontal(|ui| {
        editor_header(ui, &title, &format!("Technology object · {}", t.label()));
        if ui.small_button("Rename…").clicked() {
            ctx.dialog = Some(Dialog::rename(p, Tab::Block(id)));
        }
    });
    ui.horizontal(|ui| {
        super::tools::online_note(ui, ctx);
    });
    if let Some(e) = ctx.write_error {
        ui.label(RichText::new(format!("⛔ {e}")).color(pal.error));
    }
    ui.separator();
    egui::ScrollArea::vertical().id_salt(("tpo", id)).auto_shrink([false, false]).show(ui, |ui| {
        crate::widgets::diag_list(ui, ctx.diags);
        ui.horizontal_top(|ui| {
            diagram(ui, &pal, t, &name, ctx);
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_max_width(460.0);
                ui.label(t.description());
                ui.add_space(6.0);
                pins_table(ui, &pal, t, &name, ctx);
            });
        });
        ui.add_space(10.0);
        ui.heading("Configuration");
        ui.label(
            RichText::new("Start values of the object's DB: they apply at the next download. While online, Write sets a value in the running PLC now.")
                .weak()
                .small(),
        );
        ui.add_space(4.0);
        config_table(ui, &pal, p, id, t, &name, ctx);
        if t == TpoType::RcServo {
            ui.add_space(10.0);
            servo_outputs(ui, &pal, p, ctx);
        }
        ui.add_space(10.0);
        ui.heading("Use it in the program");
        ui.label(format!("Ladder: Box ▾ › Technology objects › {}, with \"{name}\" as the instance. Power flow drives {}; {} continues the rung.", t.fb_name(), t.power_input(), t.power_output()));
        ui.label("Structured text:");
        let mut example = t.st_example(&name);
        ui.add(TextEdit::multiline(&mut example).code_editor().desired_rows(2).desired_width(560.0).interactive(true));
        used_in(ui, &pal, p, &name, ctx);
    });
}

fn live(ctx: &EditCtx, operand: &str) -> Option<Result<String, String>> {
    ctx.live.map(|o| o.watch(operand))
}

fn live_text(ui: &mut egui::Ui, pal: &Palette, v: Option<Result<String, String>>) {
    match v {
        None => {
            ui.label("");
        }
        Some(Ok(v)) => {
            let color = match v.as_str() {
                "TRUE" => pal.live_on,
                "FALSE" => pal.muted,
                _ => pal.literal,
            };
            ui.label(RichText::new(v).monospace().color(color));
        }
        Some(Err(e)) => {
            ui.label(RichText::new("⚠").color(pal.warning)).on_hover_text(e);
        }
    }
}

const ROW: f32 = 36.0;

/// The object drawn as its call box, like on the sketch: inputs left, outputs right.
fn diagram(ui: &mut egui::Ui, pal: &Palette, t: TpoType, name: &str, ctx: &EditCtx) {
    let rows = t.inputs().len().max(t.outputs().len()) as f32;
    let size = Vec2::new(400.0, 60.0 + rows * ROW + 76.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let font = FontId::proportional(13.0);
    let mono = FontId::monospace(12.0);
    let body = Rect::from_min_max(rect.min + Vec2::new(100.0, 26.0), rect.max - Vec2::new(100.0, 6.0));
    painter.rect_filled(body, 4.0, pal.box_fill);
    painter.rect_stroke(body, 4.0, Stroke::new(1.5, pal.wire), egui::StrokeKind::Inside);
    painter.text(Pos2::new(body.center().x, rect.top() + 12.0), Align2::CENTER_CENTER, format!("\"{name}\""), mono.clone(), pal.global);
    painter.text(Pos2::new(body.center().x, body.top() + 14.0), Align2::CENTER_CENTER, t.fb_name(), font.clone(), pal.keyword);
    let value = |pin: &str| -> Option<(String, Color32)> {
        match live(ctx, &format!("\"{name}\".{pin}"))? {
            Ok(v) => {
                let c = match v.as_str() {
                    "TRUE" => pal.live_on,
                    "FALSE" => pal.muted,
                    _ => pal.literal,
                };
                Some((v, c))
            }
            Err(_) => None,
        }
    };
    for (i, pin) in t.inputs().iter().enumerate() {
        let y = body.top() + 42.0 + i as f32 * ROW;
        painter.line_segment([Pos2::new(rect.left() + 4.0, y), Pos2::new(body.left(), y)], Stroke::new(1.5, pal.wire));
        painter.text(Pos2::new(body.left() + 6.0, y), Align2::LEFT_CENTER, pin.name, mono.clone(), pal.text);
        painter.text(Pos2::new(body.left() - 6.0, y - 9.0), Align2::RIGHT_CENTER, pin.data_type, FontId::proportional(10.0), pal.muted);
        if let Some((v, c)) = value(pin.name) {
            painter.text(Pos2::new(body.left() - 6.0, y + 9.0), Align2::RIGHT_CENTER, v, mono.clone(), c);
        }
    }
    for (i, pin) in t.outputs().iter().enumerate() {
        let y = body.top() + 42.0 + i as f32 * ROW;
        painter.line_segment([Pos2::new(body.right(), y), Pos2::new(rect.right() - 4.0, y)], Stroke::new(1.5, pal.wire));
        painter.arrow(Pos2::new(rect.right() - 14.0, y), Vec2::new(10.0, 0.0), Stroke::new(1.5, pal.wire));
        painter.text(Pos2::new(body.right() - 6.0, y), Align2::RIGHT_CENTER, pin.name, mono.clone(), pal.text);
        painter.text(Pos2::new(body.right() + 6.0, y - 9.0), Align2::LEFT_CENTER, pin.data_type, FontId::proportional(10.0), pal.muted);
        if let Some((v, c)) = value(pin.name) {
            painter.text(Pos2::new(body.right() + 6.0, y + 9.0), Align2::LEFT_CENTER, v, mono.clone(), c);
        }
    }
    // A picture of what it does, in the free space at the bottom of the box.
    let pic = Rect::from_min_max(Pos2::new(body.left() + 20.0, body.bottom() - 62.0), Pos2::new(body.right() - 20.0, body.bottom() - 10.0));
    let stroke = Stroke::new(1.5, pal.literal);
    match t {
        TpoType::Rfg => {
            // Setpoint steps (dashed) and the ramped output, as on the sketch.
            let x = |f: f32| pic.left() + f * pic.width();
            let y = |f: f32| pic.bottom() - f * pic.height();
            let sp = [(0.0, 0.2), (0.1, 0.2), (0.1, 0.9), (0.45, 0.9), (0.45, 0.0), (0.7, 0.0), (0.7, 0.5), (1.0, 0.5)];
            for w in sp.windows(2) {
                painter.add(egui::Shape::dashed_line(&[Pos2::new(x(w[0].0), y(w[0].1)), Pos2::new(x(w[1].0), y(w[1].1))], Stroke::new(1.0, pal.muted), 4.0, 3.0));
            }
            let out = [(0.0, 0.2), (0.1, 0.2), (0.25, 0.9), (0.45, 0.9), (0.55, 0.0), (0.7, 0.0), (0.8, 0.5), (1.0, 0.5)];
            painter.add(egui::Shape::line(out.iter().map(|(a, b)| Pos2::new(x(*a), y(*b))).collect(), stroke));
        }
        TpoType::RcServo => {
            // A servo seen from above: the case, the output shaft and its horn.
            let case = Rect::from_center_size(pic.center(), Vec2::new(pic.width() * 0.55, pic.height() * 0.8));
            painter.rect_stroke(case, 3.0, stroke, egui::StrokeKind::Inside);
            let shaft = Pos2::new(case.left() + case.height() * 0.5, case.center().y);
            painter.circle_stroke(shaft, case.height() * 0.32, stroke);
            painter.line_segment([shaft, shaft + Vec2::angled(-0.6) * case.height() * 0.75], Stroke::new(3.0, pal.literal));
            painter.line_segment([Pos2::new(case.left() - 8.0, case.top() + 4.0), Pos2::new(case.left(), case.top() + 4.0)], stroke);
            painter.line_segment([Pos2::new(case.right(), case.top() + 4.0), Pos2::new(case.right() + 8.0, case.top() + 4.0)], stroke);
        }
    }
}

fn pins_table(ui: &mut egui::Ui, pal: &Palette, t: TpoType, name: &str, ctx: &EditCtx) {
    egui::Grid::new(("tpo_pins", name)).num_columns(4).striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
        for h in ["Parameter", "Type", "Online", "Meaning"] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for (dir, pins) in [("in", t.inputs()), ("out", t.outputs())] {
            for pin in pins {
                let marker = if dir == "in" { "▶" } else { "◀" };
                let mut text = RichText::new(format!("{marker} {}", pin.name)).monospace();
                if pin.name == t.power_input() || pin.name == t.power_output() {
                    text = text.strong();
                }
                ui.label(text).on_hover_text(if dir == "in" { "Input" } else { "Output" });
                ui.label(RichText::new(pin.data_type).color(pal.type_name));
                live_text(ui, pal, live(ctx, &format!("\"{name}\".{}", pin.name)));
                ui.label(RichText::new(pin.help).small());
                ui.end_row();
            }
        }
    });
}

fn start_value(p: &mut Project, id: Id) -> Option<&mut Vec<StartValue>> {
    match &mut p.block_mut(id)?.kind {
        BlockKind::Db(DataBlock::Instance { start, .. }) => Some(start),
        _ => None,
    }
}

fn config_table(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, t: TpoType, name: &str, ctx: &mut EditCtx) {
    let Some(start) = start_value(p, id) else { return };
    egui::Grid::new(("tpo_cfg", name)).num_columns(6).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
        for h in ["Parameter", "Start value", "Unit", "Online", "", "Meaning"] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for prm in t.params() {
            ui.label(RichText::new(prm.name).monospace());
            let current = start.iter().find(|s| s.name.eq_ignore_ascii_case(prm.name)).map(|s| s.value.clone());
            let mut text = current.clone().unwrap_or_default();
            let changed = edit_value(ui, prm, &mut text);
            if changed {
                set_start(start, prm, &text);
                ctx.discrete = !prm.options.is_empty();
            }
            ui.label(RichText::new(prm.unit).color(pal.muted));
            let operand = format!("\"{name}\".{}", prm.name);
            let online = live(ctx, &operand);
            let shown = online.clone().map(|v| v.map(|s| option_label(prm, &s).unwrap_or(s)));
            live_text(ui, pal, shown);
            let value = if text.trim().is_empty() { prm.default.to_string() } else { text.clone() };
            let differs = matches!(&online, Some(Ok(v)) if !same_number(v, &value));
            let btn = egui::Button::new(if differs { "✎ Write" } else { "Write" }).small();
            if ui
                .add_enabled(ctx.live.is_some(), btn)
                .on_hover_text(format!("Write {value} to the running PLC now"))
                .on_disabled_hover_text("Go online (simulation or device) to change values in the running PLC")
                .clicked()
            {
                ctx.writes.push((operand, value));
            }
            ui.label(RichText::new(prm.help).small());
            ui.end_row();
        }
    });
}

/// Edits a start value; an empty text means the default. Returns whether it changed.
fn edit_value(ui: &mut egui::Ui, prm: &TpoParam, text: &mut String) -> bool {
    if prm.options.is_empty() {
        let bad = !text.trim().is_empty() && text.trim().parse::<f64>().is_err();
        let mut edit = TextEdit::singleline(text).hint_text(prm.default).desired_width(90.0);
        if bad {
            edit = edit.text_color(palette(ui).error);
        }
        ui.add(edit).on_hover_text(format!("Default {}", prm.default)).changed()
    } else {
        let cur: usize = text.trim().parse().unwrap_or_else(|_| prm.default.parse().unwrap_or(0));
        let mut sel = cur;
        egui::ComboBox::from_id_salt(("opt", prm.name)).width(90.0).selected_text(prm.options.get(cur).copied().unwrap_or("?")).show_ui(ui, |ui| {
            for (i, o) in prm.options.iter().enumerate() {
                ui.selectable_value(&mut sel, i, *o);
            }
        });
        if sel != cur {
            *text = sel.to_string();
            true
        } else {
            false
        }
    }
}

fn set_start(start: &mut Vec<StartValue>, prm: &TpoParam, text: &str) {
    let text = text.trim();
    start.retain(|s| !s.name.eq_ignore_ascii_case(prm.name));
    // The default needs no start value.
    if !text.is_empty() && !same_number(text, prm.default) {
        start.push(StartValue { name: prm.name.to_string(), value: text.to_string() });
    }
}

fn same_number(a: &str, b: &str) -> bool {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => (x - y).abs() < 1e-6 * x.abs().max(1.0),
        _ => a.trim() == b.trim(),
    }
}

fn option_label(prm: &TpoParam, v: &str) -> Option<String> {
    let i: usize = v.trim().parse().ok()?;
    prm.options.get(i).map(|o| format!("{i} ({o})"))
}

fn servo_outputs(ui: &mut egui::Ui, pal: &Palette, p: &Project, ctx: &mut EditCtx) {
    ui.heading("Servo outputs");
    let outs: Vec<_> = p.io.iter().filter(|c| c.mode == IoMode::ServoOut).collect();
    if outs.is_empty() {
        ui.horizontal(|ui| {
            ui.label(RichText::new("⚠ No GPIO is set to Servo output yet. Set one in the device configuration, then connect Pulse to it.").color(pal.warning));
            if ui.button("🔌 Device configuration").clicked() {
                ctx.open = Some(Tab::Io);
            }
        });
        return;
    }
    ui.label("Connect Pulse to one of these (50 Hz, the pulse width in µs):");
    egui::Grid::new("servo_outs").num_columns(3).spacing([10.0, 2.0]).show(ui, |ui| {
        for c in outs {
            ui.label(RichText::new(format!("GPIO{}", c.gpio)).monospace());
            ui.label(RichText::new(&c.address).monospace());
            match p.tag_at(&c.address) {
                Some(t) => ui.label(RichText::new(format!("\"{}\"", t.name)).monospace().color(pal.global)),
                None => ui.label(RichText::new("no tag").weak()),
            };
            ui.end_row();
        }
    });
}

/// The blocks that use this object, with a button to open each.
fn used_in(ui: &mut egui::Ui, pal: &Palette, p: &Project, name: &str, ctx: &mut EditCtx) {
    let quoted = format!("\"{name}\"").to_ascii_lowercase();
    let mut users = Vec::new();
    for b in &p.blocks {
        let Some(code) = b.code() else { continue };
        let uses = match &code.body {
            Body::St(src) => src.to_ascii_lowercase().contains(&quoted),
            Body::Lad(networks) => {
                let mut found = false;
                for n in networks {
                    n.walk(&mut |_, e| {
                        if let LadElem::Box(fb) = e
                            && (matches!(fb.kind, BoxKind::Tpo(_)) || !fb.instance.is_empty())
                            && fb.instance.trim().eq_ignore_ascii_case(&quoted)
                        {
                            found = true;
                        }
                    });
                }
                found
            }
        };
        if uses {
            users.push((b.id, b.title()));
        }
    }
    ui.add_space(6.0);
    if users.is_empty() {
        ui.label(RichText::new("Not used in the program yet.").color(pal.muted));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Used in:");
        for (id, title) in users {
            if ui.link(title).clicked() {
                ctx.open = Some(Tab::Block(id));
            }
        }
    });
}
