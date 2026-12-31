//! Configuration page of a technology object (TPO): what it is, how it is wired, its
//! settings (start values of its DB), and its live values when online.

use super::EditCtx;
use crate::app::Tab;
use crate::dialogs::Dialog;
use crate::style::{palette, Palette};
use crate::widgets::editor_header;
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, TextEdit, Vec2};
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
        if !t.params().is_empty() {
            ui.heading("Configuration");
            ui.label(
                RichText::new("Start values of the object's DB: they apply at the next download. While online, Write sets a value in the running PLC now.")
                    .weak()
                    .small(),
            );
            ui.add_space(4.0);
            config_table(ui, &pal, p, id, t, &name, ctx);
        }
        if t == TpoType::WebServer {
            ui.add_space(10.0);
            web_page(ui, &pal, p, id, &name, ctx);
        }
        if t == TpoType::OpcUa {
            ui.add_space(10.0);
            opcua_page(ui, &pal, p, id, &name, ctx);
        }
        if t == TpoType::ModbusServer {
            ui.add_space(10.0);
            modbus_server_page(ui, &pal, p, id, &name, ctx);
        }
        if t == TpoType::ModbusClient {
            ui.add_space(10.0);
            modbus_client_page(ui, &pal, p, id, &name, ctx);
        }
        if matches!(t, TpoType::RtuMaster | TpoType::RtuSlave) {
            ui.add_space(10.0);
            rtu_page(ui, &pal, p, id, &name, t == TpoType::RtuMaster, ctx);
        }
        if t == TpoType::EtherNetIp {
            ui.add_space(10.0);
            enip_page(ui, &pal, p, id, &name, ctx);
        }
        if t == TpoType::Profinet {
            ui.add_space(10.0);
            pn_device_page(ui, &pal, p, id, ctx);
        }
        if t == TpoType::LogixClient {
            ui.add_space(10.0);
            logix_page(ui, &pal, p, id, &name, ctx);
        }
        if t == TpoType::Csv {
            csv_page(ui, &pal, p, id, ctx);
        }
        let wiring = if matches!(t, TpoType::NeoPixel | TpoType::Serial) {
            ui.add_space(10.0);
            linked_pin(ui, &pal, p, id, t, &name, ctx);
            Vec::new()
        } else if t.hardware().is_some() {
            ui.add_space(10.0);
            hardware(ui, &pal, p, t, &name, ctx)
        } else {
            Vec::new()
        };
        ui.add_space(10.0);
        ui.heading("Use it in the program");
        ui.label(format!("Ladder: Box ⏷ › Technology objects › {}, with \"{name}\" as the instance. Power flow drives {}; {} continues the rung.", t.fb_name(), t.power_input(), t.power_output()));
        ui.label("Structured text:");
        let mut example = rewire(&t.st_example(&name), &wiring);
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
        TpoType::Stepper => {
            // A speed profile: ramp up, run, ramp down, then the step pulses under it.
            let x = |f: f32| pic.left() + f * pic.width();
            let y = |f: f32| pic.top() + (1.0 - f) * pic.height() * 0.55;
            let prof = [(0.0, 0.0), (0.25, 1.0), (0.7, 1.0), (0.95, 0.0)];
            painter.add(egui::Shape::line(prof.iter().map(|(a, b)| Pos2::new(x(*a), y(*b))).collect(), stroke));
            let (lo, hi) = (pic.bottom(), pic.bottom() - pic.height() * 0.25);
            let mut pts = vec![Pos2::new(x(0.0), lo)];
            let mut f = 0.0f32;
            while f < 0.95 {
                // Pulses closer together where the speed is higher.
                let v = if f < 0.25 { f / 0.25 } else if f < 0.7 { 1.0 } else { (0.95 - f) / 0.25 };
                let gap = 0.035 / v.max(0.35);
                pts.extend([Pos2::new(x(f), lo), Pos2::new(x(f), hi), Pos2::new(x(f + 0.008), hi), Pos2::new(x(f + 0.008), lo)]);
                f += gap;
            }
            pts.push(Pos2::new(x(1.0), lo));
            painter.add(egui::Shape::line(pts, Stroke::new(1.0, pal.muted)));
        }
        TpoType::EncDial => {
            // A knob with detents and a pointer.
            let c = pic.center();
            let r = pic.height() * 0.42;
            painter.circle_stroke(c, r, stroke);
            for i in 0..20 {
                let a = i as f32 / 20.0 * std::f32::consts::TAU;
                painter.line_segment([c + Vec2::angled(a) * (r + 3.0), c + Vec2::angled(a) * (r + 7.0)], Stroke::new(1.0, pal.muted));
            }
            painter.line_segment([c, c + Vec2::angled(-2.2) * (r - 4.0)], Stroke::new(3.0, pal.literal));
            painter.text(c + Vec2::new(r + 30.0, 0.0), Align2::CENTER_CENTER, "± Step", FontId::proportional(11.0), pal.muted);
        }
        TpoType::EncPos => {
            // A slotted encoder disc and the A/B signals, a quarter period apart.
            let c = Pos2::new(pic.left() + pic.height() * 0.5, pic.center().y);
            let r = pic.height() * 0.45;
            painter.circle_stroke(c, r, stroke);
            for i in 0..12 {
                let a = i as f32 / 12.0 * std::f32::consts::TAU;
                painter.line_segment([c + Vec2::angled(a) * (r * 0.55), c + Vec2::angled(a) * (r * 0.9)], Stroke::new(2.0, pal.literal));
            }
            let x0 = c.x + r + 14.0;
            let w = pic.right() - x0;
            for (k, label) in ["A", "B"].iter().enumerate() {
                let base = pic.top() + 8.0 + k as f32 * pic.height() * 0.5;
                let (lo, hi) = (base + pic.height() * 0.3, base);
                let shift = k as f32 * 0.25;
                let mut pts = Vec::new();
                for i in 0..5 {
                    let f = |q: f32| x0 + ((i as f32 + q + shift) / 4.5).min(1.0) * w;
                    pts.extend([Pos2::new(f(0.0), lo), Pos2::new(f(0.0), hi), Pos2::new(f(0.5), hi), Pos2::new(f(0.5), lo)]);
                }
                painter.add(egui::Shape::line(pts, Stroke::new(1.0, pal.muted)));
                painter.text(Pos2::new(x0 - 6.0, (lo + hi) / 2.0), Align2::RIGHT_CENTER, *label, FontId::proportional(10.0), pal.muted);
            }
        }
        TpoType::Serial => {
            // A telegram: start, word count, data words, checksum, end; sent and received.
            let cells = [("STX", 0.9), ("N", 0.6), ("W1", 0.8), ("W2", 0.8), ("…", 0.7), ("Wn", 0.8), ("CS", 0.8), ("ETX", 0.9)];
            let total: f32 = cells.iter().map(|c| c.1).sum();
            let h = 18.0;
            let mut x = pic.left();
            let y = pic.top() + 6.0;
            for (label, w) in cells {
                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w / total * pic.width(), h));
                painter.rect_stroke(r, 2.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
                let color = if label.starts_with('W') || label == "…" { pal.literal } else { pal.muted };
                painter.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(10.0), color);
                x = r.right();
            }
            let ay = y + h + 16.0;
            painter.arrow(Pos2::new(pic.left(), ay), Vec2::new(pic.width() * 0.4, 0.0), stroke);
            painter.text(Pos2::new(pic.left(), ay + 9.0), Align2::LEFT_CENTER, "TX: SendDB", FontId::proportional(10.0), pal.muted);
            painter.arrow(Pos2::new(pic.right(), ay), Vec2::new(-pic.width() * 0.4, 0.0), stroke);
            painter.text(Pos2::new(pic.right(), ay + 9.0), Align2::RIGHT_CENTER, "RX: RecvDB", FontId::proportional(10.0), pal.muted);
        }
        TpoType::WebServer => {
            // A browser window with a small table of values.
            let win = pic.shrink2(Vec2::new(pic.width() * 0.12, 0.0));
            painter.rect_stroke(win, 3.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
            let bar = Rect::from_min_max(win.min, Pos2::new(win.right(), win.top() + 11.0));
            painter.line_segment([bar.left_bottom(), bar.right_bottom()], Stroke::new(1.0, pal.muted));
            for i in 0..3 {
                painter.circle_filled(Pos2::new(bar.left() + 7.0 + i as f32 * 7.0, bar.center().y), 2.0, pal.muted);
            }
            painter.text(Pos2::new(bar.left() + 30.0, bar.center().y), Align2::LEFT_CENTER, "http://", FontId::proportional(8.0), pal.muted);
            let rows = [("Speed", "1450"), ("Running", "TRUE"), ("Level", "72.5")];
            for (i, (n, v)) in rows.iter().enumerate() {
                let y = bar.bottom() + 7.0 + i as f32 * 12.0;
                painter.text(Pos2::new(win.left() + 8.0, y), Align2::LEFT_CENTER, *n, FontId::proportional(9.0), pal.text);
                let c = if *v == "TRUE" { pal.live_on } else { pal.literal };
                painter.text(Pos2::new(win.right() - 8.0, y), Align2::RIGHT_CENTER, *v, FontId::monospace(9.0), c);
            }
        }
        TpoType::OpcUa => {
            // A PLC box linked to a SCADA screen and an HMI panel.
            let plc = Rect::from_center_size(Pos2::new(pic.left() + pic.width() * 0.18, pic.center().y), Vec2::new(pic.width() * 0.26, pic.height() * 0.7));
            painter.rect_stroke(plc, 3.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
            painter.text(plc.center(), Align2::CENTER_CENTER, "PLC", FontId::proportional(10.0), pal.text);
            let clients = [("SCADA", 0.25), ("HMI", 0.75)];
            for (name, f) in clients {
                let c = Rect::from_center_size(Pos2::new(pic.right() - pic.width() * 0.15, pic.top() + f * pic.height()), Vec2::new(pic.width() * 0.28, pic.height() * 0.38));
                painter.rect_stroke(c, 2.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
                painter.text(c.center(), Align2::CENTER_CENTER, name, FontId::proportional(9.0), pal.muted);
                painter.line_segment([plc.right_center(), c.left_center()], stroke);
            }
            painter.text(Pos2::new(pic.center().x, pic.bottom() + 4.0), Align2::CENTER_TOP, "opc.tcp://…:4840", FontId::proportional(8.0), pal.muted);
        }
        TpoType::EtherNetIp | TpoType::Profinet => {
            let (peer, how) = if t == TpoType::Profinet { ("IO CPU", "cyclic I/O · every update time") } else { ("AB CPU", "cyclic I/O · every RPI") };
            // The controller and the PLC, with data going both ways.
            let node = |x: f32, name: &str, color: Color32| {
                let r = Rect::from_center_size(Pos2::new(x, pic.center().y), Vec2::new(pic.width() * 0.3, pic.height() * 0.7));
                painter.rect_stroke(r, 3.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
                painter.text(r.center(), Align2::CENTER_CENTER, name, FontId::proportional(10.0), color);
                r
            };
            let plc = node(pic.left() + pic.width() * 0.16, "PLC", pal.text);
            let ab = node(pic.right() - pic.width() * 0.16, peer, pal.muted);
            for (dy, right, db) in [(-7.0, true, "SendDB"), (9.0, false, "RecvDB")] {
                let (l, r) = (Pos2::new(plc.right() + 3.0, plc.center().y + dy), Pos2::new(ab.left() - 3.0, plc.center().y + dy));
                let (from, to) = if right { (l, r) } else { (r, l) };
                painter.arrow(from, to - from, stroke);
                painter.text(Pos2::new((l.x + r.x) / 2.0, l.y - 6.0), Align2::CENTER_CENTER, db, FontId::proportional(8.0), pal.muted);
            }
            painter.text(Pos2::new(pic.center().x, pic.bottom()), Align2::CENTER_CENTER, how, FontId::proportional(8.0), pal.muted);
        }
        TpoType::ModbusServer | TpoType::ModbusClient | TpoType::LogixClient | TpoType::RtuMaster | TpoType::RtuSlave => {
            // The PLC and two devices on the network; the arrow shows who asks.
            let server = matches!(t, TpoType::ModbusServer | TpoType::RtuSlave);
            let rtu = matches!(t, TpoType::RtuMaster | TpoType::RtuSlave);
            let plc = Rect::from_center_size(Pos2::new(pic.left() + pic.width() * 0.18, pic.center().y), Vec2::new(pic.width() * 0.26, pic.height() * 0.7));
            painter.rect_stroke(plc, 3.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
            painter.text(plc.center(), Align2::CENTER_CENTER, "PLC", FontId::proportional(10.0), pal.text);
            let logix = t == TpoType::LogixClient;
            let others = if server && rtu { [("Master", 0.25), ("Slave 2", 0.75)] } else if server { [("SCADA", 0.25), ("HMI", 0.75)] } else if logix { [("AB CPU", 0.25), ("AB CPU", 0.75)] } else { [("Drive", 0.25), ("Meter", 0.75)] };
            for (i, (name, f)) in others.into_iter().enumerate() {
                // On a slave's line only the master asks.
                let asks = !(rtu && server && i == 1);
                let c = Rect::from_center_size(Pos2::new(pic.right() - pic.width() * 0.15, pic.top() + f * pic.height()), Vec2::new(pic.width() * 0.28, pic.height() * 0.38));
                painter.rect_stroke(c, 2.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
                painter.text(c.center(), Align2::CENTER_CENTER, name, FontId::proportional(9.0), pal.muted);
                let (from, to) = if server { (c.left_center(), plc.right_center()) } else { (plc.right_center(), c.left_center()) };
                if asks {
                    painter.line_segment([from, to], stroke);
                    let dir = (to - from).normalized() * 7.0;
                    painter.arrow(to - dir, dir, stroke);
                }
            }
            let note = if rtu { "one line · RS-485 or RS-232" } else if logix { "tags by name · port 44818" } else if server { "requests in · port 502" } else { "requests out · port 502" };
            painter.text(Pos2::new(pic.center().x, pic.bottom() + 4.0), Align2::CENTER_TOP, note, FontId::proportional(8.0), pal.muted);
        }
        TpoType::Csv => {
            // The PLC, and a sheet of rows both ways.
            let plc = Rect::from_center_size(Pos2::new(pic.left() + pic.width() * 0.18, pic.center().y), Vec2::new(pic.width() * 0.26, pic.height() * 0.7));
            painter.rect_stroke(plc, 3.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
            painter.text(plc.center(), Align2::CENTER_CENTER, "DB", FontId::proportional(10.0), pal.text);
            let sheet = Rect::from_center_size(Pos2::new(pic.right() - pic.width() * 0.2, pic.center().y), Vec2::new(pic.width() * 0.4, pic.height() * 0.9));
            painter.rect_stroke(sheet, 1.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
            for i in 1..4 {
                let y = sheet.top() + sheet.height() * i as f32 / 4.0;
                painter.line_segment([Pos2::new(sheet.left(), y), Pos2::new(sheet.right(), y)], Stroke::new(1.0, pal.muted));
            }
            for i in 1..3 {
                let x = sheet.left() + sheet.width() * i as f32 / 3.0;
                painter.line_segment([Pos2::new(x, sheet.top()), Pos2::new(x, sheet.bottom())], Stroke::new(1.0, pal.muted));
            }
            for (from, to, dy) in [(plc.right_center(), sheet.left_center(), -6.0), (sheet.left_center(), plc.right_center(), 6.0)] {
                let (from, to) = (from + Vec2::new(0.0, dy), to + Vec2::new(0.0, dy));
                painter.line_segment([from, to], stroke);
                let dir = (to - from).normalized() * 7.0;
                painter.arrow(to - dir, dir, stroke);
            }
        }
        TpoType::NeoPixel => {
            // A strip of LEDs in rainbow colours, with the data line in.
            let n = 8;
            let pitch = pic.width() / n as f32;
            let strip = Rect::from_center_size(pic.center(), Vec2::new(pic.width(), pitch * 1.1));
            painter.rect_stroke(strip, 3.0, Stroke::new(1.0, pal.muted), egui::StrokeKind::Inside);
            for i in 0..n {
                let c = Pos2::new(strip.left() + pitch * (i as f32 + 0.5), strip.center().y);
                let [r, g, b] = hue_rgb(i as f32 / n as f32);
                painter.circle_filled(c, pitch * 0.32, Color32::from_rgb(r, g, b));
            }
            painter.text(Pos2::new(strip.left(), strip.bottom() + 8.0), Align2::LEFT_CENTER, "DIN ▶", FontId::proportional(10.0), pal.muted);
        }
    }
}

/// A saturated colour for a hue of 0..1.
pub fn hue_rgb(h: f32) -> [u8; 3] {
    let c = egui::ecolor::Hsva::new(h, 1.0, 1.0, 1.0).to_srgb();
    [c[0], c[1], c[2]]
}

/// The web server's page: the tags it shows, and the Wi-Fi a Pico W joins.
fn web_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, name: &str, ctx: &mut EditCtx) {
    use plc_core::project::WebPage;
    let device = p.device;
    let choices = super::tools::trendable_operands(p);
    let port = p.block(id).and_then(|b| Project::start_value(b, "Port")).unwrap_or_else(|| "80".into());
    let host = p.connection.host.trim().to_string();
    let Some(BlockKind::Db(DataBlock::Instance { web, .. })) = p.block_mut(id).map(|b| &mut b.kind) else { return };
    let page = web.get_or_insert_with(WebPage::default);
    let url = |host: &str| if port.trim() == "80" { format!("http://{host}/") } else { format!("http://{host}:{}/", port.trim()) };

    ui.heading("Network");
    if device.has_wifi_chip() {
        ui.label("The Pico W joins this Wi-Fi network (2.4 GHz, WPA2 or open) when the program is downloaded. Once on the network it also gets the date and time (NTP) for the \"_TOD\" and \"_Date\" system tags.");
        egui::Grid::new(("web_wifi", name)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
            ui.label("Network (SSID)");
            ui.add(TextEdit::singleline(&mut page.ssid).desired_width(220.0).hint_text("e.g. Workshop"));
            ui.end_row();
            ui.label("Password");
            ui.add(TextEdit::singleline(&mut page.password).password(true).desired_width(220.0).hint_text("empty for an open network"));
            ui.end_row();
            ui.label("IP address");
            ui.horizontal(|ui| {
                let mut fixed = page.fixed_ip.is_some();
                let before = fixed;
                ui.radio_value(&mut fixed, false, "Automatic (DHCP)");
                ui.radio_value(&mut fixed, true, "Fixed");
                if fixed != before {
                    page.fixed_ip = fixed.then(|| plc_core::project::FixedIp { netmask: "255.255.255.0".into(), ..Default::default() });
                    ctx.discrete = true;
                }
            });
            ui.end_row();
            if let Some(f) = &mut page.fixed_ip {
                for (label, text, hint) in [
                    ("Address", &mut f.address, "e.g. 192.168.1.50"),
                    ("Subnet mask", &mut f.netmask, "255.255.255.0 or 24"),
                    ("Gateway", &mut f.gateway, "e.g. 192.168.1.1"),
                    ("DNS server", &mut f.dns, "empty: the gateway"),
                ] {
                    ui.label(label);
                    ui.add(TextEdit::singleline(text).desired_width(220.0).hint_text(hint));
                    ui.end_row();
                }
            }
        });
        if let Some(Err(e)) = page.fixed_ip.as_ref().map(|f| f.parse()) {
            ui.label(RichText::new(format!("⚠ {e}")).color(pal.warning));
        }
        ui.label(RichText::new("The password is saved in the project file and stored on the Pico with the program.").weak().small());
    } else if device.has_network() {
        ui.label(format!(
            "The Raspberry Pi serves the page on its own network connection (Ethernet or Wi-Fi, with a fixed address or DHCP, as set up in Raspberry Pi OS: Preferences ▸ Control Centre ▸ Network, or nmtui): {}",
            url(if host.is_empty() { "<pi-address>" } else { &host })
        ));
    } else {
        ui.label(RichText::new(format!("⚠ The {} has no network. Pick a Pico W, Pico 2 W or a Raspberry Pi in the device configuration.", device.label())).color(pal.warning));
    }
    if let Some(live) = ctx.live {
        let addr = live.watch(&format!("\"{name}\".Address")).ok().and_then(|v| {
            let v = v.trim().replace('_', "");
            match v.strip_prefix("16#") {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => v.parse().ok(),
            }
        });
        ui.horizontal(|ui| {
            if live.source() == "simulation" {
                ui.label(RichText::new("In the simulation, the page is served on this computer: see the link in the simulation panel.").weak());
            } else if let Some(a) = addr.filter(|a| *a != 0) {
                let ip = std::net::Ipv4Addr::from(a).to_string();
                ui.label("The page is at");
                ui.hyperlink_to(url(&ip), url(&ip));
            } else {
                ui.label(RichText::new("Not on the network yet (Address is 0), or the program doesn't call the object.").weak());
            }
        });
    }

    ui.add_space(8.0);
    ui.heading("Tags on the page");
    ui.label("Values are refreshed every second. Writable tags get a field (or TRUE/FALSE buttons) on the page; changes are taken between two cycles, only in RUN.");
    tag_grid(ui, pal, &mut page.tags, ("web_tags", name), &choices, plc_core::validate::MAX_WEB_TAGS, "Name on the page", "the page", ctx);
    ui.label(RichText::new("The page is plain HTTP, without login: anyone on the network can see it. Set PinCode to protect changes.").weak().small());
}

/// The tags of a web page or OPC UA server: operand, name, writable, live value.
#[allow(clippy::too_many_arguments)]
fn tag_grid(
    ui: &mut egui::Ui,
    pal: &Palette,
    tags: &mut Vec<plc_core::project::WebTag>,
    salt: (&str, &str),
    choices: &[(String, String, String)],
    max: usize,
    name_header: &str,
    place: &str,
    ctx: &mut EditCtx,
) {
    use plc_core::project::WebTag;
    let mut remove = None;
    let mut picked = false;
    egui::Grid::new(salt).num_columns(6).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
        for h in ["Operand", name_header, "Writable", "Online", "", ""] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for (i, t) in tags.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut t.operand).font(FontId::monospace(13.0)).hint_text("\"Tag\", \"DB\".x").desired_width(200.0));
                if super::tools::pick_operand(ui, (salt.0, "operand", i), &mut t.operand, choices) {
                    picked = true;
                }
            });
            let shown = WebTag { label: String::new(), ..t.clone() }.shown_name();
            ui.add(TextEdit::singleline(&mut t.label).hint_text(shown).desired_width(140.0));
            if ui.checkbox(&mut t.writable, "").on_hover_text(format!("Can be changed from {place}")).changed() {
                picked = true;
            }
            let v = if t.operand.trim().is_empty() { None } else { ctx.live.map(|o| o.watch(t.operand.trim())) };
            live_text(ui, pal, v);
            ui.label(if t.writable { RichText::new("✎").color(pal.warning) } else { RichText::new("") }).on_hover_text(format!("Writable from {place}"));
            if ui.small_button("×").on_hover_text(format!("Remove from {place}")).clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        tags.remove(i);
        ctx.discrete = true;
    }
    if picked {
        ctx.discrete = true;
    }
    let full = tags.len() >= max;
    if ui.add_enabled(!full, egui::Button::new("➕ Add tag")).clicked() {
        tags.push(WebTag::default());
        ctx.discrete = true;
    }
}

