//! Ladder (LAD) editor.
//!
//! Each network is laid out from its element tree (series/parallel), painted on a canvas,
//! and hit-tested for selection. Operands are edited in place: double-click one, or
//! select an element and press Enter, and a text field opens over it with suggestions.

use super::EditCtx;
use crate::complete::{self, Suggestion};
use crate::online::LiveValue;
use crate::style::{palette, Palette};
use egui::{Align2, Color32, FontId, Key, Modifiers, Pos2, Rect, RichText, Sense, Stroke, TextEdit, Vec2};
use plc_core::ladder::*;
use plc_core::validate::check_operand;
use plc_core::*;
use std::collections::HashMap;

// Layout constants, in points.
const ELEM_H: f32 = 64.0;
/// Height of the rung wire from the top of an element row.
const RAIL: f32 = 38.0;
const PAD: f32 = 14.0;
const CHAR_W: f32 = 7.6;
const BOX_W: f32 = 110.0;
/// Least width of a box that calls an FC, an FB or a technology object.
const CALL_W: f32 = 180.0;
/// Width of a character of a pin's name, a little over the average.
const PIN_CHAR_W: f32 = 6.8;
/// Room for the operands beside a box.
const SIDE_MIN: f32 = 36.0;
const SIDE_MAX: f32 = 640.0;
const PIN_DY: f32 = 20.0;
const LEFT: f32 = 18.0;
const EMPTY_WIRE: f32 = 60.0;
const PLACEHOLDER: &str = "<??.?>";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Field {
    Operand,
    EdgeMem,
    Instance,
    Pin(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Elem(Path),
    /// Branch `b` of the parallel element at the path.
    Branch(Path, usize),
    /// The end of the network's main rung.
    Rung,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sel {
    pub net: usize,
    pub target: Target,
}

#[derive(Default)]
pub struct LadderState {
    pub sel: Option<Sel>,
    editing: Option<(usize, Path, Field)>,
    edit_focus_requested: bool,
    /// Where the suggestion popup was drawn, so clicking it does not end editing.
    popup_rect: Option<Rect>,
    /// Network index to scroll into view.
    pub scroll_to: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
enum Template {
    Contact(ContactKind),
    Coil(CoilKind),
    Box(BoxKind),
}

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Insert(Template),
    Branch,
    Delete,
    Edit,
    AddNetwork(usize),
    DeleteNetwork(usize),
    MoveNetwork(usize, bool),
    ChangeContact(ContactKind),
    ChangeCoil(CoilKind),
    Move(i32),
}

// ---- Layout ------------------------------------------------------------------------

fn text_w(s: &str) -> f32 {
    s.chars().count() as f32 * CHAR_W
}

fn shown(op: &str) -> &str {
    if op.trim().is_empty() { PLACEHOLDER } else { op }
}

struct BoxGeom {
    lm: f32,
    rm: f32,
    body_h: f32,
    h: f32,
}

/// The text shown for an operand: the operand itself, plus its live value when online.
type Lab<'a> = &'a dyn Fn(&str) -> String;

fn offline_label(op: &str) -> String {
    shown(op).to_string()
}

fn box_geom(b: &FuncBox, lab: Lab) -> BoxGeom {
    let side = |dir| {
        b.pins.iter().filter(|p| p.dir == dir).map(|p| text_w(&lab(&p.operand))).fold(0.0, f32::max) + 24.0
    };
    let lm = side(PinDir::In).clamp(SIDE_MIN, SIDE_MAX);
    let rm = side(PinDir::Out).clamp(SIDE_MIN, SIDE_MAX);
    let ins = b.pins.iter().filter(|p| p.dir == PinDir::In).count();
    let outs = b.pins.len() - ins;
    let body_h = 26.0 + ins.max(outs) as f32 * PIN_DY + 4.0;
    let h = (RAIL - 12.0 + body_h + 10.0).max(ELEM_H);
    BoxGeom { lm, rm, body_h, h }
}

fn measure(e: &LadElem, lab: Lab) -> Vec2 {
    match e {
        LadElem::Contact { operand, edge_mem, .. } => {
            Vec2::new((text_w(&lab(operand)).max(text_w(edge_mem)) + 20.0).max(84.0), ELEM_H)
        }
        LadElem::Coil { operand, .. } => Vec2::new((text_w(&lab(operand)) + 20.0).max(84.0), ELEM_H),
        LadElem::Box(b) => {
            let g = box_geom(b, lab);
            Vec2::new(g.lm + box_body_w(b) + g.rm, g.h)
        }
        LadElem::Parallel(branches) => {
            let sizes: Vec<Vec2> = branches.iter().map(|b| measure_series(b, lab)).collect();
            Vec2::new(sizes.iter().map(|s| s.x).fold(0.0, f32::max) + 2.0 * PAD, sizes.iter().map(|s| s.y).sum())
        }
    }
}

fn measure_series(s: &[LadElem], lab: Lab) -> Vec2 {
    if s.is_empty() {
        return Vec2::new(EMPTY_WIRE, ELEM_H);
    }
    s.iter().map(|e| measure(e, lab)).fold(Vec2::new(0.0, ELEM_H), |acc, v| Vec2::new(acc.x + v.x, acc.y.max(v.y)))
}

/// Width of a box: its title, its instance above it, and the names of an input and an
/// output side by side all fit.
fn box_body_w(b: &FuncBox) -> f32 {
    let least = if matches!(b.kind, BoxKind::Call(_) | BoxKind::Tpo(_)) { CALL_W } else { BOX_W };
    let names = |dir| b.pins.iter().filter(|p| p.dir == dir).map(|p| p.name.chars().count()).max().unwrap_or(0) as f32 * PIN_CHAR_W;
    least.max(text_w(&b.kind.title()).max(text_w(&b.instance)) + 20.0).max(names(PinDir::In) + names(PinDir::Out) + 28.0)
}

// ---- Painting ----------------------------------------------------------------------

struct Draw<'a> {
    painter: &'a egui::Painter,
    pal: &'a Palette,
    font: FontId,
    small: FontId,
    stroke: Stroke,
    sel: Option<&'a Target>,
    errors: &'a HashMap<(Path, Field), String>,
    hits: Vec<(Rect, Target)>,
    slots: Vec<(Rect, Path, Field)>,
    /// Call boxes: the FC or FB they call.
    calls: Vec<(Rect, String)>,
    lab: Lab<'a>,
    /// Online: power after the element at a path, and the value of a Bool operand.
    power: &'a dyn Fn(&[usize]) -> Option<bool>,
    truth: &'a dyn Fn(&str) -> Option<bool>,
}

impl Draw<'_> {
    fn wire(&self, x0: f32, x1: f32, y: f32) {
        if x1 > x0 {
            self.painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], self.stroke);
        }
    }

    fn live(&self, p: Option<bool>) -> Stroke {
        match p {
            None => self.stroke,
            Some(true) => Stroke::new(3.0, self.pal.live_on),
            Some(false) => Stroke::new(1.5, self.pal.live_off),
        }
    }

    /// A rung wire carrying power `p` (None when offline).
    fn wire_p(&self, x0: f32, x1: f32, y: f32, p: Option<bool>) {
        if x1 > x0 {
            self.painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], self.live(p));
        }
    }

    fn vline(&self, x: f32, y0: f32, y1: f32, stroke: Stroke) {
        self.painter.line_segment([Pos2::new(x, y0), Pos2::new(x, y1)], stroke);
    }

    fn operand_color(&self, op: &str, err: bool) -> Color32 {
        if err || op.trim().is_empty() {
            self.pal.error
        } else if op.starts_with('#') {
            self.pal.local
        } else if op.starts_with('"') || op.starts_with('%') {
            self.pal.global
        } else {
            self.pal.literal
        }
    }

    /// Paints an operand text and records its slot for editing.
    fn operand(&mut self, text: &str, pos: Pos2, anchor: Align2, path: &Path, field: Field) {
        let err = self.errors.contains_key(&(path.clone(), field.clone()));
        let color = match (self.truth)(text) {
            Some(true) if !err => self.pal.live_on,
            _ => self.operand_color(text, err),
        };
        let rect = self.painter.text(pos, anchor, (self.lab)(text), self.font.clone(), color);
        let slot = Rect::from_center_size(rect.center(), Vec2::new(rect.width().max(64.0) + 8.0, 20.0));
        self.slots.push((slot, path.clone(), field));
    }

    /// Paints a series fed with power `p_in`; returns the power at its end.
    fn series(&mut self, s: &[LadElem], prefix: &Path, pos: Pos2, avail_w: f32, p_in: Option<bool>) -> Option<bool> {
        let ry = pos.y + RAIL;
        let mut x = pos.x;
        let mut p = p_in;
        for (i, e) in s.iter().enumerate() {
            let mut path = prefix.clone();
            path.push(i);
            let size = measure(e, self.lab);
            p = self.elem(e, &path, Pos2::new(x, pos.y), size, p);
            x += size.x;
        }
        self.wire_p(x, pos.x + avail_w, ry, p);
        p
    }

    fn elem(&mut self, e: &LadElem, path: &Path, pos: Pos2, size: Vec2, p_in: Option<bool>) -> Option<bool> {
        let p_out = (self.power)(path);
        let rect = Rect::from_min_size(pos, size);
        let ry = pos.y + RAIL;
        let cx = rect.center().x;
        let selected = self.sel == Some(&Target::Elem(path.clone()));
        if selected && !matches!(e, LadElem::Parallel(_)) {
            self.painter.rect_filled(rect.shrink(2.0), 4.0, self.pal.selection);
        }
        match e {
            LadElem::Contact { kind, operand, edge_mem } => {
                self.hits.push((rect, Target::Elem(path.clone())));
                self.wire_p(rect.left(), cx - 9.0, ry, p_in);
                self.wire_p(cx + 9.0, rect.right(), ry, p_out);
                let bars = if p_out.is_some() { self.live(p_out) } else { self.stroke };
                self.vline(cx - 9.0, ry - 13.0, ry + 13.0, bars);
                self.vline(cx + 9.0, ry - 13.0, ry + 13.0, bars);
                let sym = kind.symbol();
                if sym == "/" {
                    self.painter.line_segment([Pos2::new(cx - 6.0, ry + 11.0), Pos2::new(cx + 6.0, ry - 11.0)], self.stroke);
                } else if !sym.is_empty() {
                    self.painter.text(Pos2::new(cx, ry), Align2::CENTER_CENTER, sym, self.small.clone(), self.pal.wire);
                }
                self.operand(operand, Pos2::new(cx, ry - 24.0), Align2::CENTER_CENTER, path, Field::Operand);
                if matches!(kind, ContactKind::Pos | ContactKind::Neg) {
                    self.operand(edge_mem, Pos2::new(cx, ry + 22.0), Align2::CENTER_CENTER, path, Field::EdgeMem);
                }
            }
            LadElem::Coil { kind, operand } => {
                self.hits.push((rect, Target::Elem(path.clone())));
                self.wire_p(rect.left(), cx - 12.0, ry, p_in);
                self.wire_p(cx + 12.0, rect.right(), ry, p_out);
                let arc = |sign: f32| -> Vec<Pos2> {
                    (0..=12)
                        .map(|i| {
                            let a = (i as f32 / 12.0 - 0.5) * std::f32::consts::PI * 0.75;
                            Pos2::new(cx + sign * (10.0 + 5.0 * a.cos()), ry + 15.0 * a.sin())
                        })
                        .collect()
                };
                self.painter.add(egui::Shape::line(arc(-1.0), self.stroke));
                self.painter.add(egui::Shape::line(arc(1.0), self.stroke));
                let sym = kind.symbol();
                if sym == "/" {
                    self.painter.line_segment([Pos2::new(cx - 5.0, ry + 9.0), Pos2::new(cx + 5.0, ry - 9.0)], self.stroke);
                } else if !sym.is_empty() {
                    self.painter.text(Pos2::new(cx, ry), Align2::CENTER_CENTER, sym, self.small.clone(), self.pal.wire);
                }
                self.operand(operand, Pos2::new(cx, ry - 24.0), Align2::CENTER_CENTER, path, Field::Operand);
            }
            LadElem::Box(b) => {
                self.hits.push((rect, Target::Elem(path.clone())));
                let g = box_geom(b, self.lab);
                let body = Rect::from_min_size(Pos2::new(rect.left() + g.lm, ry - 12.0), Vec2::new(box_body_w(b), g.body_h));
                if let BoxKind::Call(name) = &b.kind {
                    self.calls.push((body, name.clone()));
                }
                self.wire_p(rect.left(), body.left(), ry, p_in);
                self.wire_p(body.right(), rect.right(), ry, p_out);
                self.painter.rect_filled(body, 3.0, self.pal.box_fill);
                self.painter.rect_stroke(body, 3.0, self.stroke, egui::StrokeKind::Inside);
                self.painter.text(Pos2::new(body.center().x, ry + 2.0), Align2::CENTER_CENTER, b.kind.title(), self.font.clone(), self.pal.keyword);
                let needs_inst = b.kind.needs_instance() || !b.instance.is_empty();
                if needs_inst {
                    self.operand(&b.instance, Pos2::new(body.center().x, ry - 24.0), Align2::CENTER_CENTER, path, Field::Instance);
                }
                let (mut ni, mut no) = (0, 0);
                for (k, pin) in b.pins.iter().enumerate() {
                    match pin.dir {
                        PinDir::In => {
                            let y = ry + 24.0 + ni as f32 * PIN_DY;
                            ni += 1;
                            self.wire(body.left() - 10.0, body.left(), y);
                            self.painter.text(Pos2::new(body.left() + 4.0, y), Align2::LEFT_CENTER, &pin.name, self.small.clone(), self.pal.muted);
                            self.operand(&pin.operand, Pos2::new(body.left() - 12.0, y), Align2::RIGHT_CENTER, path, Field::Pin(k));
                        }
                        PinDir::Out => {
                            let y = ry + 24.0 + no as f32 * PIN_DY;
                            no += 1;
                            self.wire(body.right(), body.right() + 10.0, y);
                            self.painter.text(Pos2::new(body.right() - 4.0, y), Align2::RIGHT_CENTER, &pin.name, self.small.clone(), self.pal.muted);
                            self.operand(&pin.operand, Pos2::new(body.right() + 12.0, y), Align2::LEFT_CENTER, path, Field::Pin(k));
                        }
                    }
                }
            }
            LadElem::Parallel(branches) => {
                let lx = rect.left() + PAD / 2.0;
                let rx = rect.right() - PAD / 2.0;
                let mut y = pos.y;
                let mut rails = Vec::new();
                for (b, branch) in branches.iter().enumerate() {
                    let bs = measure_series(branch, self.lab);
                    let bry = y + RAIL;
                    rails.push(bry);
                    let mut prefix = path.clone();
                    prefix.push(b);
                    self.wire_p(if b == 0 { rect.left() } else { lx }, rect.left() + PAD, bry, p_in);
                    let p_branch = self.series(branch, &prefix, Pos2::new(rect.left() + PAD, y), size.x - 2.0 * PAD, p_in);
                    self.wire_p(rect.right() - PAD, if b == 0 { rect.right() } else { rx }, bry, p_branch);
                    if branch.is_empty() {
                        let wire = Rect::from_min_max(Pos2::new(rect.left() + PAD, bry - 9.0), Pos2::new(rect.right() - PAD, bry + 9.0));
                        if self.sel == Some(&Target::Branch(path.clone(), b)) {
                            self.painter.rect_filled(wire, 3.0, self.pal.selection);
                        }
                        self.hits.push((wire, Target::Branch(path.clone(), b)));
                    }
                    y += bs.y;
                }
                let (top, bottom) = (rails[0], *rails.last().unwrap());
                let s = if selected { Stroke::new(3.0, self.pal.keyword) } else { self.stroke };
                self.vline(lx, top, bottom, if selected { s } else { self.live(p_in) });
                self.vline(rx, top, bottom, if selected { s } else { self.live(p_out) });
                // Narrow hit areas on the connectors select the whole parallel group.
                for x in [lx, rx] {
                    let r = Rect::from_min_max(Pos2::new(x - 6.0, top - 4.0), Pos2::new(x + 6.0, bottom + 4.0));
                    self.hits.push((r, Target::Elem(path.clone())));
                }
            }
        }
        p_out
    }
}

