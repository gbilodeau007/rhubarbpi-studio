//! Editor for one program block: properties, interface, and the code body.

use super::{EditCtx, EditorState};
use crate::app::Tab;
use crate::dialogs::Dialog;
use crate::widgets::{diag_list, editor_header, type_choices, VarTable};
use egui::{CollapsingHeader, RichText, TextEdit};
use plc_core::types::{DataType, Elementary};
use plc_core::*;

pub fn show(ui: &mut egui::Ui, p: &mut Project, id: Id, state: &mut EditorState, ctx: &mut EditCtx) {
    let Some(block) = p.block(id) else { return };
    if let BlockKind::Db(db) = &block.kind
        && let Some(t) = db.tpo()
    {
        super::tpo::show(ui, p, id, t, ctx);
        return;
    }
    let ty = block.block_type();
    let title = block.title();
    let subtitle = match &block.kind {
        BlockKind::Ob { event, code } => format!("{} OB · {}", event.label(), code.body.language().label()),
        BlockKind::Fc { code } => format!("Function · {}", code.body.language().label()),
        BlockKind::Fb { code } => format!("Function block · {}", code.body.language().label()),
        BlockKind::Db(DataBlock::Global { .. }) => "Global data block".into(),
        BlockKind::Db(DataBlock::OfType { udt, .. }) => format!("Global data block of data type \"{udt}\""),
        BlockKind::Db(DataBlock::Instance { fb, .. }) => format!("Instance data block of \"{fb}\""),
    };
    ui.horizontal(|ui| {
        editor_header(ui, &title, &subtitle);
        if ui.small_button("Rename…").clicked() {
            ctx.dialog = Some(Dialog::rename(p, Tab::Block(id)));
        }
    });
    properties(ui, p, id);

    if ty == BlockType::Db {
        data_block(ui, p, id, ctx);
        return;
    }

    let choices_fb = type_choices(p, true);
    let choices = type_choices(p, false);
    let mut choices_in = choices.clone();
    choices_in.push(Elementary::HwIo.name().to_string());
    egui::Panel::top(("iface_panel", id))
        .resizable(true)
        .default_size(200.0)
        .min_size(28.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt(("iface", id)).auto_shrink([false, true]).show(ui, |ui| {
                CollapsingHeader::new(RichText::new("Block interface").strong())
                    .id_salt(("iface_hdr", id))
                    .default_open(ty != BlockType::Ob)
                    .show(ui, |ui| {
                        let code = p.block_mut(id).unwrap().code_mut().unwrap();
                        for s in Section::ALL.into_iter().filter(|s| s.allowed_in(ty)) {
                            let vars = code.interface.section_mut(s);
                            let header = format!("{} ({})", s.label(), vars.len());
                            CollapsingHeader::new(header).id_salt(("sec", id, s.label())).default_open(!vars.is_empty()).show(ui, |ui| {
                                let table = VarTable {
                                    id: &format!("vt_{id}_{}", s.label()),
                                    show_retain: s == Section::Static,
                                    read_only: false,
                                    allow_fb: ty == BlockType::Fb && s == Section::Static,
                                };
                                let ch = match s {
                                    _ if table.allow_fb => &choices_fb,
                                    Section::Input => &choices_in,
                                    _ => &choices,
                                };
                                ctx.discrete |= table.show(ui, vars, ch);
                            });
                        }
                        if ty == BlockType::Fc {
                            ui.horizontal(|ui| {
                                ui.label("Return type:");
                                let rt = &mut code.interface.return_type;
                                let bad = !rt.trim().is_empty() && !rt.trim().eq_ignore_ascii_case("void") && rt.parse::<DataType>().is_err();
                                let edit = TextEdit::singleline(rt).desired_width(120.0).hint_text("Void");
                                ui.add(if bad { edit.text_color(crate::style::palette(ui).error) } else { edit });
                            });
                        }
                    });
            });
        });

    let lang = p.block(id).and_then(|b| b.code()).map(|c| c.body.language());
    match lang {
        Some(Language::St) => {
            let iface = p.block(id).unwrap().code().unwrap().interface.clone();
            let Body::St(src) = &mut p.block_mut(id).unwrap().code_mut().unwrap().body else { unreachable!() };
            // Each block's code is a text field of its own, or the next one opened would take
            // over the focus, the selection and the undo steps of this one.
            let online = ctx.online.map(|o| (o, id));
            let clicked = ui.push_id(("st", id), |ui| super::st::show(ui, src, &iface, ctx.diags, &mut state.st, online)).inner;
            if let Some(name) = clicked.and_then(|at| super::st::called_block(p, id, at)) {
                super::open_block(p, &name, ctx);
            }
        }
        Some(Language::Lad) => super::ladder::show(ui, p, id, &mut state.ladder, ctx),
        None => {}
    }
}