/// The OPC UA server's tags and login.
fn opcua_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, name: &str, ctx: &mut EditCtx) {
    use plc_core::project::OpcUaSettings;
    let device = p.device;
    let choices = super::tools::trendable_operands(p);
    let port = p.block(id).and_then(|b| Project::start_value(b, "Port")).unwrap_or_else(|| "4840".into());
    let host = p.connection.host.trim().to_string();
    let Some(BlockKind::Db(DataBlock::Instance { opcua, .. })) = p.block_mut(id).map(|b| &mut b.kind) else { return };
    let cfg = opcua.get_or_insert_with(OpcUaSettings::default);
    let url = |host: &str| format!("opc.tcp://{host}:{}/", port.trim());

    ui.heading("Network");
    if device.family() == plc_core::io::Family::RaspberryPi {
        ui.label(format!(
            "The Raspberry Pi serves the tags on its own network connection (Ethernet or Wi-Fi, as set up in Raspberry Pi OS). Clients connect to {}",
            url(if host.is_empty() { "<pi-address>" } else { &host })
        ));
    } else {
        ui.label(RichText::new(format!("⚠ The {} cannot run an OPC UA server. Pick a Raspberry Pi in the device configuration; it still runs in the simulator.", device.label())).color(pal.warning));
    }
    if let Some(live) = ctx.live {
        let addr = live.watch(&format!("\"{name}\".Address")).ok().and_then(|v| {
            let v = v.trim().replace('_', "");
            match v.strip_prefix("16#") {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => v.parse().ok(),
            }
        });
        ui.horizontal(|ui| {
            if live.source() == "simulation" {
                ui.label(RichText::new("In the simulation, the server runs on this computer: see its address in the simulation panel.").weak());
            } else if let Some(a) = addr.filter(|a| *a != 0) {
                let mut u = url(&std::net::Ipv4Addr::from(a).to_string());
                ui.label("Clients connect to");
                ui.add(TextEdit::singleline(&mut u).desired_width(220.0));
            } else {
                ui.label(RichText::new("Not listening yet (Address is 0), or the program doesn't call the object.").weak());
            }
        });
    }

    ui.add_space(8.0);
    ui.heading("Login");
    egui::Grid::new(("opcua_login", name)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
        ui.label("User name");
        ui.add(TextEdit::singleline(&mut cfg.user).desired_width(220.0).hint_text("empty: anonymous access"));
        ui.end_row();
        ui.label("Password");
        ui.add(TextEdit::singleline(&mut cfg.password).password(true).desired_width(220.0));
        ui.end_row();
    });
    ui.label(
        RichText::new("The password is saved in the project file and stored on the device with the program. Set Security to 1 so that it never crosses the network in clear.")
            .weak()
            .small(),
    );

    ui.add_space(8.0);
    ui.heading("Tags");
    ui.label("Each tag is an OPC UA variable ns=2;s=Tags.<name>, in the folder Objects ▸ <project> ▸ Tags. Values follow the PLC every 50 ms; writable tags can be changed by clients while the PLC is in RUN and Enable is TRUE, and are taken between two cycles.");
    tag_grid(ui, pal, &mut cfg.tags, ("opcua_tags", name), &choices, plc_core::validate::MAX_OPCUA_TAGS, "OPC UA name", "OPC UA clients", ctx);
}