/// Paints a network to look at, as in the editor, for the help. Pins
/// with nothing connected stay blank.
pub fn preview(ui: &mut egui::Ui, net: &Network) {
    let pal = palette(ui);
    let lab: Lab = &|op| op.to_string();
    let content = measure_series(&net.elements, lab);
    egui::ScrollArea::horizontal().id_salt("lad_preview").auto_shrink([false, true]).show(ui, |ui| {
        let width = (LEFT + content.x + 20.0).max(ui.available_width());
        let (resp, painter) = ui.allocate_painter(Vec2::new(width, content.y + 4.0), Sense::hover());
        let start = resp.rect.min + Vec2::new(LEFT, 0.0);
        let mut d = Draw {
            painter: &painter,
            pal: &pal,
            font: FontId::monospace(13.0),
            small: FontId::proportional(11.0),
            stroke: Stroke::new(1.5, pal.wire),
            sel: None,
            errors: &HashMap::new(),
            hits: Vec::new(),
            slots: Vec::new(),
            calls: Vec::new(),
            lab,
            power: &|_| None,
            truth: &|_| None,
        };
        d.vline(start.x - 4.0, start.y + 4.0, start.y + content.y - 4.0, Stroke::new(3.0, pal.wire));
        d.series(&net.elements, &Vec::new(), start, content.x, None);
    });
}

