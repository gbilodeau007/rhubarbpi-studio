//! Compiler driver: types, memory allocation, block signatures, code generation for
//! every block, and the final program image.

use crate::codegen::{ConstVal, Gen};
use crate::ctypes::*;
use plc_core::address::{Address, Area};
use plc_core::types::{DataType, Elementary as E};
use plc_core::*;
use plc_vm::layout::*;
use plc_vm::{Function, Op, Program, StdFb, Task, TaskKind, Ty};
use std::cell::RefCell;
use std::collections::HashMap;

/// A compile error, located like the checker's diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    pub block: Option<Id>,
    /// "line 3, col 5", "Network 2", a variable name, or empty.
    pub detail: String,
    pub message: String,
}

/// Where in the source an instruction comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrcLoc {
    /// ST line (1-based).
    Line(u32),
    /// Ladder network (0-based).
    Network(u32),
}

/// A globally visible name: PLC tag or data block.
#[derive(Debug, Clone, PartialEq)]
pub struct Global {
    /// Bit address.
    pub addr: u32,
    pub ty: CType,
}

/// Where a block's local variable lives.
#[derive(Debug, Clone, PartialEq)]
pub enum Loc {
    /// In the FB instance, byte offset.
    Inst(u32),
    /// In the FB instance, holding a pointer (InOut).
    InstPtr(u32),
    /// In the call frame, byte offset.
    Frame(u32),
    /// In the call frame, holding a pointer (FC InOut).
    FramePtr(u32),
    Const(ConstVal),
}

#[derive(Debug, Clone, PartialEq)]
pub struct LocalVar {
    pub name: String,
    pub ty: CType,
    pub loc: Loc,
    pub section: Section,
}

/// Everything about a code block that callers and its own code need.
#[derive(Debug, Clone)]
pub struct BlockInfo {
    pub id: Id,
    pub name: String,
    pub ty: BlockType,
    pub func: u16,
    pub vars: Vec<LocalVar>,
    pub frame_size: u32,
    /// FC return value: type and frame offset.
    pub ret: Option<(CType, u32)>,
    /// FB: layout id of its instance data.
    pub layout: Option<usize>,
}

impl BlockInfo {
    pub fn var(&self, name: &str) -> Option<&LocalVar> {
        self.vars.iter().find(|v| v.name.eq_ignore_ascii_case(name))
    }

    pub fn params(&self, s: Section) -> impl Iterator<Item = &LocalVar> {
        self.vars.iter().filter(move |v| v.section == s)
    }
}

/// An input of type HW_IO: block and parameter name, in lower case.
pub type HwParam = (String, String);

/// An IO address that a call gives to an HW_IO input.
#[derive(Debug, Clone, PartialEq)]
pub struct HwAddr {
    /// First byte in the inputs or outputs.
    pub byte: u32,
    /// For an address or tag: whether it is an output. A plain number is either.
    pub output: Option<bool>,
    /// The call, for error messages: block and place in it.
    pub block: Id,
    pub detail: String,
}

/// What a call gives to an HW_IO input.
#[derive(Debug, Clone, PartialEq)]
pub enum HwArg {
    Addr(HwAddr),
    /// The calling block's own HW_IO input, passed on.
    Param(HwParam),
}

/// All addresses that reach each HW_IO input, also through blocks that pass theirs on.
fn hw_addresses(calls: &[(HwParam, HwArg)]) -> HashMap<HwParam, Vec<HwAddr>> {
    let mut out: HashMap<HwParam, Vec<HwAddr>> = HashMap::new();
    for (param, _) in calls {
        if out.contains_key(param) {
            continue;
        }
        let mut found = Vec::new();
        let mut from = vec![param];
        let mut i = 0;
        while i < from.len() {
            let at = from[i];
            for (_, arg) in calls.iter().filter(|(p, _)| p == at) {
                match arg {
                    HwArg::Addr(a) if !found.contains(a) => found.push(a.clone()),
                    HwArg::Param(p) if !from.contains(&p) => from.push(p),
                    _ => {}
                }
            }
            i += 1;
        }
        out.insert(param.clone(), found);
    }
    out
}

/// Global compile context shared by all blocks.
pub struct Cx<'p> {
    pub project: &'p Project,
    pub layouts: Vec<Layout>,
    pub udts: HashMap<String, usize>,
    pub globals: HashMap<String, Global>,
    pub blocks: HashMap<String, BlockInfo>,
    /// Byte address of the system tags, when the program uses them.
    pub system: Option<u32>,
    /// Byte address of the date and time tags, when the program uses them.
    pub clock: Option<u32>,
    /// What each call gives to HW_IO inputs, noted while generating code.
    pub hw_calls: RefCell<Vec<(HwParam, HwArg)>>,
    /// The addresses each HW_IO input can have, once all calls are known.
    pub hw_addrs: HashMap<HwParam, Vec<HwAddr>>,
}

impl Cx<'_> {
    pub fn block(&self, name: &str) -> Option<&BlockInfo> {
        self.blocks.get(&name.to_ascii_lowercase())
    }

    pub fn global(&self, name: &str) -> Option<&Global> {
        self.globals.get(&name.to_ascii_lowercase())
    }

    pub fn type_name(&self, t: &CType) -> String {
        t.name(&self.layouts)
    }

    /// Resolves a declared type.
    pub fn resolve(&self, t: &DataType) -> Result<CType, String> {
        Ok(match t {
            DataType::Elementary(E::String) => return Err("String is not supported yet".into()),
            DataType::Elementary(E::HwIo) => return Err(plc_core::validate::HW_IO_PLACE.into()),
            DataType::Elementary(e) => CType::Elem(*e),
            DataType::Array { lo, hi, elem } => {
                let lo = i32::try_from(*lo).map_err(|_| "array bound too large")?;
                let hi = i32::try_from(*hi).map_err(|_| "array bound too large")?;
                if (hi as i64 - lo as i64) > 65_535 {
                    return Err("array has more than 65536 elements".into());
                }
                CType::Array { lo, hi, elem: Box::new(self.resolve(elem)?) }
            }
            DataType::Named(n) => {
                if let Some(id) = self.udts.get(&n.to_ascii_lowercase()) {
                    CType::Struct(*id)
                } else if let Some(s) = StdFb::from_name(n) {
                    CType::Fb(FbKind::Std(s))
                } else if let Some(b) = self.block(n).filter(|b| b.ty == BlockType::Fb) {
                    CType::Fb(FbKind::User(b.layout.unwrap()))
                } else {
                    return Err(format!("unknown type \"{n}\""));
                }
            }
        })
    }

    pub fn resolve_text(&self, t: &str) -> Result<CType, String> {
        let dt: DataType = t.parse().map_err(|e: types::TypeParseError| e.to_string())?;
        self.resolve(&dt)
    }

    /// Resolves the type of a variable in a section of a block (or in a UDT or DB).
    fn resolve_in(&self, t: &str, section: Option<Section>) -> Result<CType, String> {
        if section == Some(Section::Input) && t.parse() == Ok(DataType::Elementary(E::HwIo)) {
            return Ok(CType::Elem(E::HwIo));
        }
        self.resolve_text(t)
    }
}

/// Monitoring information: where things are, for the IDE.
#[derive(Debug, Clone, Default)]
pub struct DebugInfo {
    /// Function index → block id.
    pub func_blocks: Vec<Id>,
    /// (first pc, block, location), sorted by pc.
    pub pc_map: Vec<(u32, Id, SrcLoc)>,
    /// (block, network, element path) → trace slot holding the power after the element.
    pub traces: HashMap<(Id, usize, Vec<usize>), u32>,
}

impl DebugInfo {
    /// Source location of an instruction, for runtime fault messages.
    pub fn locate(&self, pc: u32) -> Option<(Id, SrcLoc)> {
        let i = self.pc_map.partition_point(|(p, _, _)| *p <= pc);
        i.checked_sub(1).map(|i| (self.pc_map[i].1, self.pc_map[i].2))
    }
}

/// A compiled project.
pub struct Compiled {
    pub program: Program,
    pub debug: DebugInfo,
    /// Kept for monitoring: resolving operands to memory locations.
    pub layouts: Vec<Layout>,
    pub udts: HashMap<String, usize>,
    pub globals: HashMap<String, Global>,
    pub blocks: HashMap<String, BlockInfo>,
}