/// The live IPv4 address output of an object, if it has one.
fn live_address(ctx: &EditCtx, name: &str) -> Option<u32> {
    let v = ctx.live?.watch(&format!("\"{name}\".Address")).ok()?;
    let v = v.trim().replace('_', "");
    match v.strip_prefix("16#") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => v.parse().ok(),
    }
    .filter(|a| *a != 0)
}

/// What the Modbus server's addresses are in the PLC.
fn modbus_server_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, name: &str, ctx: &mut EditCtx) {
    let device = p.device;
    let b = p.block(id);
    let port = b.and_then(|b| Project::start_value(b, "Port")).unwrap_or_else(|| "502".into());
    let host = p.connection.host.trim().to_string();
    ui.heading("Network");
    if device.family() == plc_core::io::Family::RaspberryPi {
        let at = if host.is_empty() { "<pi-address>".to_string() } else { host };
        ui.label(format!("The Raspberry Pi answers on its own network connection. Clients connect to {at}, port {}; any unit identifier is answered.", port.trim()));
    } else {
        ui.label(RichText::new(format!("⚠ The {} cannot run a Modbus server. Pick a Raspberry Pi in the device configuration; it still runs in the simulator.", device.label())).color(pal.warning));
    }
    if let Some(live) = ctx.live {
        if live.source() == "simulation" {
            ui.label(RichText::new("In the simulation, the server runs on this computer: see its address in the simulation panel.").weak());
        } else if let Some(a) = live_address(ctx, name) {
            ui.label(format!("Listening at {}:{}", std::net::Ipv4Addr::from(a), port.trim()));
        } else {
            ui.label(RichText::new("Not listening yet (Address is 0), or the program doesn't call the object.").weak());
        }
    }
    ui.add_space(8.0);
    address_table(ui, pal, p, id, name, "clients get");
}