// ---- Model helpers -----------------------------------------------------------------

fn field_mut<'a>(e: &'a mut LadElem, f: &Field) -> Option<&'a mut String> {
    match (e, f) {
        (LadElem::Contact { operand, .. } | LadElem::Coil { operand, .. }, Field::Operand) => Some(operand),
        (LadElem::Contact { edge_mem, .. }, Field::EdgeMem) => Some(edge_mem),
        (LadElem::Box(b), Field::Instance) => Some(&mut b.instance),
        (LadElem::Box(b), Field::Pin(k)) => b.pins.get_mut(*k).map(|p| &mut p.operand),
        _ => None,
    }
}

fn field_ref<'a>(e: &'a LadElem, f: &Field) -> Option<&'a str> {
    match (e, f) {
        (LadElem::Contact { operand, .. } | LadElem::Coil { operand, .. }, Field::Operand) => Some(operand),
        (LadElem::Contact { edge_mem, .. }, Field::EdgeMem) => Some(edge_mem),
        (LadElem::Box(b), Field::Instance) => Some(&b.instance),
        (LadElem::Box(b), Field::Pin(k)) => b.pins.get(*k).map(|p| p.operand.as_str()),
        _ => None,
    }
}

/// The first editable field of an element, for Enter/F2 and after inserting.
fn first_field(e: &LadElem) -> Option<Field> {
    match e {
        LadElem::Contact { .. } | LadElem::Coil { .. } => Some(Field::Operand),
        LadElem::Box(b) if b.kind.needs_instance() || !b.instance.is_empty() => Some(Field::Instance),
        LadElem::Box(b) if !b.pins.is_empty() => Some(Field::Pin(0)),
        _ => None,
    }
}

fn is_output_group(e: &LadElem) -> bool {
    match e {
        LadElem::Coil { .. } => true,
        LadElem::Parallel(br) => br.iter().all(|b| !b.is_empty() && b.iter().all(is_output_group)),
        _ => false,
    }
}

/// Ladder operand checks for every field of every network, keyed by (network, path, field).
fn operand_errors(p: &Project, code: &CodeBlock) -> Vec<HashMap<(Path, Field), String>> {
    let Body::Lad(networks) = &code.body else { return Vec::new() };
    let iface = &code.interface;
    networks
        .iter()
        .map(|n| {
            let mut m = HashMap::new();
            n.walk(&mut |path, e| {
                let mut chk = |field: Field, op: &str, writable: bool, optional: bool| {
                    if optional && op.trim().is_empty() {
                        return;
                    }
                    if let Some(msg) = check_operand(p, iface, op, writable) {
                        m.insert((path.clone(), field), msg);
                    }
                };
                match e {
                    LadElem::Contact { kind, operand, edge_mem } => {
                        chk(Field::Operand, operand, false, false);
                        if matches!(kind, ContactKind::Pos | ContactKind::Neg) {
                            chk(Field::EdgeMem, edge_mem, true, false);
                        }
                    }
                    LadElem::Coil { operand, .. } => chk(Field::Operand, operand, true, false),
                    LadElem::Box(b) => {
                        if b.kind.needs_instance() || !b.instance.is_empty() {
                            chk(Field::Instance, &b.instance, true, false);
                        }
                        for (k, pin) in b.pins.iter().enumerate() {
                            chk(Field::Pin(k), &pin.operand, pin.dir == PinDir::Out, b.pin_optional(pin));
                        }
                    }
                    LadElem::Parallel(_) => {}
                }
            });
            m
        })
        .collect()
}

/// Brings the pins of call boxes in line with the callees' interfaces, keeping operands.
fn sync_call_pins(p: &mut Project, id: Id) {
    let Some(Body::Lad(networks)) = p.block(id).and_then(|b| b.code()).map(|c| &c.body) else { return };
    let mut wanted: HashMap<String, Vec<BoxPin>> = HashMap::new();
    for n in networks {
        n.walk(&mut |_, e| {
            if let LadElem::Box(FuncBox { kind: BoxKind::Call(c), .. }) = e {
                wanted.entry(c.clone()).or_default();
            }
        });
    }
    if wanted.is_empty() {
        return;
    }
    for (name, pins) in wanted.iter_mut() {
        *pins = p.call_pins(name);
    }
    let Some(Body::Lad(networks)) = p.block_mut(id).and_then(|b| b.code_mut()).map(|c| &mut c.body) else { return };
    for n in networks {
        n.walk_mut(&mut |e| {
            if let LadElem::Box(b) = e
                && let BoxKind::Call(c) = &b.kind {
                    let new = &wanted[c];
                    let same = new.len() == b.pins.len() && new.iter().zip(&b.pins).all(|(a, x)| a.name == x.name && a.dir == x.dir);
                    // Leave pins alone when the callee is missing, so a typo does not wipe operands.
                    if !same && !new.is_empty() {
                        let old = std::mem::take(&mut b.pins);
                        b.pins = new
                            .iter()
                            .map(|np| {
                                let operand = old.iter().find(|o| o.name == np.name).map(|o| o.operand.clone()).unwrap_or_default();
                                BoxPin { operand, ..np.clone() }
                            })
                            .collect();
                    }
                }
        });
    }
}

/// A technology object of type `t` for a new box: the first one no box refers to yet,
/// or a new one.
fn tpo_for_box(p: &mut Project, t: plc_core::tpo::TpoType) -> String {
    let mut used = std::collections::HashSet::new();
    for b in &p.blocks {
        if let Some(Body::Lad(networks)) = b.code().map(|c| &c.body) {
            for n in networks {
                n.walk(&mut |_, e| {
                    if let LadElem::Box(fb) = e {
                        used.insert(fb.instance.trim().trim_matches('"').to_ascii_lowercase());
                    }
                });
            }
        }
    }
    let free = p.blocks.iter().find(|b| {
        matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(t)) && !used.contains(&b.name.to_ascii_lowercase())
    });
    if let Some(b) = free {
        return b.name.clone();
    }
    let name = p.free_numbered_name(t.short_name());
    let num = p.free_number(BlockType::Db, 1);
    p.add_block(&name, num, BlockKind::Db(DataBlock::instance(t.fb_name())));
    name
}