pub fn compile(p: &Project) -> Result<Compiled, Vec<CompileError>> {
    let mut errors = Vec::new();
    let mut cx = Cx { project: p, layouts: Vec::new(), udts: HashMap::new(), globals: HashMap::new(), blocks: HashMap::new(), system: None, clock: None, hw_calls: RefCell::default(), hw_addrs: HashMap::new() };

    // ---- 1. Layout ids for UDTs and FBs, so types can refer to each other. --------
    for u in &p.udts {
        let id = cx.layouts.len();
        cx.layouts.push(Layout { name: u.name.clone(), kind: LayoutKind::Udt, fields: vec![], size: 0, align: 1 });
        cx.udts.insert(u.name.to_ascii_lowercase(), id);
    }
    let code_blocks: Vec<&Block> = p.blocks.iter().filter(|b| b.code().is_some()).collect();
    for (func, b) in code_blocks.iter().enumerate() {
        let layout = (b.block_type() == BlockType::Fb).then(|| {
            cx.layouts.push(Layout { name: b.name.clone(), kind: LayoutKind::Fb, fields: vec![], size: 0, align: 1 });
            cx.layouts.len() - 1
        });
        cx.blocks.insert(
            b.name.to_ascii_lowercase(),
            BlockInfo { id: b.id, name: b.name.clone(), ty: b.block_type(), func: func as u16, vars: vec![], frame_size: 0, ret: None, layout },
        );
    }

    // ---- 2. Compute UDT and FB layouts (recursively, detecting cycles). -----------
    let mut state = vec![0u8; cx.layouts.len()]; // 0 = todo, 1 = in progress, 2 = done
    for id in 0..cx.layouts.len() {
        if let Err(e) = layout_of(&mut cx, id, &mut state) {
            errors.push(e);
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    // ---- 3. Memory: tags and data blocks. -----------------------------------------
    let mut image = vec![0u8; DB_START as usize];
    let mut retain: Vec<(u32, u32)> = Vec::new();
    for t in &p.tags {
        let err = |m: String| CompileError { block: None, detail: format!("tag '{}'", t.name), message: m };
        let ty = match cx.resolve_text(&t.data_type) {
            Ok(ty) => ty,
            Err(m) => {
                errors.push(err(m));
                continue;
            }
        };
        match tag_address(&t.address) {
            Ok(addr) => {
                if t.retain {
                    let (s, _) = size_align(&ty, &cx.layouts);
                    retain.push((addr / 8, addr / 8 + s.max(1)));
                }
                cx.globals.insert(t.name.to_ascii_lowercase(), Global { addr, ty });
            }
            Err(m) => errors.push(err(m)),
        }
    }
    let mut next = DB_START;
    let mut dbs: Vec<(&Block, u32, CType)> = Vec::new();
    for b in &p.blocks {
        let BlockKind::Db(db) = &b.kind else { continue };
        let err = |m: String| CompileError { block: Some(b.id), detail: String::new(), message: m };
        let ty = match db {
            DataBlock::Global { vars } => {
                let decls: Vec<(&VarDecl, Option<Section>)> = vars.iter().map(|v| (v, None)).collect();
                match struct_fields(&cx, &decls) {
                    Ok((fields, size, align)) => {
                        cx.layouts.push(Layout { name: b.name.clone(), kind: LayoutKind::Db, fields, size, align });
                        CType::Struct(cx.layouts.len() - 1)
                    }
                    Err(m) => {
                        errors.push(err(m));
                        continue;
                    }
                }
            }
            DataBlock::OfType { udt, .. } => match cx.udts.get(&udt.to_ascii_lowercase()) {
                Some(id) => CType::Struct(*id),
                None => {
                    errors.push(err(format!("\"{udt}\" is not a data type")));
                    continue;
                }
            },
            DataBlock::Instance { fb, .. } => match cx.resolve(&DataType::Named(fb.clone())) {
                Ok(t @ CType::Fb(_)) => t,
                _ => {
                    errors.push(err(format!("\"{fb}\" is not a function block")));
                    continue;
                }
            },
        };
        let (size, _) = size_align(&ty, &cx.layouts);
        let at = align_up(next, 8);
        next = at + size.max(1);
        cx.globals.insert(b.name.to_ascii_lowercase(), Global { addr: bits(at), ty: ty.clone() });
        dbs.push((b, at, ty));
    }
    // The system tags (always on/off, clocks), refreshed at the start of every OB.
    if plc_core::system::used_in(p) {
        let at = align_up(next, 8);
        next = at + StdFb::System.size();
        for (i, t) in plc_core::system::SYSTEM_TAGS.iter().enumerate().filter(|(_, t)| t.clock.is_none()) {
            cx.globals.insert(t.name.to_ascii_lowercase(), Global { addr: bits(at + i as u32), ty: CType::BOOL });
        }
        cx.system = Some(at);
    }
    // The date and time tags, refreshed from the wall clock at the start of every OB.
    if plc_core::system::clock_used_in(p) {
        let at = align_up(next, 8);
        next = at + StdFb::Clock.size();
        for t in plc_core::system::SYSTEM_TAGS.iter() {
            let Some(off) = t.clock else { continue };
            let ty = CType::Elem(plc_core::types::Elementary::parse(t.data_type).unwrap());
            cx.globals.insert(t.name.to_ascii_lowercase(), Global { addr: bits(at + off), ty });
        }
        cx.clock = Some(at);
    }
    let stack_base = align_up(next, 8);
    image.resize(stack_base as usize, 0);
    if let Some(at) = cx.clock {
        // The time zone, read by the clock block.
        use plc_vm::stdfb::{CLOCK_DST, CLOCK_OFFSET};
        let (at, c) = (at as usize, &p.clock);
        image[at + CLOCK_OFFSET as usize..][..4].copy_from_slice(&c.utc_offset_min.to_le_bytes());
        image[at + CLOCK_DST as usize] = dst_code(c.dst);
    }
    for (b, at, ty) in &dbs {
        write_init(&cx, &mut image, *at, ty, "", &mut errors);
        write_start_values(&cx, &mut image, b, *at, ty, &mut errors);
        let whole = matches!(&b.kind, BlockKind::Db(DataBlock::OfType { retain: true, .. }));
        collect_retain(&cx, *at, ty, whole, &mut retain);
    }

    // ---- 4. Block signatures (locals, frames). -------------------------------------
    for b in &code_blocks {
        if let Err(e) = signature(&mut cx, b) {
            errors.extend(e);
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    // ---- 5. Code. ------------------------------------------------------------------
    // COM_Read and COM_Write are planned for each address, so with HW_IO inputs all calls
    // must be known first: a first round of code generation finds them.
    if cx.blocks.values().any(|b| b.vars.iter().any(|v| v.ty == CType::Elem(E::HwIo))) {
        for b in &code_blocks {
            let info = cx.block(&b.name).unwrap().clone();
            let (mut code, mut debug, mut slots) = (Vec::new(), DebugInfo::default(), 0);
            // Errors are reported by the second round.
            let _ = Gen::new(&cx, &info, &mut code, &mut debug, &mut slots).body(&b.code().unwrap().body);
        }
        cx.hw_addrs = hw_addresses(&cx.hw_calls.take());
    }
    let mut code: Vec<Op> = Vec::new();
    let mut functions = Vec::new();
    let mut debug = DebugInfo { func_blocks: code_blocks.iter().map(|b| b.id).collect(), ..Default::default() };
    let mut trace_slots = 0u32;
    for b in &code_blocks {
        let info = cx.block(&b.name).unwrap().clone();
        let entry = code.len() as u32;
        let mut g = Gen::new(&cx, &info, &mut code, &mut debug, &mut trace_slots);
        let res = g.body(&b.code().unwrap().body);
        let frame_size = g.frame_size;
        match res {
            Ok(()) => {}
            Err(e) => {
                // Several transfers can find the same call's address wrong.
                for e in e {
                    if !errors.contains(&e) {
                        errors.push(e);
                    }
                }
            }
        }
        functions.push(Function { entry, frame_size: align_up(frame_size, 8) });
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    // ---- 6. Tasks. -----------------------------------------------------------------
    let mut tasks = Vec::new();
    for b in &code_blocks {
        if let BlockKind::Ob { event, .. } = &b.kind {
            let kind = match event {
                ObEvent::ProgramCycle => TaskKind::Cycle,
                ObEvent::Startup => TaskKind::Startup,
                ObEvent::CyclicInterrupt { interval_ms, phase_ms } => TaskKind::Cyclic { interval_ms: *interval_ms, phase_ms: *phase_ms },
            };
            tasks.push(Task { kind, func: cx.block(&b.name).unwrap().func, number: b.number });
        }
    }
    if !tasks.iter().any(|t| t.kind == TaskKind::Cycle) {
        errors.push(CompileError { block: None, detail: String::new(), message: "the program has no program-cycle OB".into() });
        return Err(errors);
    }

    debug.pc_map.sort_by_key(|e| e.0);
    let mem_size = stack_base + DEFAULT_STACK_SIZE;
    let program = Program { code, functions, tasks, init_image: image, retain, stack_base, mem_size, trace_slots };
    Ok(Compiled { program, debug, layouts: cx.layouts, udts: cx.udts, globals: cx.globals, blocks: cx.blocks })
}

/// Bit address of a tag address like `%I0.1` or `%MW10`, checked against the area size.
pub fn tag_address(s: &str) -> Result<u32, String> {
    let a: Address = s.parse().map_err(|e: plc_core::address::AddressParseError| e.to_string())?;
    let (start, size) = match a.area {
        Area::I => (I_START, I_SIZE),
        Area::Q => (Q_START, Q_SIZE),
        Area::M => (M_START, M_SIZE),
    };
    let r = a.byte_range();
    if r.end > size {
        return Err(format!("{a} is outside the {} area (0..{})", match a.area {
            Area::I => "input",
            Area::Q => "output",
            Area::M => "memory",
        }, size - 1));
    }
    Ok(match a.width {
        plc_core::address::Width::Bit(bit) => bits(start + a.byte) + bit as u32,
        _ => bits(start + a.byte),
    })
}

/// The type an absolute address has when used directly (`%MW10` is a Word).
pub fn address_type(s: &str) -> Option<CType> {
    let a: Address = s.parse().ok()?;
    Some(CType::Elem(match a.width {
        plc_core::address::Width::Bit(_) => E::Bool,
        plc_core::address::Width::Byte => E::Byte,
        plc_core::address::Width::Word => E::Word,
        plc_core::address::Width::DWord => E::DWord,
        plc_core::address::Width::LWord => E::LWord,
    }))
}

/// Lays out declarations as consecutive aligned fields.
fn struct_fields(cx: &Cx, decls: &[(&VarDecl, Option<Section>)]) -> Result<(Vec<Field>, u32, u32), String> {
    let mut fields = Vec::new();
    let mut off = 0u32;
    let mut align = 1u32;
    for (v, section) in decls {
        let is_ptr = *section == Some(Section::InOut);
        let ty = cx.resolve_in(&v.data_type, *section).map_err(|m| format!("'{}': {m}", v.name))?;
        let (s, a) = if is_ptr { (4, 4) } else { size_align(&ty, &cx.layouts) };
        off = align_up(off, a);
        fields.push(Field { name: v.name.clone(), ty, offset: off, section: *section, retain: v.retain, initial: v.initial.clone(), is_ptr });
        off += s;
        align = align.max(a);
    }
    Ok((fields, align_up(off.max(1), align), align))
}

fn layout_of(cx: &mut Cx, id: usize, state: &mut [u8]) -> Result<(), CompileError> {
    if state[id] == 2 {
        return Ok(());
    }
    let name = cx.layouts[id].name.clone();
    let kind = cx.layouts[id].kind;
    let (block_id, err_loc) = match kind {
        LayoutKind::Fb => (cx.block(&name).map(|b| b.id), None),
        _ => (None, cx.project.udt_by_name(&name).map(|u| u.id)),
    };
    let err = |m: String| CompileError { block: block_id, detail: err_loc.map_or(String::new(), |_| format!("type \"{name}\"")), message: m };
    if state[id] == 1 {
        return Err(err(format!("\"{name}\" contains itself")));
    }
    state[id] = 1;
    let decls: Vec<(VarDecl, Option<Section>)> = match kind {
        LayoutKind::Udt => cx.project.udt_by_name(&name).unwrap().members.iter().map(|m| (m.clone(), None)).collect(),
        _ => {
            let iface = &cx.project.block_by_name(&name).unwrap().code().unwrap().interface;
            [Section::Input, Section::Output, Section::InOut, Section::Static]
                .into_iter()
                .flat_map(|s| iface.section(s).iter().map(move |v| (v.clone(), Some(s))))
                .collect()
        }
    };
    // Lay out what the members refer to first.
    for (v, _) in &decls {
        if let Ok(dt) = v.data_type.parse::<DataType>() {
            let mut inner = &dt;
            while let DataType::Array { elem, .. } = inner {
                inner = elem;
            }
            if let DataType::Named(n) = inner {
                let dep = cx.udts.get(&n.to_ascii_lowercase()).copied().or_else(|| cx.block(n).and_then(|b| b.layout));
                if let Some(dep) = dep {
                    layout_of(cx, dep, state)?;
                }
            }
        }
    }
    let refs: Vec<(&VarDecl, Option<Section>)> = decls.iter().map(|(v, s)| (v, *s)).collect();
    let (fields, size, align) = struct_fields(cx, &refs).map_err(err)?;
    let l = &mut cx.layouts[id];
    l.fields = fields;
    l.size = size;
    l.align = align;
    state[id] = 2;
    Ok(())
}

/// Builds a code block's local variable table and frame layout.
fn signature(cx: &mut Cx, b: &Block) -> Result<(), Vec<CompileError>> {
    let code = b.code().unwrap();
    let mut info = cx.block(&b.name).unwrap().clone();
    let mut errors = Vec::new();
    let mut frame = 0u32;
    let mut alloc = |size: u32, align: u32| {
        frame = align_up(frame, align);
        let at = frame;
        frame += size;
        at
    };
    let ty = b.block_type();
    for s in Section::ALL {
        if !s.allowed_in(ty) {
            continue;
        }
        for v in code.interface.section(s) {
            let err = |m: String| CompileError { block: Some(b.id), detail: format!("{} '{}'", s.label(), v.name), message: m };
            let vty = match cx.resolve_in(&v.data_type, Some(s)) {
                Ok(t) => t,
                Err(m) => {
                    errors.push(err(m));
                    continue;
                }
            };
            let loc = match (ty, s) {
                (_, Section::Constant) => match crate::codegen::const_value(&v.initial, &vty) {
                    Ok(c) => Loc::Const(c),
                    Err(m) => {
                        errors.push(err(m));
                        continue;
                    }
                },
                (BlockType::Fb, Section::Input | Section::Output | Section::InOut | Section::Static) => {
                    let f = cx.layouts[info.layout.unwrap()].field(&v.name).unwrap();
                    if f.is_ptr { Loc::InstPtr(f.offset) } else { Loc::Inst(f.offset) }
                }
                // FC outputs and in/outs, and structured inputs, are passed by reference.
                (_, Section::InOut | Section::Output) => Loc::FramePtr(alloc(4, 4)),
                (_, Section::Input) if vty.vm_ty().is_none() => Loc::FramePtr(alloc(4, 4)),
                _ => {
                    if matches!(vty, CType::Fb(_)) {
                        errors.push(err("function block instances are only allowed in the Static section of an FB".into()));
                        continue;
                    }
                    let (sz, al) = size_align(&vty, &cx.layouts);
                    Loc::Frame(alloc(sz, al))
                }
            };
            info.vars.push(LocalVar { name: v.name.clone(), ty: vty, loc, section: s });
        }
    }
    if ty == BlockType::Fc {
        let rt = code.interface.return_type.trim();
        if !rt.is_empty() && !rt.eq_ignore_ascii_case("void") {
            match cx.resolve_text(rt) {
                Ok(t) if t.vm_ty().is_some() => {
                    let n = t.vm_ty().unwrap().bytes();
                    info.ret = Some((t, alloc(n, n)));
                }
                Ok(_) => errors.push(CompileError { block: Some(b.id), detail: "Return".into(), message: "the return type must be elementary".into() }),
                Err(m) => errors.push(CompileError { block: Some(b.id), detail: "Return".into(), message: m }),
            }
        }
    }
    info.frame_size = frame;
    cx.blocks.insert(b.name.to_ascii_lowercase(), info);
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

/// Writes initial values for a value of type `ty` at byte `at`.
fn write_init(cx: &Cx, image: &mut [u8], at: u32, ty: &CType, initial: &str, errors: &mut Vec<CompileError>) {
    match ty {
        CType::Array { lo, hi, elem } => {
            let st = stride(elem, &cx.layouts);
            for i in 0..=(hi - lo) as u32 {
                write_init(cx, image, at + i * st, elem, initial, errors);
            }
        }
        CType::Struct(id) | CType::Fb(FbKind::User(id)) => {
            for f in &cx.layouts[*id].fields {
                if !f.is_ptr {
                    write_init(cx, image, at + f.offset, &f.ty, &f.initial, errors);
                }
            }
        }
        // Technology objects start with their default configuration.
        CType::Fb(FbKind::Std(s)) => {
            if let Some(t) = plc_core::tpo::TpoType::from_fb(s.name()) {
                for prm in t.params() {
                    let (_, fty, off, _) = s.field(prm.name).expect("TPO parameters match the VM layout");
                    let _ = write_value(image, at + off, &crate::ctypes::std_field_type(*s, fty), prm.default);
                }
            }
        }
        _ => {
            if initial.trim().is_empty() {
                return;
            }
            if let Err(m) = write_value(image, at, ty, initial) {
                errors.push(CompileError { block: None, detail: format!("initial value '{initial}'"), message: m });
            }
        }
    }
}

/// Writes the constant `text` of scalar type `ty` at byte `at`.
fn write_value(image: &mut [u8], at: u32, ty: &CType, text: &str) -> Result<(), String> {
    let c = crate::codegen::const_value(text, ty)?;
    let vt = ty.vm_ty().ok_or("not a simple value")?;
    let raw: u64 = match c {
        ConstVal::Int(v) => v as u64,
        ConstVal::Real(v) => if vt == Ty::F32 { (v as f32).to_bits() as u64 } else { v.to_bits() },
        ConstVal::Bool(v) => v as u64,
    };
    for i in 0..vt.bytes() {
        image[(at + i) as usize] = (raw >> (8 * i)) as u8;
    }
    Ok(())
}

/// Applies the start values of an instance DB, or a DB of a data type, over the initial
/// values of its FB or type.
fn write_start_values(cx: &Cx, image: &mut [u8], b: &Block, at: u32, ty: &CType, errors: &mut Vec<CompileError>) {
    let start = match &b.kind {
        BlockKind::Db(DataBlock::Instance { start, .. } | DataBlock::OfType { start, .. }) => start,
        _ => return,
    };
    for sv in start {
        let field = match ty {
            CType::Fb(FbKind::Std(s)) => s.field(&sv.name).map(|(_, t, off, _)| (crate::ctypes::std_field_type(*s, t), off)),
            CType::Fb(FbKind::User(id)) => cx.layouts[*id].field(&sv.name).filter(|f| !f.is_ptr).map(|f| (f.ty.clone(), f.offset)),
            CType::Struct(id) => match cx.layouts[*id].field(&sv.name) {
                Some(f) => Some((f.ty.clone(), f.offset)),
                // Left over from a member the type no longer has (the checker warns).
                None => continue,
            },
            _ => None,
        };
        let err = |m: String| CompileError { block: Some(b.id), detail: format!("start value of {}", sv.name), message: m };
        match field {
            Some((fty, off)) if fty.vm_ty().is_some() => {
                if let Err(m) = write_value(image, at + off, &fty, &sv.value) {
                    errors.push(err(m));
                }
            }
            Some(_) => errors.push(err("only simple values can have a start value".into())),
            None => errors.push(err(format!("\"{}\" has no variable '{}'", b.name, sv.name))),
        }
    }
}

/// Collects byte ranges of retentive variables inside a value at `at`.
fn collect_retain(cx: &Cx, at: u32, ty: &CType, retained: bool, out: &mut Vec<(u32, u32)>) {
    if retained {
        let (s, _) = size_align(ty, &cx.layouts);
        out.push((at, at + s));
        return;
    }
    match ty {
        CType::Struct(id) | CType::Fb(FbKind::User(id)) => {
            for f in &cx.layouts[*id].fields {
                collect_retain(cx, at + f.offset, &f.ty, f.retain, out);
            }
        }
        CType::Array { lo, hi, elem } => {
            if matches!(**elem, CType::Struct(_) | CType::Fb(FbKind::User(_))) {
                let st = stride(elem, &cx.layouts);
                for i in 0..=(hi - lo) as u32 {
                    collect_retain(cx, at + i * st, elem, false, out);
                }
            }
        }
        _ => {}
    }
}

impl Compiled {
    /// Resolves an operand (`"Motor"`, `"Data".motors[2].speed`, `%MW10`, or `#x` with a
    /// local context of an FB name and instance bit address) to a bit address and type,
    /// for monitoring.
    pub fn resolve(&self, text: &str, local: Option<(&str, u32)>) -> Result<(u32, CType), String> {
        use crate::ast::{Access, ExprKind, Root};
        let e = crate::parser::parse_expr(text).map_err(|e| e.message)?;
        let ExprKind::Var(v) = e.kind else { return Err("not a variable".into()) };
        let local_var = |n: &str| -> Option<Result<(u32, CType), String>> {
            let (block, inst) = local?;
            let b = self.blocks.get(&block.to_ascii_lowercase())?;
            let lv = b.var(n)?;
            Some(match lv.loc {
                Loc::Inst(o) => Ok((inst + bits(o), lv.ty.clone())),
                _ => Err(format!("#{n} is only visible while the block runs")),
            })
        };
        let global = |n: &str| self.globals.get(&n.to_ascii_lowercase()).map(|g| (g.addr, g.ty.clone()));
        if let Root::Global(n) | Root::Bare(n) = &v.root
            && plc_core::system::system_tag(n).is_some()
            && global(n).is_none()
        {
            return Err(format!("{n} is a system tag; the program doesn't use it, so it isn't updated"));
        }
        let (mut addr, mut ty) = match &v.root {
            Root::Local(n) => local_var(n).ok_or_else(|| format!("#{n} is not declared"))??,
            Root::Bare(n) => match local_var(n) {
                Some(r) => r?,
                None => global(n).ok_or_else(|| format!("unknown name '{n}'"))?,
            },
            Root::Global(n) => global(n).ok_or_else(|| format!("unknown tag or data block \"{n}\""))?,
            Root::Address(a) => (tag_address(a)?, address_type(a).unwrap()),
        };
        for a in &v.path {
            match (a, &ty) {
                (Access::Member(m), CType::Struct(id) | CType::Fb(FbKind::User(id))) => {
                    let f = self.layouts[*id].field(m).ok_or_else(|| format!("no member '{m}'"))?;
                    if f.is_ptr {
                        return Err(format!("{m} is an in/out reference"));
                    }
                    addr += bits(f.offset);
                    ty = f.ty.clone();
                }
                (Access::Member(m), CType::Fb(FbKind::Std(s))) => {
                    let (_, t, off, _) = s.field(m).ok_or_else(|| format!("no parameter '{m}'"))?;
                    addr += bits(off);
                    ty = crate::ctypes::std_field_type(*s, t);
                }
                (Access::Index(i), CType::Array { lo, hi, elem }) => {
                    let ExprKind::Int(i, _) = i.kind else { return Err("only constant indexes can be watched".into()) };
                    if i < *lo as i128 || i > *hi as i128 {
                        return Err(format!("index {i} is outside {lo}..{hi}"));
                    }
                    addr += bits(stride(elem, &self.layouts)) * (i - *lo as i128) as u32;
                    ty = (**elem).clone();
                }
                _ => return Err(format!("{} has no such member or index", ty.name(&self.layouts))),
            }
        }
        Ok((addr, ty))
    }
}

/// The TPO_NeoPixel instance DB whose Pin start value is `gpio`.
pub fn neopixel_for(p: &Project, gpio: u8) -> Option<String> {
    p.neopixels_on(gpio).first().map(|b| b.name.clone())
}

/// The serial port with TX on `gpio`: its TPO_Serial's settings, and where its send
/// and receive DBs are.
fn serial_point(p: &Project, c: &Compiled, gpio: u8, rx: u8) -> Result<plc_vm::image::IoPoint, String> {
    use plc_vm::serial::{Line, NO_DB};
    let err = |m: String| format!("GPIO{gpio}: {m}");
    let obj = p.serials_on(gpio).into_iter().next().ok_or_else(|| err(format!("no TPO_Serial has Pin = {gpio}")))?;
    let base = c.globals.get(&obj.name.to_ascii_lowercase()).ok_or_else(|| err(format!("\"{}\" is not compiled", obj.name)))?.addr;
    // The settings as the program starts with them.
    let value = |name: &str| -> i64 {
        let Some((_, ty, off, _)) = StdFb::Serial.field(name) else { return 0 };
        let at = (base / 8 + off) as usize;
        let bytes = |n: usize| c.program.init_image.get(at..at + n).map_or(0, |b| b.iter().rev().fold(0i64, |a, x| a << 8 | *x as i64));
        match ty {
            plc_vm::Ty::I16 => bytes(2) as i16 as i64,
            _ => bytes(4) as i32 as i64,
        }
    };
    let words = value("Words");
    if !(1..=plc_core::io::MAX_SERIAL_WORDS).contains(&words) {
        return Err(err(format!("\"{}\".Words must be 1 to 50", obj.name)));
    }
    let db = |setting: &str| -> Result<u32, String> {
        let n = value(setting);
        if n == 0 {
            return Ok(NO_DB);
        }
        let b = p.db_by_number(n).filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.is_global()));
        let b = b.ok_or_else(|| err(format!("\"{}\".{setting}: DB{n} is not a global DB", obj.name)))?;
        let g = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err(format!("DB{n} is not compiled")))?;
        let (size, _) = size_align(&g.ty, &c.layouts);
        if size < 2 * words as u32 {
            return Err(err(format!("\"{}\" (DB{n}) has {size} bytes; {words} words need {}", b.name, 2 * words)));
        }
        Ok(g.addr)
    };
    let line = Line {
        baud: value("Baud").clamp(300, 921_600) as u32,
        data_bits: value("DataBits").clamp(7, 8) as u8,
        parity: value("Parity").clamp(0, 2) as u8,
        stop_bits: value("StopBits").clamp(1, 2) as u8,
        words: words as u8,
        check: value("Checksum").clamp(0, 2) as u8,
        send: db("SendDB")?,
        recv: db("RecvDB")?,
    };
    Ok(plc_vm::image::IoPoint { gpio, kind: plc_vm::image::IoKind::Serial { rx, line }, addr: base })
}

/// An integer setting of a TPO instance at bit address `base`, as the program starts.
fn start_int(c: &Compiled, fb: StdFb, base: u32, name: &str) -> i64 {
    let Some((_, ty, off, _)) = fb.field(name) else { return 0 };
    let at = (base / 8 + off) as usize;
    let bytes = |n: usize| c.program.init_image.get(at..at + n).map_or(0, |b| b.iter().rev().fold(0i64, |a, x| a << 8 | *x as i64));
    match ty {
        plc_vm::Ty::I16 => bytes(2) as i16 as i64,
        _ => bytes(4) as i32 as i64,
    }
}

/// The program's web server: its settings and the tags on its page, resolved.
fn web_server(p: &Project, c: &Compiled) -> Result<Option<plc_vm::web::WebServer>, String> {
    use plc_vm::web::{WebServer, WebTag};
    let Some(b) = p.web_servers().into_iter().next() else { return Ok(None) };
    let err = |m: String| format!("\"{}\": {m}", b.name);
    let base = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
    let BlockKind::Db(db) = &b.kind else { return Ok(None) };
    let empty = plc_core::project::WebPage::default();
    let page = db.web().unwrap_or(&empty);
    let mut tags = Vec::new();
    for t in &page.tags {
        let (addr, ty) = c.resolve(t.operand.trim(), None).map_err(|e| err(format!("tag {}: {e}", t.operand.trim())))?;
        let vm_ty = ty.vm_ty().filter(|_| !matches!(ty, CType::AnyInt | CType::AnyReal));
        let vm_ty = vm_ty.ok_or_else(|| err(format!("tag {} is a {}, not a single value", t.operand.trim(), ty.name(&c.layouts))))?;
        tags.push(WebTag { name: t.shown_name(), type_name: ty.name(&c.layouts), ty: vm_ty, addr, writable: t.writable });
    }
    let port = start_int(c, StdFb::WebServer, base, "Port");
    let pin = start_int(c, StdFb::WebServer, base, "PinCode");
    Ok(Some(WebServer {
        addr: base,
        port: u16::try_from(port).ok().filter(|p| *p != 0).ok_or_else(|| err(format!("Port {port} must be 1 to 65535")))?,
        pin: u32::try_from(pin).ok().filter(|p| *p <= 99_999_999).ok_or_else(|| err(format!("PinCode {pin} must be 0 to 99999999")))?,
        ssid: if p.device.has_wifi_chip() { page.ssid.trim().to_string() } else { String::new() },
        password: if p.device.has_wifi_chip() { page.password.clone() } else { String::new() },
        tags,
        fixed_ip: match page.fixed_ip.as_ref().filter(|_| p.device.has_wifi_chip()) {
            Some(f) => {
                let (address, prefix, gateway, dns) = f.parse().map_err(|e| err(format!("fixed IP: {e}")))?;
                Some(plc_vm::web::FixedIp { address, prefix, gateway, dns })
            }
            None => None,
        },
    }))
}

/// The program's OPC UA server: its settings and its tags, resolved.
fn opcua_server(p: &Project, c: &Compiled) -> Result<Option<plc_vm::opcua::OpcUaServer>, String> {
    use plc_vm::web::WebTag;
    let Some(b) = p.opcua_servers().into_iter().next() else { return Ok(None) };
    let err = |m: String| format!("\"{}\": {m}", b.name);
    let base = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
    let BlockKind::Db(db) = &b.kind else { return Ok(None) };
    let empty = plc_core::project::OpcUaSettings::default();
    let cfg = db.opcua().unwrap_or(&empty);
    let mut tags = Vec::new();
    for t in &cfg.tags {
        let (addr, ty) = c.resolve(t.operand.trim(), None).map_err(|e| err(format!("tag {}: {e}", t.operand.trim())))?;
        let vm_ty = ty.vm_ty().filter(|_| !matches!(ty, CType::AnyInt | CType::AnyReal));
        let vm_ty = vm_ty.ok_or_else(|| err(format!("tag {} is a {}, not a single value", t.operand.trim(), ty.name(&c.layouts))))?;
        tags.push(WebTag { name: t.shown_name(), type_name: ty.name(&c.layouts), ty: vm_ty, addr, writable: t.writable });
    }
    let port = start_int(c, StdFb::OpcUa, base, "Port");
    let security = start_int(c, StdFb::OpcUa, base, "Security");
    Ok(Some(plc_vm::opcua::OpcUaServer {
        addr: base,
        port: u16::try_from(port).ok().filter(|p| *p != 0).ok_or_else(|| err(format!("Port {port} must be 1 to 65535")))?,
        security: u8::try_from(security).ok().filter(|s| *s <= 1).ok_or_else(|| err(format!("Security {security} must be 0 or 1")))?,
        user: cfg.user.trim().to_string(),
        password: cfg.password.clone(),
        tags,
    }))
}

/// One value in memory, for Modbus word order: its byte address, its size, and
/// whether it is a Bool (a byte, bit 0, outside the I/Q/M areas).
#[derive(Debug, Clone, Copy)]
struct Leaf {
    at: u32,
    size: u32,
    bool: bool,
    real: bool,
}

/// The elementary values of a type placed at byte `base`.
fn leaves(ty: &CType, layouts: &[Layout], base: u32, out: &mut Vec<Leaf>) {
    match ty {
        CType::Elem(_) => {
            if let Some(t) = ty.vm_ty() {
                out.push(Leaf { at: base, size: t.bytes(), bool: t == Ty::Bool, real: t == Ty::F32 });
            }
        }
        CType::Array { lo, hi, elem } => {
            let st = stride(elem, layouts);
            for i in 0..=(hi - lo) as u32 {
                leaves(elem, layouts, base + i * st, out);
            }
        }
        CType::Struct(id) | CType::Fb(FbKind::User(id)) => {
            for f in &layouts[*id].fields {
                if f.is_ptr {
                    out.push(Leaf { at: base + f.offset, size: 4, bool: false, real: false });
                } else {
                    leaves(&f.ty, layouts, base + f.offset, out);
                }
            }
        }
        CType::Fb(FbKind::Std(fb)) => {
            for &(_, t, off, _) in fb.fields() {
                out.push(Leaf { at: base + off, size: t.bytes(), bool: t == Ty::Bool, real: t == Ty::F32 });
            }
        }
        CType::AnyInt | CType::AnyReal => {}
    }
}

/// The memory area holding byte `byte`, as (first byte, end byte), with its values:
/// the PLC tags placed in an I/Q/M area, or the members of a DB.
fn area_of(p: &Project, c: &Compiled, byte: u32) -> Option<(u32, u32, Vec<Leaf>)> {
    let mut out = Vec::new();
    for (start, size) in [(I_START, I_SIZE), (Q_START, Q_SIZE), (M_START, M_SIZE)] {
        if (start..start + size).contains(&byte) {
            for t in &p.tags {
                if let Some(g) = c.globals.get(&t.name.to_ascii_lowercase())
                    && g.addr % 8 == 0
                    && (start..start + size).contains(&(g.addr / 8))
                {
                    leaves(&g.ty, &c.layouts, g.addr / 8, &mut out);
                }
            }
            return Some((start, start + size, out));
        }
    }
    let g = c.globals.values().filter(|g| g.addr >= bits(DB_START) && g.addr % 8 == 0).find(|g| {
        let at = g.addr / 8;
        (at..at + size_align(&g.ty, &c.layouts).0).contains(&byte)
    })?;
    let at = g.addr / 8;
    leaves(&g.ty, &c.layouts, at, &mut out);
    Some((at, at + size_align(&g.ty, &c.layouts).0, out))
}

/// The 32- and 64-bit values lying wholly in the bytes `lo..hi`, as register spans
/// counted from `lo` (overlapping ones, from tags that share memory, left out).
fn spans_in(values: &[Leaf], lo: u32, hi: u32) -> Vec<plc_vm::modbus::Span> {
    let mut v: Vec<&Leaf> = values.iter().filter(|l| matches!(l.size, 4 | 8) && l.at >= lo && l.at + l.size <= hi && (l.at - lo).is_multiple_of(2)).collect();
    v.sort_by_key(|l| l.at);
    let mut out: Vec<plc_vm::modbus::Span> = Vec::new();
    for l in v {
        let reg = (l.at - lo) / 2;
        if reg + l.size / 2 > 0x1_0000 {
            break;
        }
        if out.last().is_none_or(|s| s.0 as u32 + s.1 as u32 <= reg) {
            out.push((reg as u16, (l.size / 2) as u8));
        }
    }
    out
}

/// The program's Modbus server: its port and holding registers, resolved.
fn modbus_server(p: &Project, c: &Compiled) -> Result<Option<plc_vm::modbus::ModbusServer>, String> {
    let Some(b) = p.modbus_servers().into_iter().next() else { return Ok(None) };
    let err = |m: String| format!("\"{}\": {m}", b.name);
    let base = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
    let fb = StdFb::ModbusServer;
    let port = start_int(c, fb, base, "Port");
    let port = u16::try_from(port).ok().filter(|p| *p != 0).ok_or_else(|| err(format!("Port {port} must be 1 to 65535")))?;
    Ok(Some(modbus_area(p, c, fb, base, port).map_err(err)?))
}

/// What a Modbus server or RTU slave answers from.
fn modbus_area(p: &Project, c: &Compiled, fb: StdFb, base: u32, port: u16) -> Result<plc_vm::modbus::ModbusServer, String> {
    let hold_db = start_int(c, fb, base, "HoldDB");
    let hold = if hold_db == 0 {
        (M_START, M_SIZE)
    } else {
        let d = p.db_by_number(hold_db).filter(|d| matches!(&d.kind, BlockKind::Db(db) if db.is_global()));
        let d = d.ok_or_else(|| format!("HoldDB: DB{hold_db} is not a global DB"))?;
        let g = c.globals.get(&d.name.to_ascii_lowercase()).ok_or_else(|| format!("DB{hold_db} is not compiled"))?;
        (g.addr / 8, size_align(&g.ty, &c.layouts).0)
    };
    let (_, _, values) = area_of(p, c, hold.0).unwrap_or((0, 0, Vec::new()));
    Ok(plc_vm::modbus::ModbusServer {
        addr: base,
        port,
        hold,
        high_first: start_int(c, fb, base, "WordOrder") == 0,
        spans: spans_in(&values, hold.0, hold.0 + hold.1),
    })
}

/// The program's EtherNet/IP adapter: the areas of its two DBs, resolved.
pub fn enip_adapter(p: &Project, c: &Compiled) -> Result<Option<plc_vm::enip::Adapter>, String> {
    use plc_vm::enip::MAX_BYTES;
    let Some(b) = p.enip_adapters().into_iter().next() else { return Ok(None) };
    let err = |m: String| format!("\"{}\": {m}", b.name);
    let addr = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
    let area = |setting: &str| {
        let n = start_int(c, StdFb::EtherNetIp, addr, setting);
        if n == 0 {
            return Ok((0, 0));
        }
        let d = p.db_by_number(n).filter(|d| matches!(&d.kind, BlockKind::Db(db) if db.is_global()));
        let d = d.ok_or_else(|| err(format!("{setting}: DB{n} is not a global DB")))?;
        let g = c.globals.get(&d.name.to_ascii_lowercase()).ok_or_else(|| err(format!("DB{n} is not compiled")))?;
        let size = size_align(&g.ty, &c.layouts).0;
        if size > MAX_BYTES {
            return Err(err(format!("{setting}: \"{}\" (DB{n}) has {size} bytes; an EtherNet/IP connection takes at most {MAX_BYTES}", d.name)));
        }
        Ok((g.addr / 8, size))
    };
    Ok(Some(plc_vm::enip::Adapter { addr, send: area("SendDB")?, recv: area("RecvDB")? }))
}

/// The program's PROFINET device, and what its GSD file says of the data.
pub struct PnDevice {
    pub device: plc_vm::pndev::Device,
    pub send: Vec<PnValue>,
    pub recv: Vec<PnValue>,
}

/// One value of a DB on PROFINET.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PnValue {
    pub name: String,
    /// Its type in GSDML.
    pub data_type: &'static str,
    pub size: u32,
}

/// The program's PROFINET device: the areas of its two DBs, resolved.
pub fn pn_device(p: &Project, c: &Compiled) -> Result<Option<PnDevice>, String> {
    use plc_vm::pndev::{Data, Device, MAX_BYTES};
    let Some(b) = p.pn_device_objects().into_iter().next() else { return Ok(None) };
    let err = |m: String| format!("\"{}\": {m}", b.name);
    let addr = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
    let area = |setting: &str| {
        let n = start_int(c, StdFb::Profinet, addr, setting);
        if n == 0 {
            return Ok((Data::default(), Vec::new()));
        }
        let d = p.db_by_number(n).filter(|d| matches!(&d.kind, BlockKind::Db(db) if db.is_global()));
        let d = d.ok_or_else(|| err(format!("{setting}: DB{n} is not a global DB")))?;
        let g = c.globals.get(&d.name.to_ascii_lowercase()).ok_or_else(|| err(format!("DB{n} is not compiled")))?;
        let len = size_align(&g.ty, &c.layouts).0;
        if len > MAX_BYTES {
            return Err(err(format!("{setting}: \"{}\" (DB{n}) has {len} bytes; a PROFINET module takes at most {MAX_BYTES}", d.name)));
        }
        let mut found = Vec::new();
        pn_values(&g.ty, &c.layouts, 0, &d.name, &mut found);
        found.sort_by_key(|v| v.0);
        let swap = found.iter().filter(|(_, v)| v.size > 1).map(|(at, v)| (*at as u16, v.size as u8)).collect();
        // Every byte has to be described: also those between the values.
        let mut values = Vec::new();
        let mut at = 0;
        for (start, v) in found.into_iter().map(|(at, v)| (at, Some(v))).chain([(len, None)]) {
            values.extend((at..start).map(|_| PnValue { name: "(unused)".into(), data_type: "Unsigned8", size: 1 }));
            at = start + v.as_ref().map_or(0, |v| v.size);
            values.extend(v);
        }
        Ok((Data { at: g.addr / 8, len, swap }, values))
    };
    let default = plc_core::project::PnDeviceSettings::default();
    let cfg = match &b.kind {
        BlockKind::Db(db) => db.pn_device().unwrap_or(&default),
        _ => &default,
    };
    let ((send, sent), (recv, received)) = (area("SendDB")?, area("RecvDB")?);
    let device = Device {
        addr,
        interface: cfg.interface.trim().into(),
        station_name: cfg.station_name.clone(),
        product: cfg.product.trim().into(),
        vendor_id: cfg.vendor_id.unwrap_or(0),
        device_id: cfg.device_id.unwrap_or(0),
        send,
        recv,
    };
    Ok(Some(PnDevice { device, send: sent, recv: received }))
}

/// The elementary values of a type at byte `at`, named as in the program.
fn pn_values(ty: &CType, layouts: &[Layout], at: u32, name: &str, out: &mut Vec<(u32, PnValue)>) {
    let of = |t: Ty| match t {
        Ty::Bool | Ty::U8 => "Unsigned8",
        Ty::I8 => "Integer8",
        Ty::U16 => "Unsigned16",
        Ty::I16 => "Integer16",
        Ty::U32 => "Unsigned32",
        Ty::I32 => "Integer32",
        Ty::U64 => "Unsigned64",
        Ty::I64 => "Integer64",
        Ty::F32 => "Float32",
        Ty::F64 => "Float64",
    };
    let mut value = |at: u32, name: String, t: Ty| out.push((at, PnValue { name, data_type: of(t), size: t.bytes() }));
    match ty {
        CType::Elem(_) => {
            if let Some(t) = ty.vm_ty() {
                value(at, name.into(), t);
            }
        }
        CType::Array { lo, hi, elem } => {
            let st = stride(elem, layouts);
            for i in *lo..=*hi {
                pn_values(elem, layouts, at + (i - lo) as u32 * st, &format!("{name}[{i}]"), out);
            }
        }
        CType::Struct(id) | CType::Fb(FbKind::User(id)) => {
            for f in layouts[*id].fields.iter().filter(|f| !f.is_ptr) {
                pn_values(&f.ty, layouts, at + f.offset, &format!("{name}.{}", f.name), out);
            }
        }
        CType::Fb(FbKind::Std(fb)) => {
            for &(n, t, off, _) in fb.fields() {
                value(at + off, format!("{name}.{n}"), t);
            }
        }
        CType::AnyInt | CType::AnyReal => {}
    }
}

/// The program's Modbus RTU slaves, resolved.
fn rtu_slaves(p: &Project, c: &Compiled) -> Result<Vec<plc_vm::rtu::RtuSlave>, String> {
    let mut out = Vec::new();
    for b in p.rtu_slaves() {
        let err = |m: String| format!("\"{}\": {m}", b.name);
        let base = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
        let server = modbus_area(p, c, StdFb::RtuSlave, base, 0).map_err(err)?;
        out.push(plc_vm::rtu::RtuSlave { server, port: rtu_port(b).map_err(err)? });
    }
    Ok(out)
}

/// The program's Modbus RTU masters: their ports and jobs, resolved.
fn rtu_masters(p: &Project, c: &Compiled) -> Result<Vec<plc_vm::rtu::RtuMaster>, String> {
    let mut out = Vec::new();
    for b in p.rtu_masters() {
        let err = |m: String| format!("\"{}\": {m}", b.name);
        let base = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
        let BlockKind::Db(db) = &b.kind else { continue };
        let mut jobs = Vec::new();
        for (i, j) in db.modbus().iter().flat_map(|m| &m.jobs).enumerate() {
            let err = |m: String| err(format!("job {}: {m}", i + 1));
            if j.unit > plc_vm::rtu::MAX_UNIT || (j.unit == 0 && !j.function.writes()) {
                return Err(err(format!("slave {} can't be asked", j.unit)));
            }
            jobs.push(plc_vm::rtu::RtuJob { unit: j.unit, job: modbus_job(p, c, j).map_err(err)? });
        }
        out.push(plc_vm::rtu::RtuMaster { addr: base, port: rtu_port(b).map_err(err)?, high_first: start_int(c, StdFb::RtuMaster, base, "WordOrder") == 0, jobs });
    }
    Ok(out)
}

/// The serial port of a Modbus RTU object.
fn rtu_port(b: &plc_core::project::Block) -> Result<String, String> {
    let BlockKind::Db(db) = &b.kind else { return Err("is not a DB".into()) };
    let port = db.modbus().map_or("", |m| m.port.trim());
    match plc_core::project::serial_port_problem(port) {
        Some(e) => Err(e),
        None => Ok(port.to_string()),
    }
}

/// A job of a Modbus client or RTU master, resolved.
fn modbus_job(p: &Project, c: &Compiled, j: &plc_core::project::ModbusJob) -> Result<plc_vm::modbus::Job, String> {
    use plc_core::project::ModbusFunction as F;
    use plc_vm::modbus::{Job, JobKind};
    let kind = match j.function {
        F::ReadCoils => JobKind::ReadCoils,
        F::ReadDiscreteInputs => JobKind::ReadDiscreteInputs,
        F::ReadHoldingRegisters => JobKind::ReadHoldingRegisters,
        F::ReadInputRegisters => JobKind::ReadInputRegisters,
        F::WriteCoils => JobKind::WriteCoils,
        F::WriteHoldingRegisters => JobKind::WriteHoldingRegisters,
    };
    if j.count == 0 || j.count > kind.max_count() {
        return Err(format!("count {} must be 1 to {}", j.count, kind.max_count()));
    }
    if j.address as u32 + j.count as u32 > 0x1_0000 {
        return Err("goes past address 65535".into());
    }
    let operand = j.operand.trim();
    let (addr, ty) = c.resolve(operand, None).map_err(|e| format!("{operand}: {e}"))?;
    let (lo, hi, values) = area_of(p, c, addr / 8).ok_or_else(|| format!("{operand} is not in the I, Q, M area or a DB"))?;
    let n = j.count as u32;
    let job = if kind.bits() {
        if ty != CType::BOOL {
            return Err(format!("{operand} is a {}; coils and discrete inputs go to Bools", ty.name(&c.layouts)));
        }
        if addr / 8 < DB_START {
            // Bit-addressed: consecutive bits.
            if addr + n > bits(hi) {
                return Err(format!("{n} bits from {operand} go past the end of its area"));
            }
            Job { kind, remote: j.address, count: j.count, local: addr, spans: Vec::new() }
        } else {
            // In a DB a Bool takes a byte: consecutive Bool members or array elements.
            let at = addr / 8;
            let all_bools = (at..at + n).all(|b| values.iter().any(|l| l.bool && l.at == b));
            if !all_bools {
                return Err(format!("the {n} bytes from {operand} are not all Bools of its DB"));
            }
            Job { kind, remote: j.address, count: j.count, local: addr, spans: Vec::new() }
        }
    } else {
        if ty == CType::BOOL {
            return Err(format!("{operand} is a Bool; registers go to words or larger values"));
        }
        let at = addr / 8;
        if at + 2 * n > hi {
            return Err(format!("{n} registers ({} bytes) from {operand} go past the end of its {}", 2 * n, if lo >= DB_START { "DB" } else { "area" }));
        }
        Job { kind, remote: j.address, count: j.count, local: addr, spans: spans_in(&values, at, at + 2 * n) }
    };
    Ok(job)
}

/// The program's Modbus clients: their servers and jobs, resolved.
fn modbus_clients(p: &Project, c: &Compiled) -> Result<Vec<plc_vm::modbus::ModbusClient>, String> {
    let mut out = Vec::new();
    for b in p.modbus_clients() {
        let err = |m: String| format!("\"{}\": {m}", b.name);
        let base = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
        let BlockKind::Db(db) = &b.kind else { continue };
        let empty = plc_core::project::ModbusClientSettings::default();
        let cfg = db.modbus().unwrap_or(&empty);
        let host = cfg.host.trim().to_string();
        if host.is_empty() {
            return Err(err("no server set".into()));
        }
        let mut jobs = Vec::new();
        for (i, j) in cfg.jobs.iter().enumerate() {
            let err = |m: String| err(format!("job {}: {m}", i + 1));
            jobs.push(modbus_job(p, c, j).map_err(err)?);
        }
        out.push(plc_vm::modbus::ModbusClient { addr: base, host, high_first: start_int(c, StdFb::ModbusClient, base, "WordOrder") == 0, jobs });
    }
    Ok(out)
}

/// The program's EtherNet/IP clients: their controllers and jobs, resolved.
fn logix_clients(p: &Project, c: &Compiled) -> Result<Vec<plc_vm::logix::LogixClient>, String> {
    use plc_core::logix::{parse_tag, Segment};
    use plc_core::project::LogixType as T;
    use plc_vm::logix::{push_index, push_name, Job, LogixClient, TagType, MAX_REQUEST};
    let mut out = Vec::new();
    for b in p.logix_clients() {
        let err = |m: String| format!("\"{}\": {m}", b.name);
        let base = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
        let BlockKind::Db(db) = &b.kind else { continue };
        let empty = plc_core::project::LogixSettings::default();
        let cfg = db.logix().unwrap_or(&empty);
        let mut jobs = Vec::new();
        for (i, j) in cfg.jobs.iter().enumerate() {
            let err = |m: String| err(format!("job {}: {m}", i + 1));
            let ty = match j.data_type {
                T::Bool => TagType::Bool,
                T::Sint => TagType::Sint,
                T::Int => TagType::Int,
                T::Dint => TagType::Dint,
                T::Real => TagType::Real,
            };
            let n = j.count as u32;
            if n == 0 || j.count > ty.max_count() {
                return Err(err(format!("count {n} must be 1 to {}", ty.max_count())));
            }
            // The path. A BOOL array is addressed by its 32-bit words, so its index stays out.
            let mut tag = parse_tag(&j.tag).map_err(&err)?;
            let first_bit = match tag.last() {
                Some(Segment::Index(i)) if ty == TagType::Bool => Some(*i),
                _ if ty == TagType::Bool && n > 1 => Some(0),
                _ => None,
            };
            if matches!(tag.last(), Some(Segment::Index(_))) && first_bit.is_some() {
                tag.pop();
            }
            let mut path = Vec::new();
            for s in &tag {
                match s {
                    Segment::Name(name) => push_name(&mut path, name),
                    Segment::Index(i) => push_index(&mut path, *i),
                }
            }
            // The local values: single ones, or arrays, of the type's size and kind.
            let operand = j.operand.trim();
            let (addr, local_ty) = c.resolve(operand, None).map_err(|e| err(format!("{operand}: {e}")))?;
            let (_, hi, values) = area_of(p, c, addr / 8).ok_or_else(|| err(format!("{operand} is not in the I, Q, M area or a DB")))?;
            let fits = |l: &Leaf| l.size == ty.size() && l.bool == (ty == TagType::Bool) && l.real == (ty == TagType::Real);
            let mut own = Vec::new();
            leaves(&local_ty, &c.layouts, addr / 8, &mut own);
            if !own.first().is_some_and(fits) {
                return Err(err(format!("{operand} is a {}; {} values go to or come from {}", local_ty.name(&c.layouts), j.data_type.label(), j.data_type.local())));
            }
            if addr / 8 < DB_START {
                let size = if ty == TagType::Bool { n } else { 8 * ty.size() * n };
                if addr + size > bits(hi) {
                    return Err(err(format!("{n} values from {operand} go past the end of its area")));
                }
            } else {
                let at = |i: u32| addr / 8 + i * ty.size();
                let places: std::collections::HashSet<u32> = values.iter().filter(|l| fits(l)).map(|l| l.at).collect();
                if !(0..n).all(|i| places.contains(&at(i))) {
                    return Err(err(format!("there are not {n} consecutive {} values from {operand} on in its DB", j.data_type.local())));
                }
            }
            let job = Job { write: j.write, ty, tag: j.tag.trim().to_string(), path, first_bit, count: j.count, local: addr };
            if job.longest_request() > MAX_REQUEST {
                return Err(err("the tag name and its values are too long for one request; use fewer values".into()));
            }
            jobs.push(job);
        }
        out.push(LogixClient { addr: base, host: cfg.host.trim().to_string(), jobs });
    }
    Ok(out)
}

/// The device's number for a summer time rule.
fn dst_code(d: plc_core::DstRule) -> u8 {
    use plc_core::DstRule;
    (match d {
        DstRule::None => plc_vm::stdfb::DstRule::None,
        DstRule::Europe => plc_vm::stdfb::DstRule::Europe,
        DstRule::NorthAmerica => plc_vm::stdfb::DstRule::NorthAmerica,
    }) as u8
}

/// The columns of a record of type `ty` that starts `at` bytes into the record.
fn csv_columns(ty: &CType, layouts: &[Layout], name: &str, at: u32, out: &mut Vec<plc_vm::csv::Column>) -> Result<(), String> {
    use plc_core::types::Elementary as E;
    use plc_vm::csv::{ColType, Column, MAX_COLUMNS};
    let mut push = |ty: ColType| {
        if out.len() >= MAX_COLUMNS {
            return Err(format!("a record has more than {MAX_COLUMNS} columns"));
        }
        out.push(Column { name: name.to_string(), ty, offset: at });
        Ok(())
    };
    match ty {
        CType::Elem(E::Char) => push(ColType::Text(1)),
        CType::Elem(E::Date) => push(ColType::Date),
        CType::Elem(E::Tod) => push(ColType::Tod),
        CType::Elem(_) => push(match ty.vm_ty().ok_or_else(|| format!("{name} is a {}, which can't be in a file", ty.name(layouts)))? {
            Ty::Bool => ColType::Bool,
            Ty::I8 => ColType::I8,
            Ty::I16 => ColType::I16,
            Ty::I32 => ColType::I32,
            Ty::I64 => ColType::I64,
            Ty::U8 => ColType::U8,
            Ty::U16 => ColType::U16,
            Ty::U32 => ColType::U32,
            Ty::U64 => ColType::U64,
            Ty::F32 => ColType::F32,
            Ty::F64 => ColType::F64,
        }),
        CType::Array { lo, hi, .. } if is_text(ty) => push(ColType::Text(u16::try_from(hi - lo + 1).map_err(|_| format!("the text {name} is too long"))?)),
        CType::Array { lo, hi, elem } => {
            for (n, i) in (*lo..=*hi).enumerate() {
                csv_columns(elem, layouts, &format!("{name}[{i}]"), at + n as u32 * stride(elem, layouts), out)?;
            }
            Ok(())
        }
        CType::Struct(id) => {
            for f in &layouts[*id].fields {
                let path = if name.is_empty() { f.name.clone() } else { format!("{name}.{}", f.name) };
                csv_columns(&f.ty, layouts, &path, at + f.offset, out)?;
            }
            Ok(())
        }
        _ => Err(format!("{} is a {}, which can't be in a file", if name.is_empty() { "the record" } else { name }, ty.name(layouts))),
    }
}

/// Whether a type is an array of characters: a text.
fn is_text(ty: &CType) -> bool {
    matches!(ty, CType::Array { elem, .. } if **elem == CType::Elem(plc_core::types::Elementary::Char))
}

/// What a TPO_CSV's records are: how many, bytes from one to the next, and the columns.
fn csv_records(operand: &str, ty: &CType, layouts: &[Layout]) -> Result<(u32, u32, Vec<plc_vm::csv::Column>), String> {
    let (rows, record) = match ty {
        CType::Array { lo, hi, elem } if !is_text(ty) => ((hi - lo + 1) as u32, &**elem),
        _ => (1, ty),
    };
    // A single value has the name of its member or tag.
    let name = match record {
        CType::Struct(_) => String::new(),
        _ => operand.rsplit('.').next().unwrap_or(operand).split('[').next().unwrap_or("").trim_matches(['"', '#', ' ']).to_string(),
    };
    let mut columns = Vec::new();
    csv_columns(record, layouts, &name, 0, &mut columns)?;
    Ok((rows, stride(record, layouts), columns))
}

/// The columns and the number of records of a TPO_CSV's operand, for its page.
pub fn csv_layout(c: &Compiled, operand: &str) -> Result<(u32, Vec<plc_vm::csv::Column>), String> {
    let (_, ty) = c.resolve(operand.trim(), None)?;
    csv_records(operand.trim(), &ty, &c.layouts).map(|(rows, _, columns)| (rows, columns))
}

/// The program's CSV file objects: their file names and records, resolved.
fn csv_objects(p: &Project, c: &Compiled) -> Result<Vec<plc_vm::csv::CsvObject>, String> {
    use plc_core::csv::NamePart as N;
    use plc_vm::csv::{CsvObject, NamePart, MAX_DATA, MAX_NAME_CHARS, MAX_ROWS};
    let mut out = Vec::new();
    for b in p.csv_objects() {
        let err = |m: String| format!("\"{}\": {m}", b.name);
        let addr = c.globals.get(&b.name.to_ascii_lowercase()).ok_or_else(|| err("is not compiled".into()))?.addr;
        let BlockKind::Db(db) = &b.kind else { continue };
        let empty = plc_core::project::CsvSettings::default();
        let cfg = db.csv().unwrap_or(&empty);
        let parts = plc_core::csv::parse_name(&cfg.file).map_err(&err)?;
        let in_db = |operand: &str| -> Result<(u32, CType), String> {
            let (addr, ty) = c.resolve(operand, None).map_err(|e| err(format!("{operand}: {e}")))?;
            if addr / 8 < DB_START {
                return Err(err(format!("{operand} is not in a DB")));
            }
            Ok((addr / 8, ty))
        };
        let mut name_chars = (0, 0);
        if parts.contains(&N::Name) {
            let operand = cfg.name_operand.trim();
            let (at, ty) = in_db(operand)?;
            let n = size_align(&ty, &c.layouts).0;
            if !is_text(&ty) || n > MAX_NAME_CHARS as u32 {
                return Err(err(format!("{operand} is a {}; the text for {{name}} is an Array of Char, of up to {MAX_NAME_CHARS}", ty.name(&c.layouts))));
            }
            name_chars = (at, n as u16);
        }
        let operand = cfg.operand.trim();
        let (base, ty) = in_db(operand)?;
        let (rows, stride, columns) = csv_records(operand, &ty, &c.layouts).map_err(|e| err(format!("{operand}: {e}")))?;
        if columns.is_empty() {
            return Err(err(format!("{operand} has no members")));
        }
        if rows > MAX_ROWS || rows as u64 * stride as u64 > MAX_DATA as u64 {
            return Err(err(format!("{operand} has {rows} records of {stride} bytes; at most {MAX_ROWS} records and {} KB", MAX_DATA / 1024)));
        }
        let name = parts
            .into_iter()
            .map(|p| match p {
                N::Text(t) => NamePart::Text(t),
                N::No(d) => NamePart::No(d),
                N::Date => NamePart::Date,
                N::Time => NamePart::Time,
                N::Name => NamePart::Name,
            })
            .collect();
        out.push(CsvObject {
            addr,
            name,
            name_chars,
            separator: cfg.separator.byte(),
            decimal_comma: cfg.decimal_comma,
            header: cfg.header,
            timestamp: cfg.timestamp,
            utc_offset_min: p.clock.utc_offset_min,
            dst: dst_code(p.clock.dst),
            base,
            stride,
            rows,
            columns,
        });
    }
    Ok(out)
}

/// The Profinet IO devices of the image, from the project's configuration.
fn profinet(p: &Project) -> Result<Option<plc_vm::profinet::Profinet>, String> {
    use plc_vm::profinet as pn;
    let Some(cfg) = &p.profinet else { return Ok(None) };
    if cfg.devices.is_empty() {
        return Ok(None);
    }
    if p.device.family() != plc_core::io::Family::RaspberryPi {
        return Err(format!("Profinet IO needs a Raspberry Pi; this project is for a {}", p.device.label()));
    }
    if let Some((at, what)) = cfg.check(&p.io).into_iter().next() {
        return Err(format!("{at}: {what}"));
    }
    let addr = |len: u16, a: Option<u32>| if len == 0 { pn::NO_ADDR } else { a.map_or(pn::NO_ADDR, |a| a as u16) };
    let devices = cfg
        .devices
        .iter()
        .map(|d| pn::Device {
            station_name: d.station_name.clone(),
            ip: u32::from(d.ip),
            netmask: u32::from(d.netmask),
            gateway: u32::from(d.gateway),
            vendor_id: d.vendor_id,
            device_id: d.device_id,
            type_name: d.type_name.clone(),
            send_clock_factor: d.send_clock_factor,
            reduction_ratio: d.reduction_ratio,
            watchdog_factor: d.watchdog_factor,
            rt_class: d.rt_class,
            slots: d
                .slots
                .iter()
                .map(|s| pn::Slot {
                    slot: s.slot,
                    module_ident: s.module_ident,
                    name: s.name.clone(),
                    subslots: s
                        .subslots
                        .iter()
                        .map(|ss| pn::Subslot {
                            subslot: ss.subslot,
                            api: ss.api,
                            ident: ss.ident,
                            name: ss.name.clone(),
                            input_len: ss.input_len,
                            output_len: ss.output_len,
                            i_addr: addr(ss.input_len, ss.i_addr),
                            q_addr: addr(ss.output_len, ss.q_addr),
                            records: ss.records.iter().map(|r| (r.index, r.data.clone())).collect(),
                            in_swap: ss.swaps(false),
                            out_swap: ss.swaps(true),
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect();
    Ok(Some(pn::Profinet { interface: cfg.interface.clone(), station_name: cfg.station_name.clone(), devices }))
}

/// Builds the image sent to a device: the compiled program and the GPIO mapping.
pub fn build_image(p: &Project, c: &Compiled) -> Result<plc_vm::image::Image, String> {
    use plc_core::io::{Family, IoMode, Pull};
    use plc_vm::image::{self as img, IoKind, IoPoint};
    let mut io = Vec::new();
    for ch in &p.io {
        if ch.mode == IoMode::NeoPixel {
            // The pixel buffer of the TPO_NeoPixel whose Pin is this GPIO.
            let db = neopixel_for(p, ch.gpio).ok_or_else(|| format!("GPIO{}: no TPO_NeoPixel has Pin = {}", ch.gpio, ch.gpio))?;
            let (count, _) = c.resolve(&format!("\"{db}\".Count"), None).map_err(|e| format!("GPIO{}: {e}", ch.gpio))?;
            let base = count - 8 * plc_vm::StdFb::NeoPixel.field("Count").map_or(0, |f| f.2);
            io.push(IoPoint { gpio: ch.gpio, kind: IoKind::NeoPixel, addr: base + 8 * plc_vm::stdfb::NEO_HEADER });
            continue;
        }
        if let IoMode::Serial { rx } = ch.mode {
            io.push(serial_point(p, c, ch.gpio, rx)?);
            continue;
        }
        let addr = tag_address(&ch.address).map_err(|e| format!("GPIO{}: {e}", ch.gpio))?;
        let kind = match ch.mode {
            IoMode::DigitalIn { pull, inverted } => IoKind::DigitalIn {
                pull: match pull {
                    Pull::None => img::Pull::None,
                    Pull::Up => img::Pull::Up,
                    Pull::Down => img::Pull::Down,
                },
                inverted,
            },
            IoMode::DigitalOut => IoKind::DigitalOut,
            IoMode::AnalogIn => IoKind::AnalogIn,
            IoMode::PwmOut { freq_hz } => IoKind::PwmOut { freq_hz },
            IoMode::ServoOut => IoKind::ServoOut,
            IoMode::Encoder { b } => IoKind::Encoder { b },
            IoMode::Stepper { dir } => {
                let pos = ch.addresses().get(2).map(|a| tag_address(&a.0)).transpose().map_err(|e| format!("GPIO{}: {e}", ch.gpio))?;
                IoKind::Stepper { dir, pos: pos.unwrap_or(addr) }
            }
            IoMode::NeoPixel | IoMode::Serial { .. } => unreachable!(),
        };
        io.push(IoPoint { gpio: ch.gpio, kind, addr });
    }
    Ok(plc_vm::image::Image {
        web: web_server(p, c)?,
        opcua: opcua_server(p, c)?,
        modbus_server: modbus_server(p, c)?,
        modbus_clients: modbus_clients(p, c)?,
        rtu_masters: rtu_masters(p, c)?,
        rtu_slaves: rtu_slaves(p, c)?,
        enip: enip_adapter(p, c)?,
        pndev: pn_device(p, c)?.map(|d| d.device),
        logix_clients: logix_clients(p, c)?,
        csv: csv_objects(p, c)?,
        profinet: profinet(p)?,
        name: p.name.clone(),
        family: match p.device.family() {
            Family::RaspberryPi => img::Family::RaspberryPi,
            Family::Pico => img::Family::Pico,
        },
        device: p.device.label().to_string(),
        io,
        program: c.program.clone(),
    })
}