/// Where a Modbus server's or slave's tables are in the PLC.
fn address_table(ui: &mut egui::Ui, pal: &Palette, p: &Project, id: Id, name: &str, refused: &str) {
    let b = p.block(id);
    let hold_db: i64 = b.and_then(|b| Project::start_value(b, "HoldDB")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    let high_first = b.and_then(|b| Project::start_value(b, "WordOrder")).is_none_or(|v| v.trim() == "0");
    ui.heading("Addresses");
    let hold = match p.db_by_number(hold_db) {
        _ if hold_db == 0 => "%MW0, %MW2 … %MW2046".to_string(),
        Some(d) => format!("the words of DB{hold_db} \"{}\": register n is its bytes 2n and 2n+1", d.name),
        None => format!("DB{hold_db} (missing)"),
    };
    let rows = [
        ("Coils", "0 – 2047", "00001 – 02048", "%Q0.0 – %Q255.7", "read, write"),
        ("Discrete inputs", "0 – 2047", "10001 – 12048", "%I0.0 – %I255.7", "read"),
        ("Input registers", "0 – 127", "30001 – 30128", "%IW0, %IW2 … %IW254", "read"),
        ("Holding registers", "0 – …", "40001 – …", hold.as_str(), "read, write"),
    ];
    egui::Grid::new(("mb_map", name)).num_columns(5).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
        for h in ["Table", "Address", "Number", "PLC", "Access"] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for (table, addr, number, plc, access) in rows {
            ui.label(table);
            ui.label(RichText::new(addr).monospace());
            ui.label(RichText::new(number).monospace().color(pal.muted));
            ui.label(RichText::new(plc).monospace());
            ui.label(access);
            ui.end_row();
        }
    });
    ui.label(
        RichText::new(format!(
            "Address: as sent in requests, from 0. Number: as many device manuals write it (holding register 40001 is address 0). Coil 8 is %Q1.0. {}",
            if high_first {
                "DInt, Real, DWord and Time values span two registers, high word first; LReal and LInt four."
            } else {
                "DInt, Real, DWord and Time values span two registers, low word first (WordOrder 1); LReal and LInt four."
            }
        ))
        .weak()
        .small(),
    );
    ui.label(
        RichText::new(format!("Writes are taken in RUN while Enable is TRUE, between two cycles; otherwise {refused} exception 6 (busy). Coils written from outside are outputs: the program may overwrite them in its next cycle."))
            .weak()
            .small(),
    );
}

/// What to enter in the controller for the EtherNet/IP adapter.
fn enip_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, name: &str, ctx: &mut EditCtx) {
    let device = p.device;
    ui.heading("In the controller");
    if device.family() != plc_core::io::Family::RaspberryPi {
        ui.label(RichText::new(format!("⚠ The {} cannot be an EtherNet/IP adapter. Pick a Raspberry Pi in the device configuration; it still runs in the simulator.", device.label())).color(pal.warning));
    }
    let width = ui.available_width().min(680.0);
    ui.scope(|ui| {
        ui.set_max_width(width);
        ui.label("In Studio 5000, add an ETHERNET-MODULE (Generic Ethernet Module) under the Ethernet port, with these settings:");
    });
    let shown = egui::Id::unique(("enip_sizes", id));
    let setting = |n: &str| p.block(id).and_then(|b| Project::start_value(b, n)).unwrap_or_default();
    let now = [setting("SendDB"), setting("RecvDB")];
    // The sizes last looked up, and the DBs they are of.
    type Sizes = ([String; 2], Result<(u32, u32), String>);
    if ui.button("Show sizes").on_hover_text("Compiles the program to find the sizes of SendDB and RecvDB").clicked() {
        let r = plc_compiler::compile(p)
            .map_err(|e| e.first().map_or("the program has errors".to_string(), |e| e.message.clone()))
            .and_then(|c| plc_compiler::enip_adapter(p, &c))
            .map(|a| a.map_or((0, 0), |a| (a.send.1, a.recv.1)));
        ui.data_mut(|d| d.insert_temp::<Sizes>(shown, (now.clone(), r)));
    }
    let sizes = ui.data(|d| d.get_temp::<Sizes>(shown)).filter(|s| s.0 == now).map(|s| s.1);
    if let Some(Err(e)) = &sizes {
        ui.label(RichText::new(format!("⛔ {e}")).color(pal.error));
    }
    let size = |pick: fn((u32, u32)) -> u32| match &sizes {
        Some(Ok(s)) => {
            let bytes = pick(*s);
            format!("{} DINT  ({bytes} bytes in the DB)", plc_vm::enip::assembly_size(bytes) / 4)
        }
        _ => "–".to_string(),
    };
    let host = p.connection.host.trim();
    let rows = [
        ("Comm Format", "Data - DINT".to_string()),
        ("IP Address", if host.is_empty() { "<pi-address>".to_string() } else { host.to_string() }),
        ("Input", format!("instance {}, size {}", setting("SendInst"), size(|s| s.0))),
        ("Output", format!("instance {}, size {}", setting("RecvInst"), size(|s| s.1))),
        ("Configuration", "instance 1, size 0".to_string()),
        ("RPI", "2 ms or more; 10 ms suits most programs".to_string()),
    ];
    egui::Grid::new(("enip_module", name)).num_columns(2).striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
        for (what, value) in rows {
            ui.label(what);
            ui.label(RichText::new(value).monospace());
            ui.end_row();
        }
    });
    ui.scope(|ui| {
        ui.set_max_width(width);
        for note in [
            "Input is what the controller reads: SendDB. Output is what it writes: RecvDB. The bytes are those of the DB as they lie there, so an Array of DInt here is the DINT array there; an Array of Real can be copied with COP. A size that isn't a whole number of DINTs is rounded up.",
            "There is no EDS file: the device has no vendor number of its own. Leave electronic keying off where it can be set.",
        ] {
            ui.label(RichText::new(note).weak().small());
        }
    });
    if ctx.live.is_some_and(|l| l.source() == "simulation") {
        ui.label(RichText::new("In the simulation, only a scanner on this computer can connect, at 127.0.0.1.").weak());
    }
}