/// Builds the element for a template, creating instance data the way TIA does:
/// a static multi-instance inside an FB, an instance DB elsewhere.
fn make_elem(p: &mut Project, id: Id, t: &Template) -> LadElem {
    match t {
        Template::Contact(k) => LadElem::contact(*k, ""),
        Template::Coil(k) => LadElem::coil(*k, ""),
        Template::Box(kind) => {
            let mut b = FuncBox::new(kind.clone());
            let in_fb = p.block(id).map(|b| b.block_type()) == Some(BlockType::Fb);
            let std_type = match kind {
                BoxKind::Ton => Some("TON"),
                BoxKind::Tof => Some("TOF"),
                BoxKind::Tp => Some("TP"),
                BoxKind::Ctu => Some("CTU"),
                BoxKind::Ctd => Some("CTD"),
                _ => None,
            };
            if let BoxKind::Tpo(t) = kind {
                // Use an object of this type that no box uses yet, or make a new one.
                b.instance = format!("\"{}\"", tpo_for_box(p, *t));
                // Connect the device channel it drives, if there is just one.
                if let Some((mode, pins)) = t.hardware() {
                    let kind = std::mem::discriminant(&mode);
                    let chans: Vec<_> = p.io.iter().filter(|c| std::mem::discriminant(&c.mode) == kind).collect();
                    if let [ch] = chans[..] {
                        let addrs = ch.addresses();
                        for (pin, role) in pins {
                            let Some(a) = addrs.iter().find(|a| a.1 == *role) else { continue };
                            let op = p.tag_at(&a.0).map_or(a.0.clone(), |t| format!("\"{}\"", t.name));
                            if let Some(bp) = b.pins.iter_mut().find(|x| x.name == *pin) {
                                bp.operand = op;
                            }
                        }
                    }
                }
            } else if let BoxKind::Call(c) = kind {
                b.pins = p.call_pins(c);
                if p.block_by_name(c).map(|x| x.block_type()) == Some(BlockType::Fb) {
                    let name = p.free_name(&format!("{c}_DB"));
                    let num = p.free_number(BlockType::Db, 1);
                    p.add_block(&name, num, BlockKind::Db(DataBlock::Instance { fb: c.clone(), start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None }));
                    b.instance = format!("\"{name}\"");
                }
            } else if let Some(ty) = std_type {
                let base = if matches!(kind, BoxKind::Ctu | BoxKind::Ctd) { "IEC_Counter" } else { "IEC_Timer" };
                if in_fb {
                    let code = p.block_mut(id).unwrap().code_mut().unwrap();
                    let name = (0..).map(|i| format!("{base}_{i}")).find(|n| code.interface.find(n).is_none()).unwrap();
                    code.interface.stat.push(VarDecl::new(&name, ty));
                    b.instance = format!("#{name}");
                } else {
                    let name = (0..).map(|i| format!("{base}_{i}_DB")).find(|n| p.block_by_name(n).is_none() && p.udt_by_name(n).is_none()).unwrap();
                    let num = p.free_number(BlockType::Db, 1);
                    p.add_block(&name, num, BlockKind::Db(DataBlock::Instance { fb: ty.into(), start: Vec::new(), web: None, opcua: None, modbus: None, logix: None, csv: None }));
                    b.instance = format!("\"{name}\"");
                }
            }
            LadElem::Box(b)
        }
    }
}

// ---- UI ------------------------------------------------------------------------------

fn toolbar(ui: &mut egui::Ui, callables: &[(String, BlockType)], has_sel: bool) -> Option<Action> {
    let mut act = None;
    ui.horizontal_wrapped(|ui| {
        let mut b = |ui: &mut egui::Ui, label: &str, tip: &str, a: Action| {
            if ui.button(RichText::new(label).monospace()).on_hover_text(tip).clicked() {
                act = Some(a);
            }
        };
        // `b` borrows `act`; the Box menu below records its choice in `boxed` instead.
        let mut boxed: Option<Action> = None;
        b(ui, "┤ ├", "Normally open contact (Shift+F2)", Action::Insert(Template::Contact(ContactKind::No)));
        b(ui, "┤/├", "Normally closed contact (Shift+F3)", Action::Insert(Template::Contact(ContactKind::Nc)));
        b(ui, "┤P├", "Positive edge contact", Action::Insert(Template::Contact(ContactKind::Pos)));
        b(ui, "┤N├", "Negative edge contact", Action::Insert(Template::Contact(ContactKind::Neg)));
        ui.separator();
        b(ui, "( )", "Coil (Shift+F7)", Action::Insert(Template::Coil(CoilKind::Normal)));
        b(ui, "(/)", "Negated coil", Action::Insert(Template::Coil(CoilKind::Negated)));
        b(ui, "(S)", "Set coil", Action::Insert(Template::Coil(CoilKind::Set)));
        b(ui, "(R)", "Reset coil", Action::Insert(Template::Coil(CoilKind::Reset)));
        ui.separator();
        b(ui, "MOVE", "MOVE box: copies IN to OUT1 (also in the Box menu)", Action::Insert(Template::Box(BoxKind::Move)));
        ui.menu_button("▭ Box ⏷", |ui| {
            ui.label(RichText::new("Timers & counters").weak());
            for k in [BoxKind::Ton, BoxKind::Tof, BoxKind::Tp, BoxKind::Ctu, BoxKind::Ctd] {
                if ui.button(k.title()).clicked() {
                    boxed = Some(Action::Insert(Template::Box(k)));
                }
            }
            ui.separator();
            ui.label(RichText::new("Compare").weak());
            ui.horizontal(|ui| {
                for op in CmpOp::ALL {
                    if ui.button(op.symbol()).clicked() {
                        boxed = Some(Action::Insert(Template::Box(BoxKind::Cmp(op))));
                    }
                }
            });
            ui.separator();
            ui.label(RichText::new("Move & math").weak());
            for k in [BoxKind::Move, BoxKind::Conv, BoxKind::Add, BoxKind::Sub, BoxKind::Mul, BoxKind::Div, BoxKind::Limit, BoxKind::NormX, BoxKind::ScaleX] {
                if ui.button(k.title()).clicked() {
                    boxed = Some(Action::Insert(Template::Box(k)));
                }
            }
            ui.separator();
            ui.label(RichText::new("Shift & swap").weak());
            for k in [BoxKind::Shl, BoxKind::Shr, BoxKind::Swap] {
                if ui.button(k.title()).on_hover_text(k.help()).clicked() {
                    boxed = Some(Action::Insert(Template::Box(k)));
                }
            }
            ui.separator();
            ui.label(RichText::new("Date & time").weak());
            let k = BoxKind::SetClock;
            if ui.button(k.title()).on_hover_text(k.help()).clicked() {
                boxed = Some(Action::Insert(Template::Box(k)));
            }
            ui.separator();
            ui.label(RichText::new("Communication").weak());
            for k in [BoxKind::ComRead, BoxKind::ComWrite] {
                if ui.button(k.title()).on_hover_text(k.help()).clicked() {
                    boxed = Some(Action::Insert(Template::Box(k)));
                }
            }
        });
        ui.menu_button("📞 Call block ⏷", |ui| {
            if callables.is_empty() {
                ui.label(RichText::new("No FC or FB to call yet: add one in Program blocks.").weak());
            }
            for (name, ty) in callables {
                if ui.button(format!("{} \"{name}\"", ty.prefix())).clicked() {
                    boxed = Some(Action::Insert(Template::Box(BoxKind::Call(name.clone()))));
                }
            }
        })
        .response
        .on_hover_text("Call an FC or FB of this project");
        ui.menu_button("⚙ Technology ⏷", |ui| {
            ui.label(RichText::new("Technology objects (TPO)").weak());
            for t in plc_core::tpo::TpoType::ALL {
                if ui.button(t.fb_name()).on_hover_text(t.label()).clicked() {
                    boxed = Some(Action::Insert(Template::Box(BoxKind::Tpo(t))));
                }
            }
            if !plc_core::tpo::PLANNED.is_empty() {
                ui.separator();
                ui.label(RichText::new("Coming later").weak());
                for (name, label) in plc_core::tpo::PLANNED {
                    ui.add_enabled(false, egui::Button::new(*name)).on_disabled_hover_text(format!("{label}: planned for a later version, no code yet"));
                }
            }
        })
        .response
        .on_hover_text("Technology objects: ramps, servos, steppers, encoders, NeoPixels, serial, web server");
        b(ui, "↧ Branch", "Open a parallel branch around the selection (Shift+F8)", Action::Branch);
        ui.separator();
        let delete = ui.add_enabled(has_sel, egui::Button::new("🗑 Delete")).on_hover_text("Delete the selection (Del)").clicked();
        if delete {
            boxed = Some(Action::Delete);
        }
        drop(b);
        if boxed.is_some() {
            act = boxed;
        }
    });
    act
}