/// Number, comment, and OB event settings.
fn properties(ui: &mut egui::Ui, p: &mut Project, id: Id) {
    let b = p.block_mut(id).unwrap();
    CollapsingHeader::new("Properties").id_salt(("props", id)).default_open(false).show(ui, |ui| {
        egui::Grid::new(("props_grid", id)).num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Number:");
            ui.add(egui::DragValue::new(&mut b.number).range(1..=u16::MAX));
            ui.end_row();
            ui.label("Comment:");
            ui.add(TextEdit::multiline(&mut b.comment).desired_rows(2).desired_width(420.0));
            ui.end_row();
            if let BlockKind::Ob { event: ObEvent::CyclicInterrupt { interval_ms, phase_ms }, .. } = &mut b.kind {
                ui.label("Interval:");
                ui.add(egui::DragValue::new(interval_ms).range(1..=60_000).suffix(" ms"));
                ui.end_row();
                ui.label("Phase offset:");
                ui.add(egui::DragValue::new(phase_ms).range(0..=59_999).suffix(" ms"));
                ui.end_row();
            }
        });
    });
}

fn data_block(ui: &mut egui::Ui, p: &mut Project, id: Id, ctx: &mut EditCtx) {
    let choices = type_choices(p, false);
    let fbs: Vec<String> = p.blocks.iter().filter(|b| b.block_type() == BlockType::Fb).map(|b| b.name.clone()).collect();
    let fb_iface = match &p.block(id).unwrap().kind {
        BlockKind::Db(DataBlock::Instance { fb, .. }) => Some((fb.clone(), p.block_by_name(fb).and_then(|b| b.code()).map(|c| c.interface.clone()))),
        _ => None,
    };
    let udts: Vec<String> = p.udts.iter().map(|u| u.name.clone()).collect();
    let members: Vec<VarDecl> = match &p.block(id).unwrap().kind {
        BlockKind::Db(db) => p.global_vars(db).unwrap_or_default().to_vec(),
        _ => Vec::new(),
    };
    let type_tab = match &p.block(id).unwrap().kind {
        BlockKind::Db(DataBlock::OfType { udt, .. }) => p.udt_by_name(udt).map(|u| Tab::Udt(u.id)),
        _ => None,
    };
    ui.separator();
    egui::ScrollArea::vertical().id_salt(("db", id)).auto_shrink([false, false]).show(ui, |ui| {
        diag_list(ui, ctx.diags);
        let b = p.block_mut(id).unwrap();
        let BlockKind::Db(db) = &mut b.kind else { return };
        match db {
            DataBlock::Global { vars } => {
                let table = VarTable { id: &format!("db_{id}"), show_retain: true, read_only: false, allow_fb: false };
                ctx.discrete |= table.show(ui, vars, &choices);
            }
            DataBlock::OfType { udt, start, retain } => {
                ui.horizontal(|ui| {
                    ui.label("Data type:");
                    egui::ComboBox::from_id_salt(("tdb", id)).selected_text(format!("\"{udt}\"")).show_ui(ui, |ui| {
                        for u in &udts {
                            ctx.discrete |= ui.selectable_value(udt, u.clone(), format!("\"{u}\"")).changed();
                        }
                    });
                    if ui.add_enabled(type_tab.is_some(), egui::Button::new("Open type")).clicked() {
                        ctx.open = type_tab;
                    }
                    ctx.discrete |= ui.checkbox(retain, "Retain").on_hover_text("The whole DB keeps its values over a warm restart").changed();
                });
                ui.add_space(6.0);
                ui.label(RichText::new("The members are the data type's: edit them there. Start values set here apply to this DB only.").weak());
                ctx.discrete |= start_values(ui, id, &members, start);
            }
            DataBlock::Instance { fb, .. } => {
                ui.horizontal(|ui| {
                    ui.label("Instance of:");
                    egui::ComboBox::from_id_salt(("idb", id)).selected_text(format!("\"{fb}\"")).show_ui(ui, |ui| {
                        for f in fbs.iter().cloned().chain(["TON", "TOF", "TP", "CTU", "CTD"].map(String::from)) {
                            let label = format!("\"{f}\"");
                            if ui.selectable_value(fb, f, label).changed() {
                                ctx.discrete = true;
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                match fb_iface {
                    Some((_, Some(iface))) => {
                        ui.label(RichText::new("The data of an instance DB is the FB's interface. Edit it in the FB.").weak());
                        for s in [Section::Input, Section::Output, Section::InOut, Section::Static] {
                            let mut vars = iface.section(s).clone();
                            if vars.is_empty() {
                                continue;
                            }
                            ui.strong(s.label());
                            VarTable { id: &format!("idb_{id}_{}", s.label()), show_retain: true, read_only: true, allow_fb: false }
                                .show(ui, &mut vars, &[]);
                        }
                    }
                    Some((name, None)) => {
                        let pins = match name.to_ascii_uppercase().as_str() {
                            "TON" | "TOF" | "TP" => "IN: Bool, PT: Time → Q: Bool, ET: Time",
                            "CTU" => "CU: Bool, R: Bool, PV: Int → Q: Bool, CV: Int",
                            "CTD" => "CD: Bool, LD: Bool, PV: Int → Q: Bool, CV: Int",
                            _ => "",
                        };
                        ui.label(RichText::new(format!("Standard function block {name}. {pins}")).weak());
                    }
                    None => {}
                }
            }
        }
    });
}

/// The members of a DB of a data type, with a start value to set for each simple one.
/// Returns whether a leftover start value was removed.
fn start_values(ui: &mut egui::Ui, id: Id, members: &[VarDecl], start: &mut Vec<StartValue>) -> bool {
    let pal = crate::style::palette(ui);
    egui::Grid::new(("tdb_grid", id)).striped(true).num_columns(5).spacing([12.0, 3.0]).show(ui, |ui| {
        for h in ["Name", "Data type", "Default value", "Start value", "Comment"] {
            ui.label(RichText::new(h).strong());
        }
        ui.end_row();
        for m in members {
            ui.label(&m.name);
            ui.label(&m.data_type);
            let ty = m.data_type.parse::<DataType>();
            let default = if m.initial.trim().is_empty() { ty.as_ref().map(|t| t.default_value()).unwrap_or_default() } else { m.initial.clone() };
            ui.label(RichText::new(&default).weak());
            if matches!(ty, Ok(DataType::Elementary(_))) {
                let at = start.iter().position(|s| s.name.eq_ignore_ascii_case(&m.name));
                let mut text = at.map_or(String::new(), |i| start[i].value.clone());
                let edit = TextEdit::singleline(&mut text).id_salt(("tdb_start", id, &m.name)).desired_width(110.0).hint_text(default);
                if ui.add(edit).changed() {
                    match (at, text.trim().is_empty()) {
                        (Some(i), true) => {
                            start.remove(i);
                        }
                        (Some(i), false) => start[i].value = text,
                        (None, true) => {}
                        (None, false) => start.push(StartValue { name: m.name.clone(), value: text }),
                    }
                }
            } else {
                ui.label(RichText::new("from the type").weak());
            }
            ui.label(&m.comment);
            ui.end_row();
        }
    });
    // Start values of members the type no longer has.
    let mut remove = None;
    for (i, s) in start.iter().enumerate().filter(|(_, s)| !members.iter().any(|m| m.name.eq_ignore_ascii_case(&s.name))) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Not used: start value {} for '{}', which the type no longer has.", s.value, s.name)).color(pal.warning));
            if ui.small_button("🗑").on_hover_text("Remove it").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        start.remove(i);
    }
    remove.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2};

    #[test]
    fn a_block_opened_from_a_call_is_not_typed_over() {
        let mut p = plc_core::example::example_project();
        let code = |src: &str| CodeBlock { interface: Interface::default(), body: Body::St(src.into()) };
        let callee = p.add_block("Callee_Block", 80, BlockKind::Fc { code: code("// keep this text") });
        let caller = p.add_block("Caller", 81, BlockKind::Fc { code: code("\"Callee_Block\"();") });
        let ctx = egui::Context::default();
        let mut states = [EditorState::default(), EditorState::default()];
        let mut t = 0.0;
        let mut frame = |p: &mut Project, id: Id, events: Vec<Event>| {
            t += 0.03;
            let mut ec = EditCtx::new(&[]);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 900.0))), time: Some(t), events, ..Default::default() };
            let state = &mut states[(id == callee) as usize];
            ctx.run_ui(input, |ui| show(ui, p, id, state, &mut ec)).textures_delta.clear();
            ec.open
        };
        let mut opened = None;
        'search: for y in (60..700).step_by(8) {
            let pos = Pos2::new(90.0, y as f32);
            for _ in 0..20 {
                frame(&mut p, caller, vec![Event::PointerMoved(pos)]);
            }
            for pressed in [true, false, true, false] {
                opened = frame(&mut p, caller, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }]);
                if opened.is_some() {
                    break 'search;
                }
            }
        }
        assert_eq!(opened, Some(Tab::Block(callee)));
        frame(&mut p, callee, vec![]);
        frame(&mut p, callee, vec![Event::Text("X".into())]);
        assert!(matches!(&p.block(callee).unwrap().code().unwrap().body, Body::St(s) if s == "// keep this text"));
    }
}