/// How the PROFINET device shows up on the network, and its GSD file.
fn pn_device_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, ctx: &mut EditCtx) {
    use plc_core::project::PnDeviceSettings;
    let device = p.device;
    let width = ui.available_width().min(680.0);
    let note = |ui: &mut egui::Ui, text: &str| {
        ui.scope(|ui| {
            ui.set_max_width(width);
            ui.label(RichText::new(text).weak().small());
        });
    };
    let Some(BlockKind::Db(DataBlock::Instance { pndev, .. })) = p.block_mut(id).map(|b| &mut b.kind) else { return };
    let cfg = pndev.get_or_insert_with(Box::<PnDeviceSettings>::default);
    ui.heading("On the network");
    if device.family() != plc_core::io::Family::RaspberryPi {
        ui.label(RichText::new(format!("⚠ The {} cannot be a PROFINET device. Pick a Raspberry Pi in the device configuration.", device.label())).color(pal.warning));
    }
    // What is typed for a number, while it isn't one.
    let number = |ui: &mut egui::Ui, what: &str, value: &mut Option<u16>| {
        let key = egui::Id::unique(("pn_id", id, what));
        let shown = value.map(|v| format!("0x{v:04X}")).unwrap_or_default();
        // Only while the value is still the one it was typed for (not after an undo, or in another project).
        let mut text = ui.data(|d| d.get_temp::<(String, Option<u16>)>(key)).filter(|(_, v)| v == value).map_or(shown, |(t, _)| t);
        ui.horizontal(|ui| {
            let r = ui.add(TextEdit::singleline(&mut text).font(FontId::monospace(13.0)).desired_width(90.0).hint_text("not set"));
            let parsed = crate::gsd_export::parse_id(&text);
            if r.changed() {
                *value = parsed.unwrap_or(None);
            }
            if r.has_focus() || parsed.is_err() {
                ui.data_mut(|d| d.insert_temp(key, (text.clone(), *value)));
            } else {
                ui.data_mut(|d| d.remove::<(String, Option<u16>)>(key));
            }
            match (parsed, *value) {
                (Err(()), _) => ui.label(RichText::new("⛔ a number from 1 to 65535, or 0x1 to 0xFFFF").color(pal.error)),
                (_, None) => ui.label(RichText::new("⚠ needed").color(pal.warning)),
                (_, Some(v)) => ui.label(RichText::new(format!("= {v}")).weak()),
            };
        });
    };
    egui::Grid::new(("pn_device", id)).num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
        ui.label("Name of station");
        ui.add(TextEdit::singleline(&mut cfg.station_name).font(FontId::monospace(13.0)).desired_width(200.0));
        ui.end_row();
        ui.label("Network interface");
        ui.add(TextEdit::singleline(&mut cfg.interface).font(FontId::monospace(13.0)).desired_width(90.0)).on_hover_text("The Raspberry Pi's Ethernet port the controller is on: eth0");
        ui.end_row();
        ui.label("Vendor ID");
        number(ui, "vendor", &mut cfg.vendor_id);
        ui.end_row();
        ui.label("Device ID");
        number(ui, "device", &mut cfg.device_id);
        ui.end_row();
        ui.label("Vendor name");
        ui.add(TextEdit::singleline(&mut cfg.vendor_name).desired_width(200.0).hint_text("your company, for the GSD file"));
        ui.end_row();
        ui.label("Product");
        ui.add(TextEdit::singleline(&mut cfg.product).desired_width(200.0));
        ui.end_row();
    });
    let ready = cfg.has_ids();
    if !ready {
        ui.scope(|ui| {
            ui.set_max_width(width);
            ui.label(RichText::new("⚠ Without a vendor ID and a device ID the device does not run, and there is no GSD file. PROFIBUS & PROFINET International (PI) gives each manufacturer its vendor ID, and the manufacturer numbers its devices. Never use another company's.").color(pal.warning));
        });
    }
    note(ui, "The name and the IP address are the PLC's own: enter this name and the Raspberry Pi's address in the controller's project. A controller that wants to give it others is refused, and LastError says so.");

    ui.add_space(8.0);
    ui.heading("In the controller");
    note(ui, "The GSD file tells the controller's engineering tool (TIA Portal and others) what data there is. Install it there, add the device to the PROFINET network and set the name and the address. Its two modules are in place from the start: slot 1 is SendDB (its inputs), slot 2 is RecvDB (its outputs). Keep the file name as it is: tools read the version and date from it.");
    if ui.add_enabled(ready, egui::Button::new("📤 Export GSD…")).on_disabled_hover_text("Set the vendor ID and the device ID first").clicked() {
        ctx.status = match crate::gsd_export::export(p) {
            Err(e) => Some(e),
            Ok((name, xml)) => rfd::FileDialog::new().add_filter("GSDML", &["xml"]).set_file_name(name).save_file().map(|path| match std::fs::write(&path, xml) {
                Ok(()) => format!("Exported {}", path.display()),
                Err(e) => format!("Cannot write {}: {e}", path.display()),
            }),
        };
    }
    note(ui, "Export and install it again when the variables of SendDB or RecvDB change. A controller with the old file is told that the modules differ, and exchanges no data in the changed one. Numbers go high byte first, as controllers have them; a Bool takes a whole byte.");
    if ctx.live.is_some_and(|l| l.source() == "simulation") {
        ui.label(RichText::new("The simulation has no PROFINET: the outputs of this object stay FALSE and 0.").weak());
    }
}

/// The Modbus client's server and jobs.
fn modbus_client_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, name: &str, ctx: &mut EditCtx) {
    let device = p.device;
    let choices = super::tools::trendable_operands(p);
    let port = p.block(id).and_then(|b| Project::start_value(b, "Port")).unwrap_or_else(|| "502".into());
    let Some(BlockKind::Db(DataBlock::Instance { modbus, .. })) = p.block_mut(id).map(|b| &mut b.kind) else { return };
    let cfg = modbus.get_or_insert_with(Default::default);

    ui.heading("Server");
    if device.family() != plc_core::io::Family::RaspberryPi {
        ui.label(RichText::new(format!("⚠ The {} cannot run a Modbus client. Pick a Raspberry Pi in the device configuration; it still runs in the simulator.", device.label())).color(pal.warning));
    }
    ui.horizontal(|ui| {
        ui.label("IP address or host name");
        ui.add(TextEdit::singleline(&mut cfg.host).desired_width(180.0).hint_text("192.168.1.20"));
        ui.label(RichText::new(format!("port {} (Port above)", port.trim())).weak());
    });
    if ctx.live.is_some_and(|l| l.source() == "simulation") {
        ui.label(RichText::new("In the simulation the client connects from this computer, so the server must be reachable from here.").weak());
    }

    ui.add_space(8.0);
    ui.heading("Jobs");
    ui.label("Each round runs the jobs one after the other, every Interval ms (or once per rising edge of Req with Interval 0). A round stops at a failed job: Error and Status say why. Reads land in the PLC between two cycles.");
    modbus_jobs(ui, pal, cfg, &choices, name, false, ctx);
}

/// The serial port of a Modbus RTU object, and a master's jobs or a slave's tables.
fn rtu_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, name: &str, master: bool, ctx: &mut EditCtx) {
    let device = p.device;
    let choices = if master { super::tools::trendable_operands(p) } else { Vec::new() };
    let Some(BlockKind::Db(DataBlock::Instance { modbus, .. })) = p.block_mut(id).map(|b| &mut b.kind) else { return };
    let cfg = modbus.get_or_insert_with(Default::default);
    ui.heading("Serial port");
    if device.family() != plc_core::io::Family::RaspberryPi {
        let what = if master { "master" } else { "slave" };
        ui.label(RichText::new(format!("⚠ The {} cannot run a Modbus RTU {what}. Pick a Raspberry Pi in the device configuration; it still runs in the simulator.", device.label())).color(pal.warning));
    }
    ui.horizontal(|ui| {
        ui.label("Port on the Raspberry Pi");
        ui.add(TextEdit::singleline(&mut cfg.port).font(FontId::monospace(13.0)).desired_width(320.0).hint_text("/dev/ttyUSB0"));
        ui.menu_button("⏷", |ui| {
            for (port, what) in [("/dev/ttyUSB0", "USB adapter (FTDI, CH340, CP210x…)"), ("/dev/ttyACM0", "USB adapter of another kind"), ("/dev/serial0", "GPIO14 (TX) and GPIO15 (RX)")] {
                if ui.button(format!("{port}   {what}")).clicked() {
                    cfg.port = port.into();
                    ctx.discrete = true;
                    ui.close();
                }
            }
        });
    });
    let notes = ui.available_width().min(680.0);
    ui.allocate_ui(Vec2::new(notes, 0.0), |ui| {
        ui.label(
            RichText::new("With two USB adapters, the names can swap at a restart: use the one under /dev/serial/by-id/ instead (list them on the Pi with ls /dev/serial/by-id). For the pins, turn on the serial port and turn off the login shell on it in raspi-config; they are 3.3 V, so they need a transceiver.")
                .weak()
                .small(),
        );
        ui.label(
            RichText::new("RS-485 needs an adapter that switches between sending and receiving by itself, as USB ones do, and that doesn't echo what it sends. There is no output for a DE/RE pin.")
                .weak()
                .small(),
        );
    });
    if ctx.live.is_some_and(|l| l.source() == "simulation") {
        ui.label(RichText::new("In the simulation, pick a serial port of this computer in the simulation panel.").weak());
    }
    ui.add_space(8.0);
    if master {
        ui.heading("Jobs");
        ui.label("Each round runs the jobs one after the other, every Interval ms (or once per rising edge of Req with Interval 0). When a job fails the others still run; FailedJob and Status tell of the first one. A slave that doesn't answer is not asked again until the next round.");
        modbus_jobs(ui, pal, cfg, &choices, name, true, ctx);
        ui.label(RichText::new("Slave 0 means all of them: a write that nobody answers, so it always counts as done.").weak().small());
    } else {
        address_table(ui, pal, p, id, name, "the master gets");
    }
}