fn keyboard(ui: &egui::Ui) -> Option<Action> {
    if ui.ctx().memory(|m| m.focused().is_some()) {
        return None;
    }
    ui.input_mut(|i| {
        let mut sc = |m: Modifiers, k: Key| i.consume_key(m, k);
        if sc(Modifiers::SHIFT, Key::F2) {
            Some(Action::Insert(Template::Contact(ContactKind::No)))
        } else if sc(Modifiers::SHIFT, Key::F3) {
            Some(Action::Insert(Template::Contact(ContactKind::Nc)))
        } else if sc(Modifiers::SHIFT, Key::F7) {
            Some(Action::Insert(Template::Coil(CoilKind::Normal)))
        } else if sc(Modifiers::SHIFT, Key::F8) {
            Some(Action::Branch)
        } else if sc(Modifiers::NONE, Key::Delete) {
            Some(Action::Delete)
        } else if sc(Modifiers::NONE, Key::Enter) || sc(Modifiers::NONE, Key::F2) {
            Some(Action::Edit)
        } else if sc(Modifiers::NONE, Key::ArrowLeft) {
            Some(Action::Move(-1))
        } else if sc(Modifiers::NONE, Key::ArrowRight) {
            Some(Action::Move(1))
        } else {
            None
        }
    })
}

pub fn show(ui: &mut egui::Ui, p: &mut Project, id: Id, st: &mut LadderState, ctx: &mut EditCtx) {
    sync_call_pins(p, id);
    let Some(code) = p.block(id).and_then(|b| b.code()) else { return };
    let errors = operand_errors(p, code);
    // Only worked out while an operand is being edited, from the project as it is now:
    // the canvas below holds on to the block.
    let typed = st.editing.as_ref().and_then(|(n, path, field)| {
        let Body::Lad(networks) = &code.body else { return None };
        field_ref(networks.get(*n)?.get(path)?, field)
    });
    let (found, complete) = typed.map_or((Vec::new(), false), |text| {
        let names = complete::names(p, &code.interface);
        (complete::suggest(p, &code.interface, &names, text), complete::is_complete(p, &code.interface, &names, text))
    });
    let self_name = p.block(id).unwrap().name.clone();
    let callables: Vec<(String, BlockType)> = p
        .blocks
        .iter()
        .filter(|b| matches!(b.block_type(), BlockType::Fc | BlockType::Fb) && b.name != self_name)
        .map(|b| (b.name.clone(), b.block_type()))
        .collect();
    let net_diags: Vec<(usize, String, bool)> = ctx
        .diags
        .iter()
        .filter_map(|d| {
            let n = d.detail.strip_prefix("Network ")?.parse::<usize>().ok()?;
            Some((n - 1, d.message.clone(), d.severity == validate::Severity::Error))
        })
        .collect();

    let mut action = toolbar(ui, &callables, st.sel.is_some());
    if st.editing.is_none() {
        action = action.or_else(|| keyboard(ui));
    }
    ui.separator();

    let pal = palette(ui);
    let online = ctx.online;
    let lab_fn = |op: &str| -> String {
        match online.and_then(|o| o.value(id, op)) {
            Some(LiveValue::Text(v)) => format!("{} = {v}", shown(op)),
            _ => shown(op).to_string(),
        }
    };
    let lab: Lab = if online.is_some() { &lab_fn } else { &offline_label };
    let truth = |op: &str| match online.and_then(|o| o.value(id, op)) {
        Some(LiveValue::Bool(b)) => Some(b),
        _ => None,
    };
    let mut new_sel: Option<Option<Sel>> = None;
    let mut start_edit: Option<(usize, Path, Field)> = None;
    let mut stop_edit = false;
    let mut open_block: Option<String> = None;

    egui::ScrollArea::both().id_salt(("lad", id)).auto_shrink([false, false]).show(ui, |ui| {
        let Some(Body::Lad(networks)) = p.block_mut(id).and_then(|b| b.code_mut()).map(|c| &mut c.body) else { return };
        if networks.is_empty() {
            ui.label(RichText::new("This block has no networks.").weak());
        }
        let count = networks.len();
        for (ni, net) in networks.iter_mut().enumerate() {
            let frame = egui::Frame::group(ui.style()).inner_margin(6.0);
            let resp = frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(format!("Network {}:", ni + 1));
                    ui.add(TextEdit::singleline(&mut net.title).hint_text("Title").desired_width(300.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("🗑").on_hover_text("Delete network").clicked() {
                            action = Some(Action::DeleteNetwork(ni));
                        }
                        if ui.add_enabled(ni + 1 < count, egui::Button::new("⏷").small()).on_hover_text("Move down").clicked() {
                            action = Some(Action::MoveNetwork(ni, false));
                        }
                        if ui.add_enabled(ni > 0, egui::Button::new("⏶").small()).on_hover_text("Move up").clicked() {
                            action = Some(Action::MoveNetwork(ni, true));
                        }
                        if ui.small_button("➕").on_hover_text("Insert a network below").clicked() {
                            action = Some(Action::AddNetwork(ni + 1));
                        }
                    });
                });
                ui.add(TextEdit::multiline(&mut net.comment).hint_text("Comment").desired_rows(1).desired_width(f32::INFINITY));
                // In a scope of its own, so the widgets below keep their ids as errors come and go.
                ui.push_id("net_diags", |ui| {
                    for (_, msg, is_err) in net_diags.iter().filter(|d| d.0 == ni) {
                        let color = if *is_err { pal.error } else { pal.warning };
                        ui.label(RichText::new(format!("{} {msg}", if *is_err { "⛔" } else { "⚠" })).small().color(color));
                    }
                });

                // Canvas.
                let content = measure_series(&net.elements, lab);
                let power = |path: &[usize]| online.and_then(|o| o.power(id, ni, path));
                let width = (LEFT + content.x + 80.0).max(ui.available_width());
                let (resp, painter) = ui.allocate_painter(Vec2::new(width, content.y + 8.0), Sense::click());
                let origin = resp.rect.min + Vec2::new(0.0, 4.0);
                let sel_target = st.sel.as_ref().filter(|s| s.net == ni).map(|s| &s.target);
                let empty = HashMap::new();
                let mut d = Draw {
                    painter: &painter,
                    pal: &pal,
                    font: FontId::monospace(13.0),
                    small: FontId::proportional(11.0),
                    stroke: Stroke::new(1.5, pal.wire),
                    sel: sel_target,
                    errors: errors.get(ni).unwrap_or(&empty),
                    hits: Vec::new(),
                    slots: Vec::new(),
            calls: Vec::new(),
                    lab,
                    power: &power,
                    truth: &truth,
                };
                // Left power rail.
                let rail = if online.is_some() { pal.live_on } else { pal.wire };
                d.vline(origin.x + LEFT - 4.0, origin.y + 4.0, origin.y + content.y - 4.0, Stroke::new(3.0, rail));
                let start = Pos2::new(origin.x + LEFT, origin.y);
                d.series(&net.elements, &Vec::new(), start, content.x, online.map(|_| true));
                if net.elements.is_empty() {
                    d.wire(start.x, start.x + EMPTY_WIRE, start.y + RAIL);
                }
                // The rest of the rung: click to append at the end.
                let end_x = start.x + if net.elements.is_empty() { EMPTY_WIRE } else { content.x };
                let rung_rect = Rect::from_min_max(Pos2::new(end_x, start.y + RAIL - 12.0), Pos2::new(resp.rect.right(), start.y + RAIL + 12.0));
                if sel_target == Some(&Target::Rung) {
                    painter.rect_filled(Rect::from_min_size(Pos2::new(end_x, start.y + RAIL - 10.0), Vec2::new(40.0, 20.0)), 3.0, pal.selection);
                }
                d.hits.push((rung_rect, Target::Rung));
                let (hits, slots, calls) = (d.hits, d.slots, d.calls);
                let call_at = |pos: Pos2| calls.iter().find(|(r, _)| r.contains(pos)).map(|(_, name)| name);

                // Interaction.
                let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
                let hit_at = |pos: Pos2| -> Option<Target> {
                    // Smallest rect wins, so a parallel's inner elements beat the group.
                    hits.iter().filter(|(r, _)| r.contains(pos)).min_by(|a, b| a.0.area().total_cmp(&b.0.area())).map(|(_, t)| t.clone())
                };
                if (resp.clicked() || resp.secondary_clicked())
                    && let Some(pos) = pointer {
                        let t = hit_at(pos).unwrap_or(Target::Rung);
                        new_sel = Some(Some(Sel { net: ni, target: t }));
                        stop_edit = true;
                    }
                if resp.double_clicked()
                    && let Some(pos) = pointer {
                        if let Some((_, path, field)) = slots.iter().find(|(r, _, _)| r.contains(pos)) {
                            start_edit = Some((ni, path.clone(), field.clone()));
                        } else if let Some(name) = call_at(pos) {
                            open_block = Some(name.clone());
                        }
                    }
                let mut resp = resp;
                if let Some(pos) = resp.hover_pos() {
                    if let Some((_, path, field)) = slots.iter().find(|(r, _, _)| r.contains(pos)) {
                        let msg = errors.get(ni).and_then(|m| m.get(&(path.clone(), field.clone())));
                        resp = match msg {
                            Some(m) => resp.on_hover_text(RichText::new(m).color(pal.error)),
                            None => resp.on_hover_text("Double-click to edit"),
                        };
                    } else if let Some(name) = call_at(pos) {
                        resp = resp.on_hover_text(format!("Double-click to open \"{name}\""));
                    }
                }
                resp.context_menu(|ui| {
                    if let Some(a) = context_menu(ui, net.get(path_of(st.sel.as_ref(), ni)).cloned()) {
                        action = Some(a);
                    }
                });

                // Inline operand editor.
                if let Some((en, path, field)) = st.editing.clone()
                    && en == ni {
                        let slot = slots.iter().find(|(_, p, f)| *p == path && *f == field).map(|s| s.0);
                        let text = net.get_mut(&path).and_then(|e| field_mut(e, &field));
                        match (slot, text) {
                            (Some(rect), Some(text)) => {
                                let r = rect.expand2(Vec2::new(30.0, 2.0));
                                // A fixed id: the error lines above the canvas come and go while
                                // typing (one digit can fix "input is not connected"), and an
                                // automatic id would change with them and drop the focus.
                                let edit = ui.put(
                                    r,
                                    TextEdit::singleline(text)
                                        .id_salt(("lad_operand", id, ni, &path, &field))
                                        .font(FontId::monospace(13.0))
                                        // Tab is for the suggestions.
                                        .lock_focus(true)
                                        .hint_text(PLACEHOLDER),
                                );
                                if !st.edit_focus_requested {
                                    edit.request_focus();
                                    st.edit_focus_requested = true;
                                }
                                let picked = suggestion_popup(ui, r, &found, &mut st.popup_rect);
                                let (tab, enter, escape) = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::Tab), i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
                                let over_popup = ui.ctx().pointer_hover_pos().is_some_and(|p| st.popup_rect.is_some_and(|r| r.contains(p)));
                                // Tab takes the first suggestion, unless what is there is complete.
                                let first = found.first().filter(|_| tab && !edit.changed() && !complete);
                                if let Some(s) = picked.or_else(|| first.cloned()) {
                                    *text = s.text;
                                    if s.more {
                                        // A structure or array: go on with what is in it.
                                        edit.request_focus();
                                        cursor_to_end(ui.ctx(), edit.id, text);
                                        ui.ctx().request_repaint();
                                    } else {
                                        stop_edit = true;
                                    }
                                } else if tab || enter || escape {
                                    stop_edit = true;
                                } else if edit.lost_focus() {
                                    // Scrolling in the suggestions leaves the field open.
                                    if over_popup { edit.request_focus() } else { stop_edit = true }
                                }
                            }
                            _ => stop_edit = true,
                        }
                    }
            });
            if st.scroll_to == Some(ni) {
                ui.scroll_to_rect(resp.response.rect, Some(egui::Align::TOP));
                st.scroll_to = None;
                new_sel = Some(Some(Sel { net: ni, target: Target::Rung }));
            }
            ui.add_space(4.0);
        }
        if ui.button("➕ Add network").clicked() {
            action = Some(Action::AddNetwork(count));
        }
    });

    if let Some(name) = open_block {
        super::open_block(p, &name, ctx);
    }
    if stop_edit {
        st.editing = None;
        st.popup_rect = None;
    }
    if let Some(s) = new_sel {
        st.sel = s;
    }
    if let Some(e) = start_edit {
        begin_edit(st, e);
    }
    if let Some(a) = action {
        apply(p, id, st, a, ctx);
    }
}