/// The jobs of a Modbus client, or of an RTU master, whose jobs name their slave.
fn modbus_jobs(ui: &mut egui::Ui, pal: &Palette, cfg: &mut plc_core::project::ModbusClientSettings, choices: &[(String, String, String)], name: &str, rtu: bool, ctx: &mut EditCtx) {
    use plc_core::project::{ModbusFunction, ModbusJob};
    let other = if rtu { "slave" } else { "server" };
    let mut remove = None;
    let mut structural = false;
    egui::Grid::new(("mb_jobs", name)).num_columns(7 + rtu as usize).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
        if rtu {
            ui.label(RichText::new("Slave").weak());
        }
        for h in ["Function", "Address", "Count", "PLC operand", "Online", "", ""] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for (i, j) in cfg.jobs.iter_mut().enumerate() {
            if rtu {
                ui.add(egui::DragValue::new(&mut j.unit).range(0..=247)).on_hover_text("The slave's address (unit), 1 to 247; 0 writes to all of them");
            }
            let before = j.function;
            egui::ComboBox::from_id_salt(("mb_fn", name, i)).width(200.0).selected_text(j.function.label()).show_ui(ui, |ui| {
                for f in ModbusFunction::ALL {
                    ui.selectable_value(&mut j.function, f, f.label());
                }
            });
            if j.function != before {
                j.count = j.count.min(j.function.max_count());
                structural = true;
            }
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut j.address).range(0..=65535)).on_hover_text(format!("The first coil or register on the {other}, counted from 0"));
                ui.label(RichText::new(format!("{:05}", j.function.first_number() + j.address as u32)).monospace().color(pal.muted))
                    .on_hover_text("The same, numbered as in many device manuals");
            });
            ui.add(egui::DragValue::new(&mut j.count).range(1..=j.function.max_count()))
                .on_hover_text(if j.function.bits() { "Coils or inputs: one Bool each" } else { "Registers: 16 bits each; a DInt or Real takes 2" });
            ui.horizontal(|ui| {
                let hint = if j.function.bits() { "%M10.0, \"DB\".flags[0]" } else { "\"DB\".values, %MW100" };
                ui.add(TextEdit::singleline(&mut j.operand).font(FontId::monospace(13.0)).hint_text(hint).desired_width(200.0));
                if super::tools::pick_operand(ui, ("mb_operand", i), &mut j.operand, choices) {
                    structural = true;
                }
            });
            let v = if j.operand.trim().is_empty() { None } else { ctx.live.map(|o| o.watch(j.operand.trim())) };
            live_text(ui, pal, v);
            ui.label(RichText::new(format!("{} {other}", if j.function.writes() { "→" } else { "←" })).color(pal.muted));
            if ui.small_button("×").on_hover_text("Remove the job").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        cfg.jobs.remove(i);
        structural = true;
    }
    let full = cfg.jobs.len() >= plc_core::validate::MAX_MODBUS_JOBS;
    if ui.add_enabled(!full, egui::Button::new("➕ Add job")).clicked() {
        let unit = cfg.jobs.last().map_or(1, |j| j.unit);
        cfg.jobs.push(ModbusJob { unit, ..Default::default() });
        structural = true;
    }
    if structural {
        ctx.discrete = true;
    }
    ui.label(
        RichText::new("Coils and discrete inputs go to Bools: consecutive bits from an I, Q or M address, or consecutive Bools of a DB (an Array of Bool). Registers go to words: from the operand on, through the following members of its DB. DInt, Real and the like span two registers, ordered as WordOrder says.")
            .weak()
            .small(),
    );
}

/// The EtherNet/IP client's controller and jobs.
fn logix_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, name: &str, ctx: &mut EditCtx) {
    use plc_core::project::{LogixJob, LogixSettings, LogixType};
    let device = p.device;
    let choices = super::tools::trendable_operands(p);
    let start = |n: &str| p.block(id).and_then(|b| Project::start_value(b, n)).unwrap_or_default();
    let (port, slot) = (start("Port"), start("Slot"));
    let Some(BlockKind::Db(DataBlock::Instance { logix, .. })) = p.block_mut(id).map(|b| &mut b.kind) else { return };
    let cfg = logix.get_or_insert_with(LogixSettings::default);

    ui.heading("Controller");
    if device.family() != plc_core::io::Family::RaspberryPi {
        ui.label(RichText::new(format!("⚠ The {} cannot run an EtherNet/IP client. Pick a Raspberry Pi in the device configuration; it still runs in the simulator.", device.label())).color(pal.warning));
    }
    ui.horizontal(|ui| {
        ui.label("IP address or host name");
        ui.add(TextEdit::singleline(&mut cfg.host).desired_width(180.0).hint_text("192.168.1.10"));
        ui.label(RichText::new(format!("port {}, slot {} (Port and Slot above)", port.trim(), slot.trim())).weak());
    });
    ui.label(RichText::new("The address of the CPU's own Ethernet port, or of the Ethernet module in its rack.").weak().small());
    if ctx.live.is_some_and(|l| l.source() == "simulation") {
        ui.label(RichText::new("In the simulation the client connects from this computer, and really writes to the controller at that address.").color(pal.warning));
    }

    ui.add_space(8.0);
    ui.heading("Jobs");
    let notes = ui.available_width().min(680.0);
    ui.scope(|ui| {
        ui.set_max_width(notes);
        ui.label("Each round runs the jobs one after the other, every Interval ms (or once per rising edge of Req with Interval 0). A round stops at a failed job: FailedJob and Status say which and why. A write job writes in every round, so its tag should have no other writer.");
    });
    let failed = ctx.live.and_then(|o| o.watch(&format!("\"{name}\".FailedJob")).ok()).and_then(|v| v.parse::<usize>().ok());
    let mut remove = None;
    let mut structural = false;
    egui::Grid::new(("lx_jobs", name)).num_columns(8).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
        for h in ["", "Direction", "AB tag", "AB type", "Count", "PLC operand", "Online", ""] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for (i, j) in cfg.jobs.iter_mut().enumerate() {
            let number = RichText::new(format!("{}", i + 1));
            if failed == Some(i + 1) {
                ui.label(number.color(pal.warning)).on_hover_text("This job failed in the last round: see Status");
            } else {
                ui.label(number.weak());
            }
            let before = (j.write, j.data_type);
            egui::ComboBox::from_id_salt(("lx_dir", name, i)).width(80.0).selected_text(if j.write { "→ Write" } else { "← Read" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut j.write, false, "← Read").on_hover_text("From the AB controller to this PLC");
                ui.selectable_value(&mut j.write, true, "→ Write").on_hover_text("From this PLC to the AB controller");
            });
            ui.add_sized([160.0, 20.0], TextEdit::singleline(&mut j.tag).font(FontId::monospace(13.0)).hint_text("Line[2].Speed"))
                .on_hover_text("Speed · Line[2].Motor.Run · Program:MainProgram.Count · Table[0] (the first of Count values)");
            egui::ComboBox::from_id_salt(("lx_ty", name, i)).width(70.0).selected_text(j.data_type.label()).show_ui(ui, |ui| {
                for t in LogixType::ALL {
                    ui.selectable_value(&mut j.data_type, t, t.label()).on_hover_text(format!("To or from {}", t.local()));
                }
            });
            if (j.write, j.data_type) != before {
                j.count = j.count.min(j.data_type.max_count());
                structural = true;
            }
            ui.add(egui::DragValue::new(&mut j.count).range(1..=j.data_type.max_count())).on_hover_text("Values: more than 1 for an array");
            ui.horizontal(|ui| {
                let hint = if j.data_type == LogixType::Bool { "%M10.0, \"DB\".flags[0]" } else { "\"DB\".values[0], %MD100" };
                ui.add(TextEdit::singleline(&mut j.operand).font(FontId::monospace(13.0)).hint_text(hint).desired_width(150.0));
                if super::tools::pick_operand(ui, ("lx_operand", i), &mut j.operand, &choices) {
                    structural = true;
                }
            });
            // Of an array, its first value (from 0 or 1, as arrays usually are).
            let v = ctx.live.filter(|_| !j.operand.trim().is_empty()).map(|o| {
                let op = j.operand.trim();
                o.watch(op).or_else(|e| o.watch(&format!("{op}[0]")).or_else(|_| o.watch(&format!("{op}[1]"))).map_err(|_| e))
            });
            live_text(ui, pal, v);
            if ui.small_button("×").on_hover_text("Remove the job").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        cfg.jobs.remove(i);
        structural = true;
    }
    let full = cfg.jobs.len() >= plc_core::validate::MAX_LOGIX_JOBS;
    if ui.add_enabled(!full, egui::Button::new("➕ Add job")).clicked() {
        cfg.jobs.push(LogixJob::default());
        structural = true;
    }
    if structural {
        ctx.discrete = true;
    }
    ui.scope(|ui| {
        ui.set_max_width(notes);
        ui.label(
        RichText::new("The AB type must be the tag's own: BOOL goes to Bool, SINT to SInt, USInt, Byte or Char, INT to Int, UInt or Word, DINT to DInt, UDInt, DWord or Time, REAL to Real. An array goes to consecutive values: an array of a DB, or members of the same type. Whole structures, strings and single bits of an integer are not supported.")
            .weak()
            .small(),
        );
    });
}

/// What a CSV object's records can be (or, with `text`, the characters of its file name):
/// the global DBs and their members, as the operand lists are made.
fn csv_operands(p: &Project, text: bool) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for b in &p.blocks {
        let BlockKind::Db(db) = &b.kind else { continue };
        let (vars, ty) = match db {
            DataBlock::Global { vars } => (vars.as_slice(), "all of it, one row".to_string()),
            DataBlock::OfType { udt, .. } => (p.udt_by_name(udt).map_or(&[][..], |u| u.members.as_slice()), format!("\"{udt}\", one row")),
            DataBlock::Instance { .. } => continue,
        };
        if !text {
            out.push((b.name.clone(), format!("\"{}\"", b.name), ty));
        }
        for v in vars {
            let chars = matches!(v.data_type.parse(), Ok(types::DataType::Array { elem, .. }) if *elem == types::DataType::Elementary(types::Elementary::Char));
            if chars || !text {
                out.push((b.name.clone(), format!("\"{}\".{}", b.name, v.name), v.data_type.clone()));
            }
        }
    }
    out
}

/// The file of a CSV object, and the records that are its rows.
fn csv_page(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, ctx: &mut EditCtx) {
    use plc_core::project::{CsvSeparator, CsvSettings};
    let device = p.device;
    let (records, texts) = (csv_operands(p, false), csv_operands(p, true));
    let Some(BlockKind::Db(DataBlock::Instance { csv, .. })) = p.block_mut(id).map(|b| &mut b.kind) else { return };
    let cfg = csv.get_or_insert_with(Box::<CsvSettings>::default);
    let before = cfg.clone();
    let width = ui.available_width().min(680.0);
    let note = |ui: &mut egui::Ui, text: &str| {
        ui.scope(|ui| {
            ui.set_max_width(width);
            ui.label(RichText::new(text).weak().small());
        });
    };

    ui.heading("File");
    if device.family() != plc_core::io::Family::RaspberryPi {
        ui.label(RichText::new(format!("⚠ The {} cannot keep CSV files. Pick a Raspberry Pi in the device configuration; the object still runs in the simulator.", device.label())).color(pal.warning));
    }
    ui.horizontal(|ui| {
        ui.label("File name");
        ui.add(TextEdit::singleline(&mut cfg.file).font(FontId::monospace(13.0)).desired_width(240.0).hint_text("log_{date}.csv"));
    });
    note(ui, "The PLC fills in {date} (2026-01-31), {time} (235959), {no} (the FileNo input; {no:4} with leading zeros: 0007) and {name} (text of your program). A new name starts a new file: log_{date}.csv makes one a day. Letters, digits, _ - . and spaces; no folders. Dates and times are in the time zone of the project properties.");
    if cfg.file.contains("{name}") || !cfg.name_operand.is_empty() {
        ui.horizontal(|ui| {
            ui.label("{name} is the text in");
            ui.add(TextEdit::singleline(&mut cfg.name_operand).font(FontId::monospace(13.0)).desired_width(180.0).hint_text("\"DB\".batch"));
            ctx.discrete |= super::tools::pick_operand(ui, "csv_name", &mut cfg.name_operand, &texts);
            ui.label(RichText::new("an Array of Char").weak());
        });
    }
    ui.horizontal(|ui| {
        ui.label("Separator");
        egui::ComboBox::from_id_salt(("csv_sep", id)).selected_text(cfg.separator.label()).show_ui(ui, |ui| {
            for s in CsvSeparator::ALL {
                ui.selectable_value(&mut cfg.separator, s, s.label());
            }
        });
        ui.checkbox(&mut cfg.decimal_comma, "Decimal comma").on_hover_text("1,5 rather than 1.5, with a semicolon or a tab as the separator: what Excel expects where Windows is set to a decimal comma (French, German…).");
    });
    ui.checkbox(&mut cfg.header, "First row holds the column names").on_hover_text("Reading then finds each column by its name, in any order, and ignores other columns. Appending checks that the file has these columns.");
    ui.checkbox(&mut cfg.timestamp, "First column is the date and time of the request").on_hover_text("Local time, as the _Date and _TOD system tags. Empty if the device doesn't know the time. Not read back.");

    ui.add_space(8.0);
    ui.heading("Records");
    let shown = egui::Id::unique(("csv_columns", id));
    let mut check = false;
    ui.horizontal(|ui| {
        ui.label("Records");
        ui.add(TextEdit::singleline(&mut cfg.operand).font(FontId::monospace(13.0)).desired_width(220.0).hint_text("\"DB\".samples"));
        ctx.discrete |= super::tools::pick_operand(ui, "csv_operand", &mut cfg.operand, &records);
        check = ui.button("Show columns").on_hover_text("Compiles the program and lists the columns of the file").clicked();
    });
    note(ui, "A DB or a member of one. An array gives one row per element, anything else a single row. Each member of the data type is a column (inner ones as motor.speed or values[3]). An Array of Char is a text; a Date is 2026-01-31, a Time_Of_Day 23:59:59.999, a Time its ms, a Bool 0 or 1.");
    let operand = cfg.operand.clone();
    if *cfg != before {
        ctx.discrete |= (cfg.separator, cfg.decimal_comma, cfg.header, cfg.timestamp) != (before.separator, before.decimal_comma, before.header, before.timestamp);
        ui.data_mut(|d| d.remove::<Result<String, String>>(shown));
    }
    if check {
        let r = plc_compiler::compile(p)
            .map_err(|e| e.first().map_or(String::new(), |e| format!("{} {}", e.detail, e.message)))
            .and_then(|c| plc_compiler::csv_layout(&c, &operand))
            .map(|(rows, columns)| {
                let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
                format!("{rows} record{} of {} columns: {}", if rows == 1 { "" } else { "s" }, names.len(), names.join(" · "))
            });
        ui.data_mut(|d| d.insert_temp(shown, r));
    }
    match ui.data(|d| d.get_temp::<Result<String, String>>(shown)) {
        Some(Ok(s)) => {
            ui.label(RichText::new(s).monospace());
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("⛔ {e}")).color(pal.error));
        }
        None => {}
    }

    ui.add_space(8.0);
    ui.heading("Where the files are");
    note(ui, "On the Raspberry Pi, in the folder csv of the runtime's data: /var/lib/plc-runtime/csv when it runs as a service. Anyone who can log in to the Pi can copy them from there, for example with:");
    let host = p.connection.host.trim().to_string();
    let mut command = format!("scp \"pi@{}:/var/lib/plc-runtime/csv/*.csv\" .", if host.is_empty() { "raspberrypi.local" } else { &host });
    ui.add(TextEdit::singleline(&mut command).font(FontId::monospace(13.0)).desired_width(width));
    note(ui, "Putting a file there needs administrator rights (sudo). A file can have 10 MB, the folder 100 MB and 1000 files; the PLC deletes nothing by itself, so delete old files with Mode 5 or by hand.");
    if let Some(dir) = crate::sim_csv::folder() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("The simulator uses {}", dir.display())).weak().small());
            if ui.small_button("📂 Open folder").clicked()
                && let Err(e) = crate::sim_csv::open_folder(&dir)
            {
                ctx.status = Some(e);
            }
        });
    }
}