fn path_of(sel: Option<&Sel>, net: usize) -> &[usize] {
    match sel {
        Some(Sel { net: n, target: Target::Elem(p) }) if *n == net => p,
        _ => &[],
    }
}

fn context_menu(ui: &mut egui::Ui, selected: Option<LadElem>) -> Option<Action> {
    let mut act = None;
    let mut item = |ui: &mut egui::Ui, label: &str, a: Action| {
        if ui.button(label).clicked() {
            act = Some(a.clone());
            ui.close();
        }
    };
    item(ui, "Insert normally open contact", Action::Insert(Template::Contact(ContactKind::No)));
    item(ui, "Insert normally closed contact", Action::Insert(Template::Contact(ContactKind::Nc)));
    item(ui, "Insert coil", Action::Insert(Template::Coil(CoilKind::Normal)));
    item(ui, "Open parallel branch", Action::Branch);
    match selected {
        Some(LadElem::Contact { .. }) => {
            ui.separator();
            ui.menu_button("Change to", |ui| {
                for k in ContactKind::ALL {
                    item(ui, k.label(), Action::ChangeContact(k));
                }
            });
            item(ui, "Edit operand", Action::Edit);
        }
        Some(LadElem::Coil { .. }) => {
            ui.separator();
            ui.menu_button("Change to", |ui| {
                for k in CoilKind::ALL {
                    item(ui, k.label(), Action::ChangeCoil(k));
                }
            });
            item(ui, "Edit operand", Action::Edit);
        }
        Some(LadElem::Box(_)) => {
            ui.separator();
            item(ui, "Edit parameters", Action::Edit);
        }
        _ => {}
    }
    ui.separator();
    item(ui, "Delete", Action::Delete);
    act
}

/// Lists `found` under the operand field; returns the one clicked.
fn suggestion_popup(ui: &egui::Ui, at: Rect, found: &[Suggestion], popup_rect: &mut Option<Rect>) -> Option<Suggestion> {
    /// Entries drawn: more than anyone scrolls through, few enough to stay quick.
    const SHOWN: usize = 200;
    if found.is_empty() {
        *popup_rect = None;
        return None;
    }
    let mut picked = None;
    let area = egui::Area::new(egui::Id::unique("lad_suggest")).order(egui::Order::Foreground).fixed_pos(at.left_bottom()).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                for s in found.iter().take(SHOWN) {
                    let r = ui.horizontal(|ui| {
                        let b = ui.selectable_label(false, RichText::new(&s.text).monospace());
                        ui.label(RichText::new(if s.more { format!("{} …", s.info) } else { s.info.clone() }).weak().small());
                        b
                    });
                    if r.inner.clicked() {
                        picked = Some(s.clone());
                    }
                }
            });
        });
    });
    *popup_rect = Some(area.response.rect);
    picked
}