/// Picks the channel this object works on (its Pin start value): a NeoPixel string,
/// or a serial port.
fn linked_pin(ui: &mut egui::Ui, pal: &Palette, p: &mut Project, id: Id, t: TpoType, name: &str, ctx: &mut EditCtx) {
    use plc_core::io::{Family, IoMode};
    let serial = t == TpoType::Serial;
    ui.heading(if serial { "Serial ports" } else { "NeoPixel LEDs channels" });
    let chans: Vec<(u8, Option<u8>)> = p
        .io
        .iter()
        .filter_map(|c| match c.mode {
            IoMode::NeoPixel if !serial => Some((c.gpio, None)),
            IoMode::Serial { rx } if serial => Some((c.gpio, Some(rx))),
            _ => None,
        })
        .collect();
    let cur = p.block(id).and_then(Project::linked_pin).map_or(-1, |l| l.1);
    if chans.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(match (serial, p.device.family()) {
                    (false, Family::RaspberryPi) => "⚠ No GPIO is set to NeoPixel LEDs yet. On a Raspberry Pi it is GPIO10 (SPI0 MOSI); enable SPI with raspi-config.",
                    (false, Family::Pico) => "⚠ No GPIO is set to NeoPixel LEDs yet. Any pin works; up to 4 strings.",
                    (true, Family::RaspberryPi) => "⚠ No serial port yet. On a Raspberry Pi it is GPIO14 (TX) and GPIO15 (RX); enable the serial port with raspi-config and turn off its login shell.",
                    (true, Family::Pico) => "⚠ No serial port yet. Set GPIO0, 4, 8, 12, 16 or 20 to Serial port; RX is the next pin. Up to 2 ports (UART0 and UART1).",
                })
                .color(pal.warning),
            );
            if ui.button("🔌 Device configuration").clicked() {
                ctx.open = Some(Tab::Io);
            }
        });
        return;
    }
    ui.label(if serial {
        "The pins are 3.3 V TTL. For RS232, put a level converter such as a MAX3232 in between; connect TX to the other device's RX, RX to its TX, and the grounds."
    } else {
        "Connect the string's data input (DIN) to one of these. Power the LEDs from 5 V; tie the grounds together."
    });
    let mut pick = None;
    egui::Grid::new(("linked_chans", name)).num_columns(3).striped(true).spacing([10.0, 2.0]).show(ui, |ui| {
        for (g, rx) in &chans {
            let mine = cur == *g as i64;
            let what = match rx {
                Some(rx) => format!("TX GPIO{g}, RX GPIO{rx}"),
                None => format!("GPIO{g}"),
            };
            ui.label(RichText::new(format!("{what}{}", if mine { "  ✔ connected" } else { "" })).monospace());
            let users = if serial { p.serials_on(*g) } else { p.neopixels_on(*g) };
            let others: Vec<String> = users.iter().filter(|b| b.id != id).map(|b| format!("\"{}\"", b.name)).collect();
            if others.is_empty() {
                ui.label("");
            } else {
                ui.label(RichText::new(format!("used by {}", others.join(", "))).color(pal.warning));
            }
            if !mine && ui.small_button(if serial { "Use this port" } else { "Use this pin" }).clicked() {
                pick = Some(*g as i64);
            }
            ui.end_row();
        }
    });
    if let Some(g) = pick
        && let Some(start) = start_value(p, id)
    {
        start.retain(|s| !s.name.eq_ignore_ascii_case("Pin"));
        start.push(StartValue { name: "Pin".into(), value: g.to_string() });
        ctx.discrete = true;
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
    // Global DBs, for the send and receive DBs of a serial object.
    let dbs: Vec<(u16, String)> = p
        .blocks
        .iter()
        .filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.is_global()))
        .map(|b| (b.number, b.name.clone()))
        .collect();
    let Some(start) = start_value(p, id) else { return };
    egui::Grid::new(("tpo_cfg", name)).num_columns(6).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
        for h in ["Parameter", "Start value", "Unit", "Online", "", "Meaning"] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for prm in t.params() {
            // Picked under "NeoPixel LEDs channels" or "Serial ports".
            if matches!(t, TpoType::NeoPixel | TpoType::Serial) && prm.name == "Pin" {
                continue;
            }
            ui.label(RichText::new(prm.name).monospace());
            let current = start.iter().find(|s| s.name.eq_ignore_ascii_case(prm.name)).map(|s| s.value.clone());
            let mut text = current.clone().unwrap_or_default();
            let changed = if prm.unit == "DB" { pick_db(ui, prm, &mut text, &dbs) } else { edit_value(ui, prm, &mut text) };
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

/// Picks a global DB by number (0 = none). Returns whether it changed.
fn pick_db(ui: &mut egui::Ui, prm: &TpoParam, text: &mut String, dbs: &[(u16, String)]) -> bool {
    let cur: i64 = text.trim().parse().unwrap_or(0);
    let label = |n: i64| match dbs.iter().find(|d| d.0 as i64 == n) {
        _ if n == 0 => "none".to_string(),
        Some((n, name)) => format!("DB{n} \"{name}\""),
        None => format!("DB{n} (missing)"),
    };
    let mut sel = cur;
    egui::ComboBox::from_id_salt(("db", prm.name)).width(90.0).selected_text(label(cur)).show_ui(ui, |ui| {
        ui.selectable_value(&mut sel, 0, "none");
        for (n, _) in dbs {
            ui.selectable_value(&mut sel, *n as i64, label(*n as i64));
        }
    });
    if sel != cur {
        *text = sel.to_string();
        true
    } else {
        false
    }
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

/// The I/O channels the object can work with, and how to connect it to the first
/// one. Returns (pin, operand) pairs for that channel.
fn hardware(ui: &mut egui::Ui, pal: &Palette, p: &Project, t: TpoType, name: &str, ctx: &mut EditCtx) -> Vec<(&'static str, String)> {
    let Some((mode, pins)) = t.hardware() else { return Vec::new() };
    let kind = std::mem::discriminant(&mode);
    ui.heading(format!("{} channels", mode.label()));
    let mut chans: Vec<_> = p.io.iter().filter(|c| std::mem::discriminant(&c.mode) == kind).collect();
    // The channel the program already connects to this object comes first.
    let used = operands_of(p, name);
    let connected = |c: &plc_core::io::IoChannel| {
        c.addresses().iter().any(|(a, _, _)| {
            used.contains(&a.to_ascii_lowercase()) || p.tag_at(a).is_some_and(|t| used.contains(&format!("\"{}\"", t.name).to_ascii_lowercase()))
        })
    };
    chans.sort_by_key(|c| !connected(c));
    let first_connected = chans.first().is_some_and(|c| connected(c));
    if chans.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "⚠ No GPIO is set to {} yet. Set one in the device configuration, then connect {} to it.",
                    mode.label(),
                    pins.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")
                ))
                .color(pal.warning),
            );
            if ui.button("🔌 Device configuration").clicked() {
                ctx.open = Some(Tab::Io);
            }
        });
        return Vec::new();
    }
    ui.label(match t {
        TpoType::RcServo => "Connect Pulse to one of these (50 Hz, the pulse width in µs):",
        TpoType::Stepper => "Connect ActSteps, Target and Speed to one of these: the device makes the steps and stops exactly on Target.",
        _ => "Connect Count to one of these: the device counts 4 per line, up when A leads B.",
    });
    let mut wiring = Vec::new();
    egui::Grid::new(("hw_chans", t.fb_name())).num_columns(4).striped(true).spacing([10.0, 2.0]).show(ui, |ui| {
        for h in ["Channel", "Connect", "Address", "PLC tag"] {
            ui.label(RichText::new(h).weak());
        }
        ui.end_row();
        for (i, c) in chans.iter().enumerate() {
            let addrs = c.addresses();
            let mut gpios = match c.mode.second_pin() {
                Some((g, what)) => format!("GPIO{} + {what} GPIO{g}", c.gpio),
                None => format!("GPIO{}", c.gpio),
            };
            if i == 0 && first_connected {
                gpios.push_str("  ✔ connected");
            }
            for (n, (pin, role)) in pins.iter().enumerate() {
                ui.label(RichText::new(if n == 0 { gpios.clone() } else { String::new() }).monospace());
                let Some((addr, _, _)) = addrs.iter().find(|a| a.1 == *role) else {
                    ui.end_row();
                    continue;
                };
                let dir = if t.inputs().iter().any(|x| x.name == *pin) { "◀" } else { "▶" };
                ui.label(RichText::new(format!("{pin} {dir}")).monospace());
                ui.label(RichText::new(addr).monospace());
                match p.tag_at(addr) {
                    Some(tag) => {
                        ui.label(RichText::new(format!("\"{}\"", tag.name)).monospace().color(pal.global));
                        if i == 0 {
                            wiring.push((*pin, format!("\"{}\"", tag.name)));
                        }
                    }
                    None => {
                        ui.label(RichText::new("no tag").weak());
                        if i == 0 {
                            wiring.push((*pin, addr.clone()));
                        }
                    }
                }
                ui.end_row();
            }
        }
    });
    wiring
}

/// Operands (lowercase) on the calls of instance `name`: ladder box pins, and quoted
/// names and addresses in ST blocks that call it.
fn operands_of(p: &Project, name: &str) -> Vec<String> {
    let quoted = format!("\"{name}\"").to_ascii_lowercase();
    let mut out = Vec::new();
    for b in &p.blocks {
        let Some(code) = b.code() else { continue };
        match &code.body {
            Body::Lad(networks) => {
                for n in networks {
                    n.walk(&mut |_, e| {
                        if let LadElem::Box(fb) = e
                            && fb.instance.trim().eq_ignore_ascii_case(&quoted)
                        {
                            out.extend(fb.pins.iter().map(|p| p.operand.trim().to_ascii_lowercase()));
                        }
                    });
                }
            }
            Body::St(src) => {
                let low = src.to_ascii_lowercase();
                // Each statement calling the instance, up to its semicolon.
                let mut rest = low.as_str();
                while let Some(i) = rest.find(&quoted) {
                    let stmt = &rest[i..rest[i..].find(';').map_or(rest.len(), |e| i + e)];
                    out.extend(stmt.split(|c: char| c.is_whitespace() || c == ',' || c == '(' || c == ')').map(|w| w.to_string()));
                    rest = &rest[i + quoted.len()..];
                }
            }
        }
    }
    out
}

/// Puts the given operands on the pins of an example call.
fn rewire(call: &str, wiring: &[(&str, String)]) -> String {
    let mut out = call.to_string();
    for (pin, op) in wiring {
        for arrow in [":=", "=>"] {
            let key = format!("{pin} {arrow} ");
            if let Some(i) = out.find(&key) {
                let start = i + key.len();
                let end = out[start..].find([',', ')']).map_or(out.len(), |e| start + e);
                out.replace_range(start..end, op);
            }
        }
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;
    use plc_core::project::{ModbusFunction, ModbusJob};

    /// Every object's page draws without panicking, offline, on a Raspberry Pi and a Pico.
    #[test]
    fn every_page_draws() {
        for device in [plc_core::io::Device::RaspberryPi4, plc_core::io::Device::Pico] {
            for t in TpoType::ALL {
                let mut p = Project::new("t", device);
                p.add_block("Data", 1, BlockKind::Db(DataBlock::Global { vars: vec![plc_core::project::VarDecl::new("v", "Int")] }));
                let id = p.add_block("Obj", 2, BlockKind::Db(DataBlock::instance(t.fb_name())));
                if t == TpoType::ModbusClient
                    && let Some(BlockKind::Db(DataBlock::Instance { modbus: Some(m), .. })) = p.block_mut(id).map(|b| &mut b.kind)
                {
                    m.host = "192.168.1.20".into();
                    m.jobs.push(ModbusJob { unit: 1, function: ModbusFunction::ReadCoils, address: 3, count: 8, operand: "%M0.0".into() });
                    m.jobs.push(ModbusJob::default());
                }
                if t == TpoType::LogixClient
                    && let Some(BlockKind::Db(DataBlock::Instance { logix: Some(m), .. })) = p.block_mut(id).map(|b| &mut b.kind)
                {
                    m.jobs.push(plc_core::project::LogixJob::default());
                }
                let ctx = egui::Context::default();
                for _ in 0..2 {
                    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                        let mut ectx = EditCtx::new(&[]);
                        show(ui, &mut p, id, t, &mut ectx);
                        assert!(!ectx.discrete, "{t:?}: drawing changed nothing");
                    });
                    // No renderer here: the font textures are dropped unused.
                    out.textures_delta.clear();
                }
                if t == TpoType::ModbusClient {
                    assert_eq!(p.block(id).and_then(|b| match &b.kind {
                        BlockKind::Db(db) => db.modbus().map(|m| m.jobs.len()),
                        _ => None,
                    }), Some(2));
                }
            }
        }
    }
}