/// Puts the cursor of the text field `id` at the end of its text.
fn cursor_to_end(ctx: &egui::Context, id: egui::Id, text: &str) {
    if let Some(mut state) = TextEdit::load_state(ctx, id) {
        let end = egui::text::CCursor::new(text.chars().count());
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ctx, id);
    }
}

fn begin_edit(st: &mut LadderState, e: (usize, Path, Field)) {
    st.sel = Some(Sel { net: e.0, target: Target::Elem(e.1.clone()) });
    st.editing = Some(e);
    st.edit_focus_requested = false;
}

fn apply(p: &mut Project, id: Id, st: &mut LadderState, action: Action, ctx: &mut EditCtx) {
    // Elements for inserts are built first: building may add instance DBs or static vars.
    let elem = match &action {
        Action::Insert(t) => Some(make_elem(p, id, t)),
        _ => None,
    };
    let Some(Body::Lad(networks)) = p.block_mut(id).and_then(|b| b.code_mut()).map(|c| &mut c.body) else { return };
    ctx.discrete = true;
    match action {
        Action::Insert(_) => {
            let elem = elem.unwrap();
            if networks.is_empty() {
                networks.push(Network::default());
            }
            let sel = st.sel.clone().unwrap_or(Sel { net: networks.len() - 1, target: Target::Rung });
            let Some(net) = networks.get_mut(sel.net) else { return };
            let output = elem.is_output() || matches!(elem, LadElem::Box(_));
            let editable = first_field(&elem);
            let new_path = match &sel.target {
                Target::Elem(path) => {
                    // A contact inserted at a coil goes in front of it, as in TIA Portal.
                    let at_output = net.get(path).is_some_and(is_output_group);
                    if !output && at_output { net.insert_before(path, elem) } else { net.insert_after(path, elem) }
                }
                Target::Branch(par, b) => net.push_into_branch(par, *b, elem),
                Target::Rung => {
                    // Contacts go before the trailing coils; coils and boxes at the end.
                    let at = if output {
                        net.elements.len()
                    } else {
                        net.elements.iter().rposition(|e| !is_output_group(e)).map_or(0, |i| i + 1)
                    };
                    net.elements.insert(at, elem);
                    Some(vec![at])
                }
            };
            if let Some(path) = new_path {
                match editable {
                    Some(f) => begin_edit(st, (sel.net, path, f)),
                    None => st.sel = Some(Sel { net: sel.net, target: Target::Elem(path) }),
                }
            }
        }
        Action::Branch => {
            let Some(Sel { net, target: Target::Elem(path) }) = st.sel.clone() else {
                ctx.status = Some("Select a contact, coil or box first, then open a branch around it.".into());
                return;
            };
            if let Some((par, b)) = networks.get_mut(net).and_then(|n| n.add_parallel_branch(&path)) {
                st.sel = Some(Sel { net, target: Target::Branch(par, b) });
                ctx.status = Some("Branch opened. Insert elements into it, or press Del to remove it.".into());
            }
        }
        Action::Delete => match st.sel.clone() {
            Some(Sel { net, target: Target::Elem(path) }) => {
                if let Some(n) = networks.get_mut(net) {
                    n.remove(&path);
                    st.sel = Some(Sel { net, target: Target::Rung });
                }
            }
            Some(Sel { net, target: Target::Branch(par, b) }) => {
                if let Some(n) = networks.get_mut(net) {
                    n.remove_branch(&par, b);
                    st.sel = Some(Sel { net, target: Target::Rung });
                }
            }
            _ => ctx.discrete = false,
        },
        Action::Edit => {
            if let Some(Sel { net, target: Target::Elem(path) }) = st.sel.clone()
                && let Some(f) = networks.get(net).and_then(|n| n.get(&path)).and_then(first_field) {
                    begin_edit(st, (net, path, f));
                }
            ctx.discrete = false;
        }
        Action::AddNetwork(at) => {
            networks.insert(at.min(networks.len()), Network::default());
            st.sel = Some(Sel { net: at, target: Target::Rung });
        }
        Action::DeleteNetwork(n) => {
            if n < networks.len() {
                networks.remove(n);
            }
            st.sel = None;
            st.editing = None;
        }
        Action::MoveNetwork(n, up) => {
            let other = if up { n.wrapping_sub(1) } else { n + 1 };
            if other < networks.len() {
                networks.swap(n, other);
                st.sel = None;
            }
        }
        Action::ChangeContact(k) => {
            if let Some(Sel { net, target: Target::Elem(path) }) = &st.sel
                && let Some(LadElem::Contact { kind, .. }) = networks.get_mut(*net).and_then(|n| n.get_mut(path)) {
                    *kind = k;
                }
        }
        Action::ChangeCoil(k) => {
            if let Some(Sel { net, target: Target::Elem(path) }) = &st.sel
                && let Some(LadElem::Coil { kind, .. }) = networks.get_mut(*net).and_then(|n| n.get_mut(path)) {
                    *kind = k;
                }
        }
        Action::Move(dir) => {
            ctx.discrete = false;
            if let Some(Sel { net, target: Target::Elem(path) }) = &mut st.sel {
                let n = &networks[*net];
                let last = path.len() - 1;
                let mut cand = path.clone();
                let i = cand[last] as i32 + dir;
                if i >= 0 {
                    cand[last] = i as usize;
                    if n.get(&cand).is_some() {
                        *path = cand;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_core::example::example_project;

    fn main_id(p: &Project) -> Id {
        p.block_by_name("Main").unwrap().id
    }

    fn networks(p: &Project, id: Id) -> &Vec<Network> {
        match &p.block(id).unwrap().code().unwrap().body {
            Body::Lad(n) => n,
            _ => panic!(),
        }
    }

    fn ctx() -> EditCtx<'static> {
        EditCtx::new(&[])
    }

    #[test]
    fn contact_at_rung_end_goes_before_coils() {
        let mut p = example_project();
        let id = main_id(&p);
        let mut st = LadderState { sel: Some(Sel { net: 2, target: Target::Rung }), ..Default::default() };
        apply(&mut p, id, &mut st, Action::Insert(Template::Contact(ContactKind::Nc)), &mut ctx());
        let n = &networks(&p, id)[2];
        assert_eq!(n.elements.len(), 3);
        assert!(matches!(n.elements[1], LadElem::Contact { kind: ContactKind::Nc, .. }));
        assert!(n.elements[2].is_output());
        // Editing the new contact's operand starts right away.
        assert_eq!(st.editing, Some((2, vec![1], Field::Operand)));
    }

    #[test]
    fn timer_in_ob_creates_instance_db() {
        let mut p = example_project();
        let id = main_id(&p);
        let mut st = LadderState { sel: Some(Sel { net: 2, target: Target::Rung }), ..Default::default() };
        apply(&mut p, id, &mut st, Action::Insert(Template::Box(BoxKind::Ton)), &mut ctx());
        let db = p.block_by_name("IEC_Timer_0_DB").expect("instance DB created");
        assert!(matches!(&db.kind, BlockKind::Db(DataBlock::Instance { fb, .. }) if fb == "TON"));
    }

    #[test]
    fn timer_in_fb_creates_static_multi_instance() {
        let mut p = example_project();
        let id = p.block_by_name("Conveyor").unwrap().id;
        let mut st = LadderState::default();
        apply(&mut p, id, &mut st, Action::Insert(Template::Box(BoxKind::Tof)), &mut ctx());
        let iface = &p.block(id).unwrap().code().unwrap().interface;
        assert!(iface.stat.iter().any(|v| v.name == "IEC_Timer_0" && v.data_type == "TOF"));
    }

    #[test]
    fn branch_then_delete() {
        let mut p = example_project();
        let id = main_id(&p);
        let mut st = LadderState { sel: Some(Sel { net: 2, target: Target::Elem(vec![0]) }), ..Default::default() };
        apply(&mut p, id, &mut st, Action::Branch, &mut ctx());
        assert_eq!(st.sel, Some(Sel { net: 2, target: Target::Branch(vec![0], 1) }));
        apply(&mut p, id, &mut st, Action::Insert(Template::Contact(ContactKind::No)), &mut ctx());
        assert!(matches!(networks(&p, id)[2].get(&[0, 1, 0]), Some(LadElem::Contact { .. })));
        st.editing = None;
        apply(&mut p, id, &mut st, Action::Delete, &mut ctx());
        // The branch keeps an empty bypass wire; delete it too and the group dissolves.
        st.sel = Some(Sel { net: 2, target: Target::Branch(vec![0], 1) });
        apply(&mut p, id, &mut st, Action::Delete, &mut ctx());
        assert!(matches!(networks(&p, id)[2].elements[0], LadElem::Contact { .. }));
    }

    #[test]
    fn call_pins_follow_interface_changes() {
        let mut p = example_project();
        let fb = p.block_by_name("Conveyor").unwrap().id;
        p.block_mut(fb).unwrap().code_mut().unwrap().interface.input.push(VarDecl::new("reset", "Bool"));
        let id = main_id(&p);
        sync_call_pins(&mut p, id);
        let LadElem::Box(b) = &networks(&p, id)[0].elements[0] else { panic!() };
        let names: Vec<&str> = b.pins.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["start", "stop", "reset", "run"]);
        assert_eq!(b.pins[0].operand, "\"Start\"");
    }

    #[test]
    fn example_has_no_operand_errors() {
        let p = example_project();
        for b in &p.blocks {
            if let Some(code) = b.code() {
                for m in operand_errors(&p, code) {
                    assert!(m.is_empty(), "{}: {m:?}", b.name);
                }
            }
        }
    }

    /// Draws the editor in a window without a screen, with these events.
    fn frame(ctx: &egui::Context, time: f64, p: &mut Project, id: Id, st: &mut LadderState, events: Vec<egui::Event>) -> Option<crate::app::Tab> {
        let mut ec = EditCtx::new(&[]);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 1000.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| show(ui, p, id, st, &mut ec));
        out.textures_delta.clear();
        ec.open
    }

    fn double_click(ctx: &egui::Context, time: f64, p: &mut Project, id: Id, st: &mut LadderState, pos: Pos2) -> Option<crate::app::Tab> {
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut open = frame(ctx, time, p, id, st, vec![egui::Event::PointerMoved(pos)]);
        for (i, pressed) in [true, false, true, false].into_iter().enumerate() {
            open = frame(ctx, time + 0.03 * (i + 1) as f64, p, id, st, vec![button(pressed)]).or(open);
        }
        open
    }

    #[test]
    fn double_click_on_a_call_opens_its_block() {
        let mut p = example_project();
        let id = main_id(&p);
        let fb = p.block_by_name("Conveyor").unwrap().id;
        let (ctx, mut st) = (egui::Context::default(), LadderState::default());
        for t in 0..3 {
            frame(&ctx, t as f64, &mut p, id, &mut st, vec![]);
        }
        // Down the middle of the first network, which holds the call.
        let mut opened = None;
        let mut t = 10.0;
        'search: for x in (100..500).step_by(50) {
            for y in (100..260).step_by(12) {
                opened = double_click(&ctx, t, &mut p, id, &mut st, Pos2::new(x as f32, y as f32));
                t += 5.0;
                if opened.is_some() {
                    break 'search;
                }
            }
        }
        assert_eq!(opened, Some(crate::app::Tab::Block(fb)));
        assert_eq!(st.editing, None);
    }

    fn key(key: Key) -> Vec<egui::Event> {
        [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE }).to_vec()
    }

    #[test]
    fn tab_goes_down_through_structures() {
        let mut p = example_project();
        let mut udt = |name: &str, member: &str, ty: &str| {
            let id = p.add_udt(name);
            p.udt_mut(id).unwrap().members = vec![VarDecl::new("other", "Int"), VarDecl::new(member, ty)];
        };
        udt("Inner", "ready", "Bool");
        udt("Outer", "inner", "\"Inner\"");
        p.add_block("Deep", 60, BlockKind::Db(DataBlock::of_type("Outer")));
        let id = main_id(&p);
        let (ctx, mut st) = (egui::Context::default(), LadderState::default());
        let at = Sel { net: 2, target: Target::Rung };
        st.sel = Some(at);
        apply(&mut p, id, &mut st, Action::Insert(Template::Contact(ContactKind::No)), &mut EditCtx::new(&[]));
        let (net, path, _) = st.editing.clone().unwrap();
        let operand = |p: &Project| match networks(p, id)[net].get(&path) {
            Some(LadElem::Contact { operand, .. }) => operand.clone(),
            _ => panic!(),
        };
        let mut t = 0.0;
        let mut step = |p: &mut Project, st: &mut LadderState, events: Vec<egui::Event>| {
            for e in [events, vec![], vec![]] {
                t += 0.1;
                frame(&ctx, t, p, id, st, e);
            }
        };
        let text = |s: &str| vec![egui::Event::Text(s.into())];
        step(&mut p, &mut st, vec![]);
        step(&mut p, &mut st, text("deep"));
        step(&mut p, &mut st, key(Key::Tab));
        assert_eq!(operand(&p), "\"Deep\"");
        assert!(st.editing.is_some(), "a DB has members to go on with");
        // The cursor is at the end, and the field still has the focus.
        step(&mut p, &mut st, text(".in"));
        step(&mut p, &mut st, key(Key::Tab));
        assert_eq!(operand(&p), "\"Deep\".inner");
        step(&mut p, &mut st, text(".re"));
        step(&mut p, &mut st, key(Key::Tab));
        assert_eq!(operand(&p), "\"Deep\".inner.ready");
        assert!(st.editing.is_none(), "a Bool is the end");
    }

    #[test]
    fn enter_and_tab_accept_a_whole_structure() {
        for k in [Key::Enter, Key::Tab] {
            let mut p = example_project();
            let id = main_id(&p);
            let (ctx, mut st) = (egui::Context::default(), LadderState::default());
            st.sel = Some(Sel { net: 2, target: Target::Rung });
            apply(&mut p, id, &mut st, Action::Insert(Template::Contact(ContactKind::No)), &mut EditCtx::new(&[]));
            let (net, path, _) = st.editing.clone().unwrap();
            for (i, e) in [vec![], vec![egui::Event::Text("\"Data\"".into())], vec![], key(k), vec![]].into_iter().enumerate() {
                frame(&ctx, i as f64 * 0.1, &mut p, id, &mut st, e);
            }
            let Some(LadElem::Contact { operand, .. }) = networks(&p, id)[net].get(&path) else { panic!() };
            assert_eq!(operand, "\"Data\"");
            assert!(st.editing.is_none(), "{k:?}");
        }
    }

    #[test]
    fn call_boxes_have_room_for_names_and_operands() {
        let pin = |name: &str, dir, operand: &str| BoxPin { name: name.into(), dir, operand: operand.into() };
        let mut b = FuncBox::new(BoxKind::Call("Pump".into()));
        assert_eq!(box_body_w(&b), CALL_W);
        b.pins = vec![pin("Maximum_Speed_Setpoint", PinDir::In, "\"Plant\".line[2].motor.speed.high_limit"), pin("Actual_Speed_Feedback", PinDir::Out, "")];
        assert!(box_body_w(&b) > 43.0 * PIN_CHAR_W, "both names fit side by side");
        assert!(box_geom(&b, &offline_label).lm > text_w(&b.pins[0].operand));
        // Other boxes keep their size.
        assert_eq!(box_body_w(&FuncBox::new(BoxKind::Move)), BOX_W);
    }
}
