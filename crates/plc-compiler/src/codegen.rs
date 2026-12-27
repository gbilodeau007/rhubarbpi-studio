//! Code generation: ST statements and expressions, and ladder networks, to VM ops.

use crate::ast::*;
use crate::compile::*;
use crate::ctypes::*;
use crate::functions::{conversion, std_function};
use crate::parser;
use plc_core::ladder::{BoxKind, CmpOp, CoilKind, ContactKind, FuncBox, LadElem, Network, PinDir};
use plc_core::st_lexer::line_col;
use plc_core::types::Elementary as E;
use plc_core::{BlockType, Body, Section};
use plc_vm::layout::{align_up, bits, I_SIZE, I_START, Q_SIZE, Q_START};
use plc_vm::stdfb::Param;
use plc_vm::{Base, Cmp, MathFn, Op, StdFb, Ty};

/// A compile-time constant value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ConstVal {
    Int(i64),
    Real(f64),
    Bool(bool),
}

fn elem_by_name(s: &str) -> Option<E> {
    E::parse(s)
}

/// Evaluates an initial or constant value (`5`, `-1.5`, `TRUE`, `T#2s`) for a type.
pub fn const_value(text: &str, ty: &CType) -> Result<ConstVal, String> {
    let text = text.trim();
    let CType::Elem(e) = ty else {
        return if text.is_empty() { Ok(ConstVal::Int(0)) } else { Err("only elementary variables can have an initial value".into()) };
    };
    if text.is_empty() {
        return Ok(if ty.is_real() { ConstVal::Real(0.0) } else if ty.is_bool() { ConstVal::Bool(false) } else { ConstVal::Int(0) });
    }
    let bad = || format!("'{text}' is not a valid {} value", e.name());
    let expr = parser::parse_expr(text).map_err(|_| bad())?;
    let in_range = |v: i128, t: E| fit_int(v, t).map(|v| ConstVal::Int(v as i64));
    match expr.kind {
        ExprKind::Bool(b) if ty.is_bool() => Ok(ConstVal::Bool(b)),
        ExprKind::Int(v @ (0 | 1), None) if ty.is_bool() => Ok(ConstVal::Bool(v == 1)),
        ExprKind::Int(v, _) if ty.is_int() => in_range(v, *e),
        ExprKind::Int(v, _) if ty.is_real() => Ok(ConstVal::Real(v as f64)),
        ExprKind::Real(v, _) if ty.is_real() => Ok(ConstVal::Real(if *e == E::Real { v as f32 as f64 } else { v })),
        ExprKind::Time(ms) if ty.is_time() => in_range(ms as i128, E::DInt),
        ExprKind::Date(d) if *e == E::Date => Ok(ConstVal::Int(d)),
        ExprKind::Tod(ms) if *e == E::Tod => Ok(ConstVal::Int(ms)),
        _ => Err(bad()),
    }
}

/// Whether `n` is COM_Read (`Some(false)`) or COM_Write (`Some(true)`).
fn com_call(n: &str) -> Option<bool> {
    match n.to_ascii_uppercase().as_str() {
        "COM_READ" => Some(false),
        "COM_WRITE" => Some(true),
        _ => None,
    }
}

type R<T> = Result<T, ()>;

/// Where a value lives.
#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// Fixed bit offset from a base.
    Direct(Base, u32),
    /// The address is stored (as U32) at base + offset; plus a bit displacement.
    Ptr(Base, u32, u32),
    /// The address is on the operand stack.
    Stack,
    Const(ConstVal),
}

#[derive(Debug, Clone)]
struct Lv {
    place: Place,
    ty: CType,
}

/// One FB parameter as seen by a caller.
struct FbParam {
    name: String,
    ty: CType,
    offset: u32,
    section: Section,
    is_ptr: bool,
}

#[derive(Default)]
struct LoopCtx {
    exits: Vec<usize>,
    continues: Vec<usize>,
}

pub struct Gen<'a, 'p> {
    cx: &'a Cx<'p>,
    info: &'a BlockInfo,
    code: &'a mut Vec<Op>,
    debug: &'a mut DebugInfo,
    trace_slots: &'a mut u32,
    pub frame_size: u32,
    errors: Vec<CompileError>,
    src: String,
    network: Option<usize>,
    operand: Option<String>,
    loops: Vec<LoopCtx>,
    returns: Vec<usize>,
}

impl<'a, 'p> Gen<'a, 'p> {
    pub fn new(cx: &'a Cx<'p>, info: &'a BlockInfo, code: &'a mut Vec<Op>, debug: &'a mut DebugInfo, trace_slots: &'a mut u32) -> Self {
        Gen {
            cx,
            info,
            code,
            debug,
            trace_slots,
            frame_size: info.frame_size,
            errors: Vec::new(),
            src: String::new(),
            network: None,
            operand: None,
            loops: Vec::new(),
            returns: Vec::new(),
        }
    }

    // ---- Plumbing ---------------------------------------------------------------------

    fn err<T>(&mut self, span: Span, msg: impl Into<String>) -> R<T> {
        let mut message = msg.into();
        if let (Some(_), Some(op)) = (self.network, &self.operand) {
            message = format!("{op}: {message}");
        }
        let detail = self.place(span);
        self.errors.push(CompileError { block: Some(self.info.id), detail, message });
        Err(())
    }

    /// Where `span` is, as errors show it.
    fn place(&self, span: Span) -> String {
        match self.network {
            Some(n) => format!("Network {}", n + 1),
            None => {
                let (l, c) = line_col(&self.src, span.start);
                format!("line {l}, col {c}")
            }
        }
    }

    fn emit(&mut self, op: Op) -> usize {
        self.code.push(op);
        self.code.len() - 1
    }

    fn here(&self) -> u32 {
        self.code.len() as u32
    }

    fn patch(&mut self, at: usize, target: u32) {
        match &mut self.code[at] {
            Op::Jmp(t) | Op::Jz(t) | Op::Jnz(t) => *t = target,
            _ => unreachable!("patching a non-jump"),
        }
    }

    fn patch_here(&mut self, at: usize) {
        let h = self.here();
        self.patch(at, h);
    }

    fn mark(&mut self, loc: SrcLoc) {
        self.debug.pc_map.push((self.here(), self.info.id, loc));
    }

    fn temp(&mut self, size: u32, align: u32) -> u32 {
        let at = align_up(self.frame_size, align);
        self.frame_size = at + size;
        at
    }

    fn tname(&self, t: &CType) -> String {
        self.cx.type_name(t)
    }

    /// Runs `f` without keeping the code it emits, to learn a type. On failure it is
    /// run again for real so that its errors are recorded.
    fn dry<T>(&mut self, mut f: impl FnMut(&mut Self) -> R<T>) -> R<T> {
        let (c, e, p, fs) = (self.code.len(), self.errors.len(), self.debug.pc_map.len(), self.frame_size);
        let r = f(self);
        self.code.truncate(c);
        self.errors.truncate(e);
        self.debug.pc_map.truncate(p);
        self.frame_size = fs;
        if r.is_err() {
            let _ = f(self);
        }
        r
    }

    fn finish(&mut self) -> Result<(), Vec<CompileError>> {
        if self.errors.is_empty() { Ok(()) } else { Err(std::mem::take(&mut self.errors)) }
    }

    // ---- Block entry and exit ---------------------------------------------------------

    fn prologue(&mut self) {
        if let (BlockType::Ob, Some(at)) = (self.info.ty, self.cx.system) {
            self.emit(Op::Addr(Base::Abs, bits(at)));
            self.emit(Op::StdFb(StdFb::System));
        }
        if let (BlockType::Ob, Some(at)) = (self.info.ty, self.cx.clock) {
            self.emit(Op::Addr(Base::Abs, bits(at)));
            self.emit(Op::StdFb(StdFb::Clock));
        }
        if self.info.ty != BlockType::Fc {
            return;
        }
        // Arguments were pushed in declaration order; pop them in reverse.
        let params: Vec<&LocalVar> = self.info.vars.iter().filter(|v| matches!(v.section, Section::Input | Section::Output | Section::InOut)).collect();
        for v in params.into_iter().rev() {
            match &v.loc {
                Loc::Frame(o) => {
                    let ty = v.ty.vm_ty().unwrap_or(Ty::U32);
                    self.emit(Op::Store(ty, Base::Frame, bits(*o)));
                }
                Loc::FramePtr(o) => {
                    self.emit(Op::Store(Ty::U32, Base::Frame, bits(*o)));
                }
                _ => {}
            }
        }
    }

    fn epilogue(&mut self) {
        for r in std::mem::take(&mut self.returns) {
            self.patch_here(r);
        }
        if let Some((t, o)) = &self.info.ret {
            self.emit(Op::Load(t.vm_ty().unwrap(), Base::Frame, bits(*o)));
        }
        self.emit(Op::Ret);
    }

    pub fn body(&mut self, body: &Body) -> Result<(), Vec<CompileError>> {
        match body {
            Body::St(src) => self.st_block(src),
            Body::Lad(networks) => self.ladder_block(networks),
        }
    }

    pub fn st_block(&mut self, src: &str) -> Result<(), Vec<CompileError>> {
        self.src = src.to_string();
        match parser::parse(src) {
            Ok(stmts) => {
                self.prologue();
                self.stmts(&stmts);
                self.epilogue();
            }
            Err(e) => {
                let _ = self.err::<()>(e.span, e.message);
            }
        }
        self.finish()
    }

    // ---- Variables --------------------------------------------------------------------

    fn local(&self, l: &LocalVar) -> Lv {
        let place = match &l.loc {
            Loc::Inst(o) => Place::Direct(Base::Inst, bits(*o)),
            Loc::InstPtr(o) => Place::Ptr(Base::Inst, bits(*o), 0),
            Loc::Frame(o) => Place::Direct(Base::Frame, bits(*o)),
            Loc::FramePtr(o) => Place::Ptr(Base::Frame, bits(*o), 0),
            Loc::Const(c) => Place::Const(*c),
        };
        Lv { place, ty: l.ty.clone() }
    }

    /// The FC's return value, when assigned through the block's own name.
    fn ret_var(&self, name: &str) -> Option<Lv> {
        let (t, o) = self.info.ret.as_ref()?;
        (name.eq_ignore_ascii_case(&self.info.name) || name.eq_ignore_ascii_case("Ret_Val"))
            .then(|| Lv { place: Place::Direct(Base::Frame, bits(*o)), ty: t.clone() })
    }

    fn global_lv(&self, name: &str) -> Option<Lv> {
        self.cx.global(name).map(|g| Lv { place: Place::Direct(Base::Abs, g.addr), ty: g.ty.clone() })
    }

    fn root(&mut self, r: &Root, span: Span) -> R<Lv> {
        let info = self.info;
        match r {
            Root::Local(n) => match info.var(n) {
                Some(l) => Ok(self.local(l)),
                None => match self.ret_var(n) {
                    Some(lv) => Ok(lv),
                    None => self.err(span, format!("#{n} is not declared in this block")),
                },
            },
            Root::Bare(n) => {
                if let Some(l) = info.var(n) {
                    Ok(self.local(l))
                } else if let Some(lv) = self.global_lv(n).or_else(|| self.ret_var(n)) {
                    Ok(lv)
                } else {
                    self.err(span, format!("unknown name '{n}' (write #{n} for a local variable, \"{n}\" for a tag or data block)"))
                }
            }
            Root::Global(n) => {
                if let Some(lv) = self.global_lv(n).or_else(|| self.ret_var(n)) {
                    Ok(lv)
                } else if self.cx.block(n).is_some() {
                    self.err(span, format!("\"{n}\" is a code block, not data"))
                } else {
                    self.err(span, format!("unknown tag or data block \"{n}\""))
                }
            }
            Root::Address(a) => match tag_address(a) {
                Ok(addr) => Ok(Lv { place: Place::Direct(Base::Abs, addr), ty: address_type(a).unwrap() }),
                Err(m) => self.err(span, m),
            },
        }
    }

    /// Displaces a place by `delta` bits.
    fn offset(&mut self, place: Place, delta: u32) -> Place {
        match place {
            Place::Direct(b, o) => Place::Direct(b, o + delta),
            Place::Ptr(b, o, x) => Place::Ptr(b, o, x + delta),
            Place::Stack => {
                if delta != 0 {
                    self.emit(Op::PushI(delta as i64));
                    self.emit(Op::AddI);
                }
                Place::Stack
            }
            Place::Const(c) => Place::Const(c),
        }
    }

    /// Pushes the address of a place.
    fn materialize(&mut self, place: &Place) {
        match place {
            Place::Direct(b, o) => {
                self.emit(Op::Addr(*b, *o));
            }
            Place::Ptr(b, o, x) => {
                self.emit(Op::Load(Ty::U32, *b, *o));
                if *x != 0 {
                    self.emit(Op::PushI(*x as i64));
                    self.emit(Op::AddI);
                }
            }
            Place::Stack | Place::Const(_) => {}
        }
    }

    fn fb_params(&self, kind: FbKind) -> Vec<FbParam> {
        match kind {
            FbKind::User(id) => self.cx.layouts[id]
                .fields
                .iter()
                .map(|f| FbParam { name: f.name.clone(), ty: f.ty.clone(), offset: f.offset, section: f.section.unwrap_or(Section::Static), is_ptr: f.is_ptr })
                .collect(),
            FbKind::Std(s) => s
                .fields()
                .iter()
                .map(|&(n, ty, off, kind)| FbParam {
                    name: n.into(),
                    ty: crate::ctypes::std_field_type(s, ty),
                    offset: off,
                    // Configuration is a member, not a call parameter: like a static.
                    section: match kind {
                        Param::In => Section::Input,
                        Param::Out => Section::Output,
                        Param::Config => Section::Static,
                    },
                    is_ptr: false,
                })
                .collect(),
        }
    }

    fn member(&mut self, lv: Lv, name: &str, span: Span) -> R<Lv> {
        let (ty, off, is_ptr) = match &lv.ty {
            CType::Struct(id) => match self.cx.layouts[*id].field(name) {
                Some(f) => (f.ty.clone(), f.offset, f.is_ptr),
                None => return self.err(span, format!("{} has no member '{name}'", self.tname(&lv.ty))),
            },
            CType::Fb(k) => match self.fb_params(*k).into_iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
                Some(p) => (p.ty, p.offset, p.is_ptr),
                None => return self.err(span, format!("{} has no parameter '{name}'", self.tname(&lv.ty))),
            },
            t => return self.err(span, format!("'{name}': a {} has no members", self.tname(t))),
        };
        let place = self.offset(lv.place, bits(off));
        let place = if is_ptr {
            match place {
                Place::Direct(b, o) => Place::Ptr(b, o, 0),
                other => {
                    self.materialize(&other);
                    self.emit(Op::LoadInd(Ty::U32));
                    Place::Stack
                }
            }
        } else {
            place
        };
        Ok(Lv { place, ty })
    }

    fn const_int(&self, e: &Expr) -> Option<i64> {
        match &e.kind {
            ExprKind::Int(v, _) => i64::try_from(*v).ok(),
            ExprKind::Var(VarRef { root: Root::Local(n) | Root::Bare(n), path, .. }) if path.is_empty() => match self.info.var(n)?.loc {
                Loc::Const(ConstVal::Int(v)) => Some(v),
                _ => None,
            },
            _ => None,
        }
    }

    fn index(&mut self, lv: Lv, idx: &Expr, span: Span) -> R<Lv> {
        let CType::Array { lo, hi, elem } = &lv.ty else {
            return self.err(span, format!("a {} cannot be indexed", self.tname(&lv.ty)));
        };
        let (lo, hi) = (*lo, *hi);
        let elem = (**elem).clone();
        let st = bits(stride(&elem, &self.cx.layouts));
        if let Some(i) = self.const_int(idx) {
            if i < lo as i64 || i > hi as i64 {
                return self.err(idx.span, format!("index {i} is outside the array bounds {lo}..{hi}"));
            }
            let place = self.offset(lv.place, (i - lo as i64) as u32 * st);
            return Ok(Lv { place, ty: elem });
        }
        self.materialize(&lv.place);
        let t = self.expr(idx)?;
        if !t.is_int() {
            return self.err(idx.span, format!("an array index must be an integer, found {}", self.tname(&t)));
        }
        self.emit(Op::Index { lo, hi, stride: st });
        Ok(Lv { place: Place::Stack, ty: elem })
    }

    fn var(&mut self, v: &VarRef) -> R<Lv> {
        let mut lv = self.root(&v.root, v.span)?;
        for a in &v.path {
            lv = match a {
                Access::Member(m) => self.member(lv, m, v.span)?,
                Access::Index(e) => self.index(lv, e, v.span)?,
            };
        }
        Ok(lv)
    }

    fn var_type(&mut self, v: &VarRef) -> R<CType> {
        self.dry(|g| g.var(v).map(|lv| lv.ty))
    }

    fn load(&mut self, lv: &Lv, span: Span) -> R<()> {
        let Some(ty) = lv.ty.vm_ty() else {
            return self.err(span, format!("a whole {} cannot be used as a value", self.tname(&lv.ty)));
        };
        match &lv.place {
            Place::Const(c) => self.push_const(*c, &lv.ty),
            Place::Direct(b, o) => {
                self.emit(Op::Load(ty, *b, *o));
            }
            p => {
                self.materialize(&p.clone());
                self.emit(Op::LoadInd(ty));
            }
        }
        Ok(())
    }

    fn push_const(&mut self, c: ConstVal, ty: &CType) {
        match c {
            ConstVal::Int(v) => self.emit(Op::PushI(v)),
            ConstVal::Bool(b) => self.emit(Op::PushI(b as i64)),
            ConstVal::Real(v) => self.emit(Op::PushF(if *ty == CType::REAL { v as f32 as f64 } else { v })),
        };
    }

    /// Stores the value on top of the stack. Call `var` for the target *after*
    /// pushing the value.
    fn store_top(&mut self, lv: &Lv, span: Span) -> R<()> {
        let Some(ty) = lv.ty.vm_ty() else {
            return self.err(span, format!("a whole {} cannot be assigned; assign its members", self.tname(&lv.ty)));
        };
        if lv.ty == CType::Elem(E::HwIo) {
            return self.err(span, "an HW_IO input only gets its address from the call");
        }
        match &lv.place {
            Place::Const(_) => return self.err(span, "a constant cannot be written"),
            Place::Direct(Base::Abs, o) if self.cx.system.is_some_and(|at| (bits(at)..bits(at + 8)).contains(o)) => {
                return self.err(span, "system tags are read-only");
            }
            Place::Direct(b, o) => {
                self.emit(Op::Store(ty, *b, *o));
            }
            Place::Ptr(..) => {
                self.materialize(&lv.place.clone());
                self.emit(Op::Swap);
                self.emit(Op::StoreInd(ty));
            }
            Place::Stack => {
                self.emit(Op::Swap);
                self.emit(Op::StoreInd(ty));
            }
        }
        Ok(())
    }

    /// Evaluates `e`, converts it to `ty`, and stores it into `v`.
    fn assign(&mut self, v: &VarRef, e: &Expr) -> R<()> {
        let t = self.var_type(v)?;
        self.expr_to(e, &t)?;
        let lv = self.var(v)?;
        self.store_top(&lv, v.span)
    }

    // ---- Types and conversions --------------------------------------------------------

    fn int_contains(outer: &CType, inner: &CType) -> bool {
        let r = |t: &CType| match t {
            CType::Elem(e) => int_range(*e),
            _ => int_range(E::LInt),
        };
        let (a, b) = (r(outer), r(inner));
        a.0 <= b.0 && b.1 <= a.1
    }

    /// The type two operands are brought to for arithmetic or comparison.
    fn common_ty(&self, a: &CType, b: &CType) -> Option<CType> {
        if a == b {
            return Some(a.clone());
        }
        if a.is_bool() || b.is_bool() || a.vm_ty().is_none() || b.vm_ty().is_none() {
            return None;
        }
        if a.is_time() || b.is_time() {
            return (matches!(a, CType::AnyInt) || matches!(b, CType::AnyInt)).then_some(CType::TIME);
        }
        if a.is_date_or_tod() || b.is_date_or_tod() {
            return None;
        }
        if a.is_real() || b.is_real() {
            return Some(if *a == CType::Elem(E::LReal) || *b == CType::Elem(E::LReal) {
                CType::Elem(E::LReal)
            } else if *a == CType::REAL || *b == CType::REAL {
                CType::REAL
            } else {
                CType::AnyReal
            });
        }
        // Both integers.
        if *a == CType::AnyInt {
            return Some(b.clone());
        }
        if *b == CType::AnyInt {
            return Some(a.clone());
        }
        if Self::int_contains(b, a) {
            return Some(b.clone());
        }
        if Self::int_contains(a, b) {
            return Some(a.clone());
        }
        let (CType::Elem(x), CType::Elem(y)) = (a, b) else { return None };
        let size = int_info(*x).0.max(int_info(*y).0);
        Some(CType::Elem(int_type((size * 2).min(8), true)))
    }

    /// Converts the top two values (types `a` below, `b` on top) to a common type.
    fn common(&mut self, a: &CType, b: &CType, span: Span, what: &str) -> R<CType> {
        let Some(t) = self.common_ty(a, b) else {
            return self.err(span, format!("{what}: cannot combine {} and {}", self.tname(a), self.tname(b)));
        };
        self.implicit(b, &t, span)?;
        if *a != t {
            self.emit(Op::Swap);
            self.implicit(a, &t, span)?;
            self.emit(Op::Swap);
        }
        Ok(t)
    }

    fn round_if_real(&mut self, t: &CType) {
        if *t == CType::REAL {
            self.emit(Op::ToF32);
        }
    }

    fn int_to_float(&mut self, from: &CType, to: &CType) {
        self.emit(if from.is_unsigned64() { Op::U2F } else { Op::I2F });
        self.round_if_real(to);
    }

    /// Implicit conversion of the value on top of the stack.
    fn implicit(&mut self, from: &CType, to: &CType, span: Span) -> R<()> {
        if from == to {
            return Ok(());
        }
        let ok = match (from, to) {
            (CType::AnyInt, t) if t.is_int() || t.is_time() => {
                self.emit(Op::Wrap(t.vm_ty().unwrap()));
                true
            }
            (CType::AnyReal, t) if t.is_real() => {
                self.round_if_real(t);
                true
            }
            (f, t) if f.is_int() && t.is_int() => Self::int_contains(t, f),
            (f, t) if f.is_int() && t.is_real() => {
                self.int_to_float(f, t);
                true
            }
            (f, CType::Elem(E::LReal)) if *f == CType::REAL => true,
            _ => false,
        };
        if ok {
            return Ok(());
        }
        let hint = match (from, to) {
            (CType::Elem(f), CType::Elem(t)) if ![*f, *t].contains(&E::HwIo) => format!(" (use {}_TO_{})", f.name().to_uppercase(), t.name().to_uppercase()),
            _ => String::new(),
        };
        self.err(span, format!("expected {}, found {}{hint}", self.tname(to), self.tname(from)))
    }

    /// Explicit `X_TO_Y` conversion of the value on top of the stack.
    fn explicit(&mut self, from: E, to: E, span: Span) -> R<()> {
        let (f, t) = (CType::Elem(from), CType::Elem(to));
        let intlike = |c: &CType| c.is_int() || c.is_time() || c.is_bool() || c.is_date_or_tod();
        if from == to {
        } else if t.is_date_or_tod() && (f.is_int() || f.is_time() || f.is_date_or_tod()) {
            // DINT_TO_TOD and friends take the stored number: days, or ms since midnight.
            if to == E::Tod {
                self.emit(Op::PushI(plc_core::datetime::MS_PER_DAY));
                self.emit(Op::ModI);
            }
            self.emit(Op::Wrap(t.vm_ty().unwrap()));
        } else if t.is_bool() {
            if f.is_real() {
                self.emit(Op::PushF(0.0));
                self.emit(Op::CmpF(Cmp::Ne));
            } else {
                self.emit(Op::PushI(0));
                self.emit(Op::CmpI(Cmp::Ne));
            }
        } else if intlike(&f) && (t.is_int() || t.is_time()) && !(from == E::Date && to == E::Time) {
            self.emit(Op::Wrap(t.vm_ty().unwrap()));
        } else if intlike(&f) && t.is_real() {
            self.int_to_float(&f, &t);
        } else if f.is_real() && (t.is_int() || t.is_time()) {
            self.emit(Op::F2IRound);
            self.emit(Op::Wrap(t.vm_ty().unwrap()));
        } else if f.is_real() && t.is_real() {
            self.round_if_real(&t);
        } else {
            return self.err(span, format!("no conversion from {} to {}", from.name(), to.name()));
        }
        Ok(())
    }

    // ---- Expressions ------------------------------------------------------------------

    /// Evaluates `e` as a value of type `to`.
    fn expr_to(&mut self, e: &Expr, to: &CType) -> R<()> {
        // SCALE_X takes its result type from the destination, as in TIA Portal.
        if let ExprKind::Call(c) = &e.kind
            && let CallTarget::Name(n) = &c.target
            && n.eq_ignore_ascii_case("SCALE_X")
            && (to.is_int() || to.is_real())
            && !to.is_time()
            && !matches!(to, CType::AnyInt | CType::AnyReal)
        {
            self.scale_x(c, Some(to))?;
            return Ok(());
        }
        if let ExprKind::Int(v, None) = e.kind
            && let CType::Elem(t) = to
                && to.is_int() {
                    let v = match fit_int(v, *t) {
                        Ok(v) => v,
                        Err(msg) => return self.err(e.span, msg),
                    };
                    self.emit(Op::PushI(v as i64));
                    return Ok(());
                }
        let t = self.expr(e)?;
        self.implicit(&t, to, e.span)
    }

    fn expr(&mut self, e: &Expr) -> R<CType> {
        match &e.kind {
            ExprKind::Int(v, prefix) => {
                let ty = match prefix {
                    Some(p) => match elem_by_name(p) {
                        Some(t) => CType::Elem(t),
                        None => return self.err(e.span, format!("unknown type {p}")),
                    },
                    None => CType::AnyInt,
                };
                if ty.is_real() {
                    self.push_const(ConstVal::Real(*v as f64), &ty);
                    return Ok(ty);
                }
                if !ty.is_int() {
                    return self.err(e.span, format!("{} is not an integer type", self.tname(&ty)));
                }
                let v = match &ty {
                    CType::Elem(t) => match fit_int(*v, *t) {
                        Ok(v) => v,
                        Err(msg) => return self.err(e.span, msg),
                    },
                    _ if (i64::MIN as i128..=u64::MAX as i128).contains(v) => *v,
                    _ => return self.err(e.span, format!("{v} is out of range")),
                };
                self.emit(Op::PushI(v as i64));
                Ok(ty)
            }
            ExprKind::Real(v, prefix) => {
                let ty = match prefix.as_deref() {
                    Some(p) if p.eq_ignore_ascii_case("REAL") => CType::REAL,
                    Some(_) => CType::Elem(E::LReal),
                    None => CType::AnyReal,
                };
                self.push_const(ConstVal::Real(*v), &ty);
                Ok(ty)
            }
            ExprKind::Bool(b) => {
                self.emit(Op::PushI(*b as i64));
                Ok(CType::BOOL)
            }
            ExprKind::Time(ms) => {
                if *ms < i32::MIN as i64 || *ms > i32::MAX as i64 {
                    return self.err(e.span, "a Time is limited to ±24d20h31m23s647ms");
                }
                self.emit(Op::PushI(*ms));
                Ok(CType::TIME)
            }
            ExprKind::Date(d) => {
                self.emit(Op::PushI(*d));
                Ok(CType::Elem(E::Date))
            }
            ExprKind::Tod(ms) => {
                self.emit(Op::PushI(*ms));
                Ok(CType::Elem(E::Tod))
            }
            ExprKind::Var(v) => {
                let lv = self.var(v)?;
                self.load(&lv, v.span)?;
                Ok(lv.ty)
            }
            ExprKind::Unary(UnOp::Neg, x) => {
                let t = self.expr(x)?;
                if t.is_real() {
                    self.emit(Op::NegF);
                } else if t.is_int() || t.is_time() {
                    self.emit(Op::NegI);
                    if t != CType::AnyInt {
                        self.emit(Op::Wrap(t.vm_ty().unwrap()));
                    }
                } else {
                    return self.err(e.span, format!("cannot negate a {}", self.tname(&t)));
                }
                Ok(t)
            }
            ExprKind::Unary(UnOp::Not, x) => {
                let t = self.expr(x)?;
                if t.is_bool() {
                    self.emit(Op::Not);
                } else if t.is_int() && t != CType::AnyInt {
                    self.emit(Op::BitNot(t.vm_ty().unwrap()));
                } else {
                    return self.err(e.span, format!("NOT needs a Bool or a bit string, found {}", self.tname(&t)));
                }
                Ok(t)
            }
            ExprKind::Binary(op, a, b) => self.binary(*op, a, b, e.span),
            ExprKind::Call(c) => match self.call(c)? {
                Some(t) => Ok(t),
                None => self.err(c.span, "this call has no return value"),
            },
        }
    }

    fn cmp(&mut self, t: &CType, c: Cmp, span: Span) -> R<()> {
        if t.is_bool() && !matches!(c, Cmp::Eq | Cmp::Ne) {
            return self.err(span, "Bool values can only be compared with = and <>");
        }
        self.emit(if t.is_real() {
            Op::CmpF(c)
        } else if t.is_unsigned64() {
            Op::CmpU(c)
        } else {
            Op::CmpI(c)
        });
        Ok(())
    }

    fn binary(&mut self, op: BinOp, a: &Expr, b: &Expr, span: Span) -> R<CType> {
        let ta = self.expr(a)?;
        let tb = self.expr(b)?;
        let name = match op {
            BinOp::Or => "OR",
            BinOp::Xor => "XOR",
            BinOp::And => "AND",
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "MOD",
            BinOp::Pow => "**",
            _ => "comparison",
        };
        match op {
            BinOp::And | BinOp::Or | BinOp::Xor => {
                if ta.is_bool() && tb.is_bool() {
                    self.emit(match op {
                        BinOp::And => Op::And,
                        BinOp::Or => Op::Or,
                        _ => Op::Xor,
                    });
                    return Ok(CType::BOOL);
                }
                if ta.is_int() && tb.is_int() {
                    let t = self.common(&ta, &tb, span, name)?;
                    self.emit(match op {
                        BinOp::And => Op::BitAnd,
                        BinOp::Or => Op::BitOr,
                        _ => Op::BitXor,
                    });
                    return Ok(t);
                }
                self.err(span, format!("{name} needs Bool or bit-string operands, found {} and {}", self.tname(&ta), self.tname(&tb)))
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let t = if ta.is_bool() && tb.is_bool() { CType::BOOL } else { self.common(&ta, &tb, span, name)? };
                let c = match op {
                    BinOp::Eq => Cmp::Eq,
                    BinOp::Ne => Cmp::Ne,
                    BinOp::Lt => Cmp::Lt,
                    BinOp::Le => Cmp::Le,
                    BinOp::Gt => Cmp::Gt,
                    _ => Cmp::Ge,
                };
                self.cmp(&t, c, span)?;
                Ok(CType::BOOL)
            }
            BinOp::Pow => {
                let t = if ta == CType::Elem(E::LReal) || tb == CType::Elem(E::LReal) { CType::Elem(E::LReal) } else { CType::REAL };
                if !ta.is_numeric() || !tb.is_numeric() || ta.is_time() || tb.is_time() {
                    return self.err(span, format!("** needs numbers, found {} and {}", self.tname(&ta), self.tname(&tb)));
                }
                self.implicit(&tb, &t, span)?;
                self.emit(Op::Swap);
                self.implicit(&ta, &t, span)?;
                self.emit(Op::Swap);
                self.emit(Op::PowF);
                self.round_if_real(&t);
                Ok(t)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                // Time arithmetic: Time ± Time, Time * / integer.
                let time_int = |x: &CType, y: &CType| x.is_time() && y.is_int();
                if (ta.is_time() && tb.is_time() && matches!(op, BinOp::Add | BinOp::Sub))
                    || (time_int(&ta, &tb) && matches!(op, BinOp::Mul | BinOp::Div))
                    || (time_int(&tb, &ta) && op == BinOp::Mul)
                {
                    self.emit(match op {
                        BinOp::Add => Op::AddI,
                        BinOp::Sub => Op::SubI,
                        BinOp::Mul => Op::MulI,
                        _ => Op::DivI,
                    });
                    self.emit(Op::Wrap(Ty::I32));
                    return Ok(CType::TIME);
                }
                if ta.is_time() || tb.is_time() || !ta.is_numeric() || !tb.is_numeric() {
                    return self.err(span, format!("{name} cannot combine {} and {}", self.tname(&ta), self.tname(&tb)));
                }
                let t = self.common(&ta, &tb, span, name)?;
                if t.is_real() {
                    let o = match op {
                        BinOp::Add => Op::AddF,
                        BinOp::Sub => Op::SubF,
                        BinOp::Mul => Op::MulF,
                        BinOp::Div => Op::DivF,
                        _ => return self.err(span, "MOD needs integer operands"),
                    };
                    self.emit(o);
                    self.round_if_real(&t);
                } else {
                    let u = t.is_unsigned64();
                    self.emit(match op {
                        BinOp::Add => Op::AddI,
                        BinOp::Sub => Op::SubI,
                        BinOp::Mul => Op::MulI,
                        BinOp::Div if u => Op::DivU,
                        BinOp::Div => Op::DivI,
                        _ if u => Op::ModU,
                        _ => Op::ModI,
                    });
                    if t != CType::AnyInt {
                        self.emit(Op::Wrap(t.vm_ty().unwrap()));
                    }
                }
                Ok(t)
            }
        }
    }

    // ---- Calls ------------------------------------------------------------------------

    /// Input arguments of a standard function, by name or position. The names come from
    /// [`STD_FUNCTIONS`](crate::functions::STD_FUNCTIONS); a conversion has just IN.
    fn in_args<'c>(&mut self, c: &'c Call) -> R<Vec<&'c Expr>> {
        let fname = match &c.target {
            CallTarget::Name(n) => n.to_uppercase(),
            _ => String::new(),
        };
        let names = std_function(&fname).map_or(&["IN"][..], |f| f.params);
        let mut out: Vec<Option<&Expr>> = vec![None; names.len()];
        let named = c.args.iter().any(|a| a.name.is_some());
        for (i, a) in c.args.iter().enumerate() {
            let ArgValue::In(e) = &a.value else {
                return self.err(a.span, format!("{fname} has no output parameters"));
            };
            let slot = match &a.name {
                Some(n) => names.iter().position(|p| p.eq_ignore_ascii_case(n)),
                None if !named => (i < names.len()).then_some(i),
                None => return self.err(a.span, "mixing named and positional arguments"),
            };
            match slot {
                Some(s) => out[s] = Some(e),
                None => return self.err(a.span, format!("{fname} takes {} argument(s): {}", names.len(), names.join(", "))),
            }
        }
        if out.iter().any(|a| a.is_none()) {
            return self.err(c.span, format!("{fname} takes {} argument(s): {}", names.len(), names.join(", ")));
        }
        Ok(out.into_iter().map(|a| a.unwrap()).collect())
    }

    fn is_builtin(n: &str) -> bool {
        conversion(n).is_some() || std_function(n).is_some()
    }

    fn builtin(&mut self, n: &str, c: &Call) -> R<CType> {
        let u = n.to_ascii_uppercase();
        if let Some((from, to)) = conversion(&u) {
            let args = self.in_args(c)?;
            self.expr_to(args[0], &CType::Elem(from))?;
            self.explicit(from, to, c.span)?;
            return Ok(CType::Elem(to));
        }
        let math = |f| Some(f);
        let mfn = match u.as_str() {
            "SQRT" => math(MathFn::Sqrt),
            "LN" => math(MathFn::Ln),
            "LOG" => math(MathFn::Log),
            "EXP" => math(MathFn::Exp),
            "SIN" => math(MathFn::Sin),
            "COS" => math(MathFn::Cos),
            "TAN" => math(MathFn::Tan),
            "ASIN" => math(MathFn::Asin),
            "ACOS" => math(MathFn::Acos),
            "ATAN" => math(MathFn::Atan),
            _ => None,
        };
        if let Some(f) = mfn {
            let args = self.in_args(c)?;
            let t = self.expr(args[0])?;
            let target = if t == CType::REAL || t == CType::Elem(E::LReal) {
                t.clone()
            } else if t.is_int() || t.is_real() {
                CType::AnyReal
            } else {
                return self.err(args[0].span, format!("{u} needs a number, found {}", self.tname(&t)));
            };
            if t.is_int() {
                self.emit(Op::I2F);
            }
            self.emit(Op::Math(f));
            self.round_if_real(&target);
            return Ok(target);
        }
        match u.as_str() {
            "ABS" => {
                let args = self.in_args(c)?;
                let t = self.expr(args[0])?;
                if t.is_real() {
                    self.emit(Op::Math(MathFn::Abs));
                } else if t.is_int() || t.is_time() {
                    self.emit(Op::AbsI);
                    if t != CType::AnyInt {
                        self.emit(Op::Wrap(t.vm_ty().unwrap()));
                    }
                } else {
                    return self.err(args[0].span, format!("ABS needs a number, found {}", self.tname(&t)));
                }
                Ok(t)
            }
            "MIN" | "MAX" => {
                let args = self.in_args(c)?;
                let a = self.expr(args[0])?;
                let b = self.expr(args[1])?;
                let t = self.common(&a, &b, c.span, &u)?;
                self.emit(match (u.as_str(), t.is_real()) {
                    ("MIN", true) => Op::MinF,
                    ("MIN", false) => Op::MinI,
                    (_, true) => Op::MaxF,
                    _ => Op::MaxI,
                });
                Ok(t)
            }
            "LIMIT" => {
                let args = self.in_args(c)?;
                let a = self.expr(args[0])?;
                let b = self.expr(args[1])?;
                let t1 = self.common(&a, &b, c.span, "LIMIT")?;
                self.emit(if t1.is_real() { Op::MaxF } else { Op::MaxI });
                let m = self.expr(args[2])?;
                let t = self.common(&t1, &m, c.span, "LIMIT")?;
                self.emit(if t.is_real() { Op::MinF } else { Op::MinI });
                Ok(t)
            }
            "SEL" => {
                let args = self.in_args(c)?;
                self.expr_to(args[0], &CType::BOOL)?;
                let t0 = self.dry(|g| g.expr(args[1]))?;
                let t1 = self.dry(|g| g.expr(args[2]))?;
                let t = match (t0.is_bool() && t1.is_bool(), self.common_ty(&t0, &t1)) {
                    (true, _) => CType::BOOL,
                    (_, Some(t)) => t,
                    _ => return self.err(c.span, format!("SEL: IN0 is {} but IN1 is {}", self.tname(&t0), self.tname(&t1))),
                };
                let jz = self.emit(Op::Jz(0));
                self.expr_to(args[2], &t)?;
                let end = self.emit(Op::Jmp(0));
                self.patch_here(jz);
                self.expr_to(args[1], &t)?;
                self.patch_here(end);
                Ok(t)
            }
            "SHL" | "SHR" | "ROL" | "ROR" => {
                let args = self.in_args(c)?;
                let t = self.expr(args[0])?;
                if !t.is_int() || t == CType::AnyInt {
                    return self.err(args[0].span, format!("{u} needs a typed bit string (e.g. a Word variable), found {}", self.tname(&t)));
                }
                let tn = self.expr(args[1])?;
                if !tn.is_int() {
                    return self.err(args[1].span, format!("{u}: N must be an integer"));
                }
                let ty = t.vm_ty().unwrap();
                self.emit(match u.as_str() {
                    "SHL" => Op::Shl(ty),
                    "SHR" => Op::Shr(ty),
                    "ROL" => Op::Rol(ty),
                    _ => Op::Ror(ty),
                });
                Ok(t)
            }
            "SWAP" => {
                let args = self.in_args(c)?;
                let t = self.expr(args[0])?;
                let ty = match t.vm_ty() {
                    Some(ty) if t.is_int() && t != CType::AnyInt && matches!(ty.bytes(), 2 | 4) => ty,
                    _ => return self.err(args[0].span, format!("SWAP needs a 16- or 32-bit value (Word, Int, DWord, DInt…), found {}", self.tname(&t))),
                };
                // 16 bits: rotate by 8. 32 bits (ABCD → DCBA): (ROL 8 AND 16#00FF00FF) OR (ROR 8 AND 16#FF00FF00).
                // Needs no new VM instruction, so older runtimes run it too.
                self.emit(Op::PushI(8));
                if ty.bytes() == 2 {
                    self.emit(Op::Rol(ty));
                } else {
                    self.emit(Op::Over);
                    self.emit(Op::Swap);
                    self.emit(Op::Rol(ty));
                    self.emit(Op::PushI(0x00FF_00FF));
                    self.emit(Op::BitAnd);
                    self.emit(Op::Swap);
                    self.emit(Op::PushI(8));
                    self.emit(Op::Ror(ty));
                    self.emit(Op::PushI(0xFF00_FF00));
                    self.emit(Op::BitAnd);
                    self.emit(Op::BitOr);
                    self.emit(Op::Wrap(ty));
                }
                Ok(t)
            }
            "TRUNC" | "ROUND" => {
                let args = self.in_args(c)?;
                let t = self.expr(args[0])?;
                if t.is_real() {
                    self.emit(if u == "TRUNC" { Op::F2I } else { Op::F2IRound });
                    self.emit(Op::Wrap(Ty::I32));
                } else if !t.is_int() {
                    return self.err(args[0].span, format!("{u} needs a number"));
                }
                Ok(CType::DINT)
            }
            "EXPT" => {
                let args = self.in_args(c)?;
                self.binary(BinOp::Pow, args[0], args[1], c.span)
            }
            "COM_READ" | "COM_WRITE" => {
                self.com(c, u == "COM_WRITE", true)?;
                Ok(CType::INT)
            }
            "NORM_X" => self.norm_x(c),
            "SCALE_X" => self.scale_x(c, None),
            "SET_CLOCK" => {
                // SET_CLOCK(DATE := …, TOD := …): local date and time; returns an Int status.
                let args = self.in_args(c)?;
                let Some(at) = self.cx.clock else {
                    return self.err(c.span, "internal: no clock area for SET_CLOCK");
                };
                self.emit(Op::Addr(Base::Abs, bits(at)));
                self.expr_to(args[0], &CType::Elem(E::Date))?;
                self.expr_to(args[1], &CType::Elem(E::Tod))?;
                self.emit(Op::SetClock);
                Ok(CType::INT)
            }
            _ => self.err(c.span, format!("{u} is not supported yet")),
        }
    }

    /// `COM_Read(LADDR := …, LEN := …, RECORD => …)` and `COM_Write(LADDR := …, LEN := …,
    /// RECORD := …)`: copies between the process image and a record, laid out as Siemens
    /// PLCs do (see [`crate::com`]). LADDR and LEN are constants, so the whole transfer is
    /// planned here and made of plain loads and stores, which every runtime has. LADDR can
    /// also be an HW_IO input: then there is one plan for each address the calls give it. With
    /// `status`, pushes RET_VAL.
    fn com(&mut self, c: &Call, write: bool, status: bool) -> R<()> {
        use crate::com;
        let (fname, area) = if write { ("COM_Write", "Q") } else { ("COM_Read", "I") };
        let (mut laddr, mut len, mut record) = (None, None, None);
        for a in &c.args {
            let Some(n) = &a.name else {
                return self.err(a.span, format!("{fname} needs named parameters: LADDR, LEN (optional), RECORD"));
            };
            match (n.to_ascii_uppercase().as_str(), &a.value) {
                ("LADDR", ArgValue::In(e)) => laddr = Some(e),
                ("LEN", ArgValue::In(e)) => len = Some(e),
                ("RECORD", _) => record = Some(self.arg_var(a)?),
                ("LADDR" | "LEN", _) => return self.err(a.span, format!("{n} is an input: use :=")),
                _ => return self.err(a.span, format!("{fname} has no parameter {n}; it has LADDR, LEN (optional) and RECORD")),
            }
        }
        let (Some(laddr), Some(record)) = (laddr, record) else {
            return self.err(c.span, format!("{fname} needs LADDR and RECORD"));
        };

        // The first byte: a constant, or an address or tag in the area. An HW_IO input has
        // one of the addresses that the calls give it.
        let (start, size) = if write { (Q_START, Q_SIZE) } else { (I_START, I_SIZE) };
        let param = self.hw_param(laddr);
        let mut firsts: Vec<u32> = Vec::new();
        if param.is_none() {
            match self.io_byte(laddr) {
                Some((byte, output)) if output.is_none_or(|o| o == write) => firsts.push(byte),
                _ => {
                    let m = format!(
                        "LADDR must be a constant byte number (0..{}), an address like %{area}B4 or a tag there, or an input of this block of type HW_IO",
                        size - 1
                    );
                    return self.err(laddr.span, m);
                }
            }
        }

        // The record's values and how many bytes to transfer.
        let ty = self.var_type(record)?;
        let (fields, total) = match com::wire_layout(&ty, &self.cx.layouts) {
            Ok(l) => l,
            Err(m) => return self.err(record.span, format!("RECORD: {m}")),
        };
        let n = match len {
            None => total,
            Some(e) => match self.const_int(e) {
                Some(n) if (1..=total as i64).contains(&n) => n as u32,
                Some(n) => return self.err(e.span, format!("LEN is {n}, but RECORD ({}) holds {total} byte(s)", self.tname(&ty))),
                None => return self.err(e.span, "LEN must be a constant number of bytes"),
            },
        };
        let past_end = |first: u32| format!("{n} byte(s) from %{area}B{first} go past the end of the process image (%{area}B{})", size - 1);
        if let Some(p) = &param {
            let block = self.info.name.clone();
            let mut ok = true;
            for a in self.cx.hw_addrs.get(p).into_iter().flatten() {
                let message = if a.output.is_some_and(|o| o != write) {
                    let given = if write { "I" } else { "Q" };
                    format!("{} of \"{block}\" is given %{given}B{}, but {fname} there needs an address like %{area}B{}", p.1.to_uppercase(), a.byte, a.byte)
                } else if a.byte + n > size {
                    format!("{} of \"{block}\": {}", p.1.to_uppercase(), past_end(a.byte))
                } else {
                    if !firsts.contains(&a.byte) {
                        firsts.push(a.byte);
                    }
                    continue;
                };
                // Reported at the call, where the address is.
                self.errors.push(CompileError { block: Some(a.block), detail: a.detail.clone(), message });
                ok = false;
            }
            if !ok {
                return Err(());
            }
        } else if firsts[0] + n > size {
            return self.err(laddr.span, past_end(firsts[0]));
        }
        let mut plans = Vec::new();
        for first in firsts {
            match com::plan(self.cx.project, write, first, n, &fields) {
                Ok(s) => plans.push((first, s)),
                Err(m) => return self.err(len.map_or(c.span, |e| e.span), m),
            }
        }

        let rec = self.var(record)?;
        if !write
            && let Place::Direct(Base::Abs, o) = rec.place
            && self.cx.system.is_some_and(|at| (bits(at)..bits(at + 8)).contains(&o))
        {
            return self.err(record.span, "system tags are read-only");
        }
        if let Place::Const(_) = rec.place {
            return self.err(record.span, "RECORD must be a DB or another variable, not a constant");
        }
        let rec = self.spill(rec);
        // With an HW_IO input: the transfer for the address it has in this call.
        let mut done = Vec::new();
        for (first, steps) in plans {
            let next = if param.is_some() {
                self.expr(laddr)?;
                self.emit(Op::PushI(first as i64));
                self.emit(Op::CmpI(Cmp::Eq));
                Some(self.emit(Op::Jz(0)))
            } else {
                None
            };
            for s in steps {
                let image = Lv { place: Place::Direct(Base::Abs, bits(start) + s.image), ty: CType::INT };
                let place = self.offset(rec.place.clone(), s.record);
                let mem = Lv { place, ty: CType::INT };
                let (from, to) = if write { (mem, image) } else { (image, mem) };
                self.load_as(&from, s.ty);
                self.store_as(&to, s.ty);
            }
            if status {
                self.emit(Op::PushI((start + first) as i64));
                self.emit(Op::PushI(n as i64));
                self.emit(Op::IoStatus);
            }
            if let Some(next) = next {
                done.push(self.emit(Op::Jmp(0)));
                self.patch_here(next);
            }
        }
        if param.is_some() {
            // An address no call gives, e.g. changed from outside: nothing is copied.
            if status {
                self.emit(Op::PushI(plc_vm::profinet::COM_ADDRESS_FAULT as i64));
            }
            for d in done {
                self.patch_here(d);
            }
        }
        Ok(())
    }

    /// The HW_IO input of this block that `e` is, if it is one.
    fn hw_param(&self, e: &Expr) -> Option<HwParam> {
        let ExprKind::Var(VarRef { root: Root::Local(n) | Root::Bare(n), path, .. }) = &e.kind else { return None };
        let v = self.info.var(n).filter(|v| path.is_empty() && v.section == Section::Input && v.ty == CType::Elem(E::HwIo))?;
        Some((self.info.name.to_ascii_lowercase(), v.name.to_ascii_lowercase()))
    }

    /// The IO byte that a constant, an address or a tag names, and whether it is an output
    /// (a plain number doesn't say).
    fn io_byte(&mut self, e: &Expr) -> Option<(u32, Option<bool>)> {
        if let Some(v) = self.const_int(e) {
            return u32::try_from(v).ok().filter(|b| *b < I_SIZE.min(Q_SIZE)).map(|b| (b, None));
        }
        let ExprKind::Var(v) = &e.kind else { return None };
        let Ok(Lv { place: Place::Direct(Base::Abs, a), .. }) = self.dry(|g| g.var(v)) else { return None };
        let byte = a / 8;
        if a % 8 != 0 {
            None
        } else if (I_START..I_START + I_SIZE).contains(&byte) {
            Some((byte - I_START, Some(false)))
        } else if (Q_START..Q_START + Q_SIZE).contains(&byte) {
            Some((byte - Q_START, Some(true)))
        } else {
            None
        }
    }

    /// Pushes the address given to the HW_IO input `param` of block `callee`, and notes it.
    fn hw_arg(&mut self, callee: &str, param: &str, e: &Expr) -> R<()> {
        let arg = if let Some(own) = self.hw_param(e) {
            self.expr(e)?;
            HwArg::Param(own)
        } else if let Some((byte, output)) = self.io_byte(e) {
            self.emit(Op::PushI(byte as i64));
            HwArg::Addr(HwAddr { byte, output, block: self.info.id, detail: self.place(e.span) })
        } else {
            return self.err(
                e.span,
                format!("{param} needs an IO address: a tag in the inputs or outputs that starts at a byte, an address like %IB4, a constant byte number (0..{}), or an HW_IO input of this block", I_SIZE - 1),
            );
        };
        self.cx.hw_calls.borrow_mut().push(((callee.to_ascii_lowercase(), param.to_ascii_lowercase()), arg));
        Ok(())
    }

    /// Pushes the value at a (not stacked) place, read as `ty`.
    fn load_as(&mut self, lv: &Lv, ty: Ty) {
        if let Place::Direct(b, o) = lv.place {
            self.emit(Op::Load(ty, b, o));
        } else {
            self.materialize(&lv.place);
            self.emit(Op::LoadInd(ty));
        }
    }

    /// Pops a value into a (not stacked) place, written as `ty`.
    fn store_as(&mut self, lv: &Lv, ty: Ty) {
        if let Place::Direct(b, o) = lv.place {
            self.emit(Op::Store(ty, b, o));
        } else {
            self.materialize(&lv.place);
            self.emit(Op::Swap);
            self.emit(Op::StoreInd(ty));
        }
    }

    /// Evaluates a NORM_X / SCALE_X argument as an LReal.
    fn num_arg(&mut self, fname: &str, e: &Expr) -> R<()> {
        let t = self.expr(e)?;
        if !(t.is_int() || t.is_real()) || t.is_time() {
            return self.err(e.span, format!("{fname} needs a number, found {}", self.tname(&t)));
        }
        self.implicit(&t, &CType::Elem(E::LReal), e.span)
    }

    /// `NORM_X(MIN, VALUE, MAX)` = (VALUE - MIN) / (MAX - MIN), as a Real
    /// (an LReal if any argument is one).
    fn norm_x(&mut self, c: &Call) -> R<CType> {
        let args = self.in_args(c)?;
        let mut lreal = false;
        for a in &args {
            lreal |= self.dry(|g| g.expr(a))? == CType::Elem(E::LReal);
        }
        // [min] [min min] [min min v] [min v min] [min v-min] [v-min min]
        // [d min max] [d max min] [d max-min] [d/(max-min)]
        self.num_arg("NORM_X", args[0])?;
        self.emit(Op::Dup);
        self.num_arg("NORM_X", args[1])?;
        self.emit(Op::Swap);
        self.emit(Op::SubF);
        self.emit(Op::Swap);
        self.num_arg("NORM_X", args[2])?;
        self.emit(Op::Swap);
        self.emit(Op::SubF);
        self.emit(Op::DivF);
        let t = if lreal { CType::Elem(E::LReal) } else { CType::REAL };
        self.round_if_real(&t);
        Ok(t)
    }

    /// `SCALE_X(MIN, VALUE, MAX)` = VALUE * (MAX - MIN) + MIN. The result has type
    /// `out` when the destination is known (an integer result is rounded and limited
    /// to the type's range), else the common type of MIN and MAX.
    fn scale_x(&mut self, c: &Call, out: Option<&CType>) -> R<CType> {
        let args = self.in_args(c)?;
        let t = match out {
            Some(t) => t.clone(),
            None => {
                let a = self.dry(|g| g.expr(args[0]))?;
                let b = self.dry(|g| g.expr(args[2]))?;
                match self.common_ty(&a, &b) {
                    Some(t) if (t.is_int() || t.is_real()) && !t.is_time() && t != CType::AnyInt => t,
                    _ => CType::AnyReal,
                }
            }
        };
        // [min] [min min] [min min max] [min max min] [min max-min] [min d v] [min d*v] [res]
        self.num_arg("SCALE_X", args[0])?;
        self.emit(Op::Dup);
        self.num_arg("SCALE_X", args[2])?;
        self.emit(Op::Swap);
        self.emit(Op::SubF);
        self.num_arg("SCALE_X", args[1])?;
        self.emit(Op::MulF);
        self.emit(Op::AddF);
        if t.is_real() {
            self.round_if_real(&t);
        } else {
            self.emit(Op::F2IRound);
            if let CType::Elem(e) = &t {
                let (lo, hi) = int_range(*e);
                if int_info(*e).0 < 8 {
                    self.emit(Op::PushI(lo as i64));
                    self.emit(Op::MaxI);
                    self.emit(Op::PushI(hi as i64));
                    self.emit(Op::MinI);
                }
            }
            self.emit(Op::Wrap(t.vm_ty().unwrap()));
        }
        Ok(t)
    }

    /// Generates a call; returns the type of its return value, if any.
    fn call(&mut self, c: &Call) -> R<Option<CType>> {
        let cx = self.cx;
        match &c.target {
            CallTarget::Name(n) if Self::is_builtin(n) => self.builtin(n, c).map(Some),
            CallTarget::Name(n) | CallTarget::Global(n) => {
                if let Some(b) = cx.block(n) {
                    match b.ty {
                        BlockType::Fc => self.fc_call(b, c),
                        BlockType::Fb => {
                            self.err(c.span, format!("FB \"{n}\" needs instance data: call its instance DB, or a static variable of type \"{n}\""))
                        }
                        _ => self.err(c.span, format!("\"{n}\" is an organization block; OBs are called by the system")),
                    }
                } else if let Some(lv) = self.global_lv(n) {
                    self.fb_call(lv, c).map(|_| None)
                } else if StdFb::from_name(n).is_some() {
                    self.err(c.span, format!("{} needs an instance: declare a static variable of type {} and call it", n.to_uppercase(), n.to_uppercase()))
                } else {
                    self.err(c.span, format!("unknown function '{n}'"))
                }
            }
            CallTarget::Instance(v) => {
                let lv = self.var(v)?;
                self.fb_call(lv, c).map(|_| None)
            }
        }
    }

    fn arg_var<'c>(&mut self, a: &'c Arg) -> R<&'c VarRef> {
        match &a.value {
            ArgValue::Out(v) => Ok(v),
            ArgValue::In(Expr { kind: ExprKind::Var(v), .. }) => Ok(v),
            _ => self.err(a.span, format!("parameter {} needs a variable", a.name.as_deref().unwrap_or("?"))),
        }
    }

    /// Pushes the address of a variable passed by reference, checking its type.
    fn push_ref(&mut self, a: &Arg, ty: &CType) -> R<()> {
        let v = self.arg_var(a)?;
        let lv = self.var(v)?;
        if lv.ty != *ty {
            return self.err(a.span, format!("parameter {} is {}, but the variable is {}", a.name.as_deref().unwrap_or("?"), self.tname(ty), self.tname(&lv.ty)));
        }
        if matches!(lv.place, Place::Const(_)) {
            return self.err(a.span, "a constant cannot be passed by reference");
        }
        self.materialize(&lv.place);
        Ok(())
    }

    fn fc_call(&mut self, b: &BlockInfo, c: &Call) -> R<Option<CType>> {
        let params: Vec<&LocalVar> = b.vars.iter().filter(|v| matches!(v.section, Section::Input | Section::Output | Section::InOut)).collect();
        let positional = c.args.iter().all(|a| a.name.is_none());
        let inputs: Vec<&&LocalVar> = params.iter().filter(|p| p.section == Section::Input).collect();
        let mut matched: Vec<Option<&Arg>> = vec![None; params.len()];
        for (i, a) in c.args.iter().enumerate() {
            let slot = match &a.name {
                Some(n) => params.iter().position(|p| p.name.eq_ignore_ascii_case(n)),
                None if positional => inputs.get(i).and_then(|inp| params.iter().position(|p| p.name == inp.name)),
                None => return self.err(a.span, "mixing named and positional arguments"),
            };
            match slot {
                Some(s) => matched[s] = Some(a),
                None => {
                    let what = a.name.clone().map_or_else(|| "this many arguments".to_string(), |n| format!("a parameter '{n}'"));
                    return self.err(a.span, format!("\"{}\" has no {what}", b.name));
                }
            }
        }
        let mut ok = true;
        for (p, a) in params.iter().zip(&matched) {
            let r = match (p.section, &p.loc, a) {
                (Section::Input, Loc::Frame(_), Some(a)) => match &a.value {
                    ArgValue::In(e) if p.ty == CType::Elem(E::HwIo) => self.hw_arg(&b.name, &p.name, e),
                    ArgValue::In(e) => self.expr_to(e, &p.ty),
                    ArgValue::Out(_) => self.err(a.span, format!("{} is an input: use :=", p.name)),
                },
                (Section::Input, _, None) if p.ty == CType::Elem(E::HwIo) => {
                    self.err(c.span, format!("{} of \"{}\" needs an IO address", p.name, b.name))
                }
                (Section::Input, Loc::Frame(_), None) => {
                    self.push_const(ConstVal::Int(0), &p.ty);
                    if p.ty.is_real() {
                        self.code.pop();
                        self.emit(Op::PushF(0.0));
                    }
                    Ok(())
                }
                (_, _, Some(a)) => self.push_ref(a, &p.ty),
                (Section::Output, _, None) => {
                    let (s, al) = size_align(&p.ty, &self.cx.layouts);
                    let t = self.temp(s, al);
                    self.emit(Op::Addr(Base::Frame, bits(t)));
                    Ok(())
                }
                (_, _, None) => self.err(c.span, format!("in/out parameter {} of \"{}\" must be connected", p.name, b.name)),
            };
            ok &= r.is_ok();
        }
        if !ok {
            return Err(());
        }
        self.emit(Op::Call(b.func));
        Ok(b.ret.as_ref().map(|(t, _)| t.clone()))
    }

    /// Calls an FB (user or standard) on an instance.
    fn fb_call(&mut self, inst: Lv, c: &Call) -> R<()> {
        let CType::Fb(kind) = inst.ty else {
            return self.err(c.span, format!("a {} cannot be called", self.tname(&inst.ty)));
        };
        let inst = self.spill(inst);
        let params = self.fb_params(kind);
        let mut outs = Vec::new();
        let mut ok = true;
        for a in &c.args {
            let Some(name) = &a.name else {
                ok = false;
                let _ = self.err::<()>(a.span, "FB parameters must be named: NAME := value");
                continue;
            };
            let Some(p) = params.iter().find(|p| p.name.eq_ignore_ascii_case(name) && p.section != Section::Static) else {
                ok = false;
                let _ = self.err::<()>(a.span, format!("{} has no parameter '{name}'", self.tname(&inst.ty)));
                continue;
            };
            let r = match p.section {
                Section::Output => match self.arg_var(a) {
                    Ok(v) => {
                        outs.push((p, v));
                        Ok(())
                    }
                    Err(()) => Err(()),
                },
                Section::InOut => self.push_ref(a, &p.ty).and_then(|_| {
                    let place = self.offset(inst.place.clone(), bits(p.offset));
                    self.store_top(&Lv { place, ty: CType::Elem(E::UDInt) }, a.span)
                }),
                _ => match &a.value {
                    ArgValue::In(e) if p.ty == CType::Elem(E::HwIo) => {
                        let fb = self.tname(&inst.ty);
                        self.hw_arg(fb.trim_matches('"'), &p.name, e).map(|_| {
                            let place = self.offset(inst.place.clone(), bits(p.offset));
                            self.store_as(&Lv { place, ty: p.ty.clone() }, Ty::U16);
                        })
                    }
                    ArgValue::In(e) => self.expr_to(e, &p.ty).and_then(|_| {
                        let place = self.offset(inst.place.clone(), bits(p.offset));
                        self.store_top(&Lv { place, ty: p.ty.clone() }, a.span)
                    }),
                    ArgValue::Out(_) => self.err(a.span, format!("{name} is an input: use :=")),
                },
            };
            ok &= r.is_ok();
        }
        for p in params.iter().filter(|p| p.section == Section::Input && p.ty == CType::Elem(E::HwIo)) {
            if !c.args.iter().any(|a| a.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&p.name))) {
                let _ = self.err::<()>(c.span, format!("{} of {} needs an IO address", p.name, self.tname(&inst.ty)));
                ok = false;
            }
        }
        if params.iter().any(|p| p.section == Section::InOut && !c.args.iter().any(|a| a.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&p.name)))) {
            // An unconnected in/out keeps the pointer of the previous call, as on a real PLC,
            // but a first call would use address 0: require it.
            let p = params.iter().find(|p| p.section == Section::InOut).unwrap();
            let _ = self.err::<()>(c.span, format!("in/out parameter {} must be connected", p.name));
            ok = false;
        }
        if !ok {
            return Err(());
        }
        self.materialize(&inst.place);
        match kind {
            FbKind::User(id) => {
                let func = self.cx.block(&self.cx.layouts[id].name).unwrap().func;
                self.emit(Op::CallFb(func));
            }
            FbKind::Std(s) => {
                self.emit(Op::StdFb(s));
            }
        }
        for (p, v) in outs {
            self.fb_out(&inst, p.offset, &p.ty, v)?;
        }
        Ok(())
    }

    /// Copies an FB output field to a variable.
    fn fb_out(&mut self, inst: &Lv, offset: u32, ty: &CType, v: &VarRef) -> R<()> {
        let target = self.var_type(v)?;
        let place = self.offset(inst.place.clone(), bits(offset));
        self.load(&Lv { place, ty: ty.clone() }, v.span)?;
        self.implicit(ty, &target, v.span)?;
        let lv = self.var(v)?;
        self.store_top(&lv, v.span)
    }

    /// Moves a stack address into a frame temp so it can be used repeatedly.
    fn spill(&mut self, lv: Lv) -> Lv {
        if lv.place != Place::Stack {
            return lv;
        }
        let t = self.temp(4, 4);
        self.emit(Op::Store(Ty::U32, Base::Frame, bits(t)));
        Lv { place: Place::Ptr(Base::Frame, bits(t), 0), ty: lv.ty }
    }

    // ---- Statements -------------------------------------------------------------------

    fn stmts(&mut self, s: &[Stmt]) {
        for st in s {
            let _ = self.stmt(st);
        }
    }

    fn stmt(&mut self, s: &Stmt) -> R<()> {
        let line = line_col(&self.src, s.span.start).0 as u32;
        self.mark(SrcLoc::Line(line));
        match &s.kind {
            StmtKind::Assign(v, e) => self.assign(v, e),
            StmtKind::Call(c) => {
                if let CallTarget::Name(n) = &c.target
                    && let Some(write) = com_call(n)
                {
                    return self.com(c, write, false);
                }
                if self.call(c)?.is_some() {
                    self.emit(Op::Pop);
                }
                Ok(())
            }
            StmtKind::If { branches, otherwise } => {
                let mut ends = Vec::new();
                for (cond, body) in branches {
                    let _ = self.expr_to(cond, &CType::BOOL);
                    let jz = self.emit(Op::Jz(0));
                    self.stmts(body);
                    ends.push(self.emit(Op::Jmp(0)));
                    self.patch_here(jz);
                }
                self.stmts(otherwise);
                for e in ends {
                    self.patch_here(e);
                }
                Ok(())
            }
            StmtKind::Case { selector, arms, otherwise } => {
                let t = self.expr(selector)?;
                if !t.is_int() {
                    return self.err(selector.span, format!("CASE needs an integer selector, found {}", self.tname(&t)));
                }
                let mut ends = Vec::new();
                for (labels, body) in arms {
                    let mut to_body = Vec::new();
                    for l in labels {
                        let (a, b) = match l {
                            CaseLabel::Value(e) => (e, e),
                            CaseLabel::Range(a, b) => (a, b),
                        };
                        let (Some(lo), Some(hi)) = (self.const_int(a), self.const_int(b)) else {
                            let _ = self.err::<()>(a.span, "CASE labels must be integer constants");
                            continue;
                        };
                        self.emit(Op::Dup);
                        if lo == hi {
                            self.emit(Op::PushI(lo));
                            self.emit(Op::CmpI(Cmp::Eq));
                        } else {
                            self.emit(Op::PushI(lo));
                            self.emit(Op::CmpI(Cmp::Ge));
                            self.emit(Op::Over);
                            self.emit(Op::PushI(hi));
                            self.emit(Op::CmpI(Cmp::Le));
                            self.emit(Op::And);
                        }
                        to_body.push(self.emit(Op::Jnz(0)));
                    }
                    let next = self.emit(Op::Jmp(0));
                    for j in to_body {
                        self.patch_here(j);
                    }
                    self.emit(Op::Pop);
                    self.stmts(body);
                    ends.push(self.emit(Op::Jmp(0)));
                    self.patch_here(next);
                }
                self.emit(Op::Pop);
                self.stmts(otherwise);
                for e in ends {
                    self.patch_here(e);
                }
                Ok(())
            }
            StmtKind::For { var, from, to, by, body } => {
                let lv = self.var(var)?;
                if !matches!(lv.place, Place::Direct(..)) || !lv.ty.is_int() {
                    return self.err(var.span, "the FOR variable must be a plain integer variable");
                }
                let step = match by {
                    Some(e) => match self.const_int(e) {
                        Some(0) => return self.err(e.span, "the FOR step cannot be 0"),
                        Some(v) => v,
                        None => return self.err(e.span, "the FOR step must be a constant"),
                    },
                    None => 1,
                };
                self.expr_to(from, &lv.ty)?;
                self.store_top(&lv, var.span)?;
                let top = self.here();
                self.load(&lv, var.span)?;
                self.expr_to(to, &lv.ty)?;
                self.cmp(&lv.ty, if step > 0 { Cmp::Le } else { Cmp::Ge }, s.span)?;
                let jz = self.emit(Op::Jz(0));
                self.loops.push(LoopCtx::default());
                self.stmts(body);
                let ctx = self.loops.pop().unwrap();
                for c in ctx.continues {
                    self.patch_here(c);
                }
                self.load(&lv, var.span)?;
                self.emit(Op::PushI(step));
                self.emit(Op::AddI);
                self.emit(Op::Wrap(lv.ty.vm_ty().unwrap()));
                self.store_top(&lv, var.span)?;
                self.emit(Op::Jmp(top));
                self.patch_here(jz);
                for e in ctx.exits {
                    self.patch_here(e);
                }
                Ok(())
            }
            StmtKind::While { cond, body } => {
                let top = self.here();
                let _ = self.expr_to(cond, &CType::BOOL);
                let jz = self.emit(Op::Jz(0));
                self.loops.push(LoopCtx::default());
                self.stmts(body);
                let ctx = self.loops.pop().unwrap();
                for c in ctx.continues {
                    self.patch(c, top);
                }
                self.emit(Op::Jmp(top));
                self.patch_here(jz);
                for e in ctx.exits {
                    self.patch_here(e);
                }
                Ok(())
            }
            StmtKind::Repeat { body, until } => {
                let top = self.here();
                self.loops.push(LoopCtx::default());
                self.stmts(body);
                let ctx = self.loops.pop().unwrap();
                for c in ctx.continues {
                    self.patch_here(c);
                }
                let _ = self.expr_to(until, &CType::BOOL);
                self.emit(Op::Jz(top));
                for e in ctx.exits {
                    self.patch_here(e);
                }
                Ok(())
            }
            StmtKind::Exit | StmtKind::Continue => {
                if self.loops.is_empty() {
                    return self.err(s.span, "EXIT and CONTINUE are only allowed inside a loop");
                }
                let j = self.emit(Op::Jmp(0));
                let l = self.loops.last_mut().unwrap();
                if s.kind == StmtKind::Exit { l.exits.push(j) } else { l.continues.push(j) }
                Ok(())
            }
            StmtKind::Return => {
                let j = self.emit(Op::Jmp(0));
                self.returns.push(j);
                Ok(())
            }
        }
    }

    // ---- Ladder -----------------------------------------------------------------------

    pub fn ladder_block(&mut self, networks: &[Network]) -> Result<(), Vec<CompileError>> {
        self.prologue();
        for (i, n) in networks.iter().enumerate() {
            self.network = Some(i);
            if n.elements.is_empty() {
                continue;
            }
            self.mark(SrcLoc::Network(i as u32));
            self.emit(Op::PushI(1));
            self.series(&n.elements, &mut Vec::new());
            self.emit(Op::Pop);
        }
        self.network = None;
        self.operand = None;
        self.epilogue();
        self.finish()
    }

    fn series(&mut self, elems: &[LadElem], path: &mut Vec<usize>) {
        for (i, e) in elems.iter().enumerate() {
            path.push(i);
            let _ = self.element(e, path);
            let slot = *self.trace_slots;
            *self.trace_slots += 1;
            self.emit(Op::Trace(slot));
            self.debug.traces.insert((self.info.id, self.network.unwrap(), path.clone()), slot);
            path.pop();
        }
    }

    fn set_operand(&mut self, s: &str) {
        self.operand = Some(if s.trim().is_empty() { "(empty operand)".into() } else { s.trim().to_string() });
    }

    fn operand_expr(&mut self, s: &str) -> R<Expr> {
        self.set_operand(s);
        if s.trim().is_empty() {
            return self.err(Span::default(), "an operand is required");
        }
        match parser::parse_expr(s) {
            Ok(e) => Ok(e),
            Err(e) => self.err(e.span, e.message),
        }
    }

    fn operand_ref(&mut self, s: &str) -> R<VarRef> {
        let e = self.operand_expr(s)?;
        match e.kind {
            ExprKind::Var(v) => Ok(v),
            _ => self.err(e.span, "a variable is required here"),
        }
    }

    fn bool_operand(&mut self, s: &str) -> R<VarRef> {
        let v = self.operand_ref(s)?;
        let t = self.var_type(&v)?;
        if !t.is_bool() {
            return self.err(v.span, format!("expected a Bool, found {}", self.tname(&t)));
        }
        Ok(v)
    }

    fn element(&mut self, e: &LadElem, path: &mut Vec<usize>) -> R<()> {
        match e {
            LadElem::Contact { kind, operand, edge_mem } => {
                let v = self.bool_operand(operand)?;
                let lv = self.var(&v)?;
                self.load(&lv, v.span)?;
                match kind {
                    ContactKind::No => {}
                    ContactKind::Nc => {
                        self.emit(Op::Not);
                    }
                    ContactKind::Pos | ContactKind::Neg => {
                        if edge_mem.trim().is_empty() {
                            return self.err(v.span, "an edge contact needs an edge memory bit");
                        }
                        let m = self.bool_operand(edge_mem)?;
                        let ml = self.var(&m)?;
                        self.load(&ml, m.span)?;
                        if *kind == ContactKind::Pos {
                            // edge = op AND NOT mem; mem := op
                            self.emit(Op::Not);
                            self.emit(Op::Over);
                            let ml = self.var(&m)?;
                            self.store_top(&ml, m.span)?;
                        } else {
                            // edge = NOT op AND mem; mem := op
                            self.emit(Op::Over);
                            let ml = self.var(&m)?;
                            self.store_top(&ml, m.span)?;
                            self.emit(Op::Swap);
                            self.emit(Op::Not);
                        }
                        self.emit(Op::And);
                    }
                }
                self.emit(Op::And);
                Ok(())
            }
            LadElem::Coil { kind, operand } => {
                let v = self.bool_operand(operand)?;
                match kind {
                    CoilKind::Normal | CoilKind::Negated => {
                        self.emit(Op::Dup);
                        if *kind == CoilKind::Negated {
                            self.emit(Op::Not);
                        }
                        let lv = self.var(&v)?;
                        self.store_top(&lv, v.span)
                    }
                    CoilKind::Set | CoilKind::Reset => {
                        self.emit(Op::Dup);
                        let skip = self.emit(Op::Jz(0));
                        self.emit(Op::PushI((*kind == CoilKind::Set) as i64));
                        let lv = self.var(&v)?;
                        let r = self.store_top(&lv, v.span);
                        self.patch_here(skip);
                        r
                    }
                }
            }
            LadElem::Parallel(branches) => {
                self.emit(Op::PushI(0));
                for (j, br) in branches.iter().enumerate() {
                    self.emit(Op::Over);
                    path.push(j);
                    self.series(br, path);
                    path.pop();
                    self.emit(Op::Or);
                }
                self.emit(Op::Swap);
                self.emit(Op::Pop);
                Ok(())
            }
            LadElem::Box(b) => self.lad_box(b),
        }
    }

    fn pin<'b>(b: &'b FuncBox, name: &str) -> &'b str {
        b.pins.iter().find(|p| p.name.eq_ignore_ascii_case(name)).map_or("", |p| p.operand.trim())
    }

    fn lad_box(&mut self, b: &FuncBox) -> R<()> {
        match &b.kind {
            BoxKind::Ton | BoxKind::Tof | BoxKind::Tp | BoxKind::Ctu | BoxKind::Ctd | BoxKind::Tpo(_) => {
                let want = match &b.kind {
                    BoxKind::Ton => StdFb::Ton,
                    BoxKind::Tof => StdFb::Tof,
                    BoxKind::Tp => StdFb::Tp,
                    BoxKind::Ctu => StdFb::Ctu,
                    BoxKind::Tpo(t) => StdFb::from_name(t.fb_name()).expect("every TPO has a standard FB"),
                    _ => StdFb::Ctd,
                };
                let v = self.operand_ref(&b.instance)?;
                let inst = self.var(&v)?;
                if inst.ty != CType::Fb(FbKind::Std(want)) {
                    return self.err(v.span, format!("the instance must be a {}, found {}", want.name(), self.tname(&inst.ty)));
                }
                let inst = self.spill(inst);
                let field = |g: &mut Self, name: &str| {
                    let (_, ty, off, _) = want.field(name).unwrap();
                    let fp = g.fb_params(FbKind::Std(want)).into_iter().find(|p| p.name == name).unwrap();
                    let place = g.offset(inst.place.clone(), bits(off));
                    let _ = ty;
                    Lv { place, ty: fp.ty }
                };
                // Power flow drives IN / CU / CD.
                let pin_in = field(self, want.power_input());
                self.store_top(&pin_in, v.span)?;
                let mut ok = true;
                for p in b.pins.iter().filter(|p| p.dir == PinDir::In && !p.operand.trim().is_empty()) {
                    let Some(_) = want.field(&p.name) else { continue };
                    let r = self.operand_expr(&p.operand).and_then(|e| {
                        let f = field(self, want.field(&p.name).unwrap().0);
                        self.expr_to(&e, &f.ty)?;
                        self.store_top(&f, e.span)
                    });
                    ok &= r.is_ok();
                }
                self.materialize(&inst.place);
                self.emit(Op::StdFb(want));
                for p in b.pins.iter().filter(|p| p.dir == PinDir::Out && !p.operand.trim().is_empty()) {
                    let Some((fname, _, off, _)) = want.field(&p.name) else { continue };
                    let ty = field(self, fname).ty;
                    let r = self.operand_ref(&p.operand).and_then(|t| self.fb_out(&inst, off, &ty, &t));
                    ok &= r.is_ok();
                }
                let q = field(self, want.power_output());
                self.load(&q, v.span)?;
                if ok { Ok(()) } else { Err(()) }
            }
            BoxKind::Cmp(op) => {
                let a = self.operand_expr(Self::pin(b, "IN1"))?;
                let bb = self.operand_expr(Self::pin(b, "IN2"))?;
                let ta = self.expr(&a)?;
                let tb = self.expr(&bb)?;
                let t = if ta.is_bool() && tb.is_bool() { CType::BOOL } else { self.common(&ta, &tb, a.span, "compare")? };
                let c = match op {
                    CmpOp::Eq => Cmp::Eq,
                    CmpOp::Ne => Cmp::Ne,
                    CmpOp::Gt => Cmp::Gt,
                    CmpOp::Ge => Cmp::Ge,
                    CmpOp::Lt => Cmp::Lt,
                    CmpOp::Le => Cmp::Le,
                };
                self.cmp(&t, c, a.span)?;
                self.emit(Op::And);
                Ok(())
            }
            BoxKind::Move => {
                self.emit(Op::Dup);
                let skip = self.emit(Op::Jz(0));
                let mut ok = true;
                for p in b.pins.iter().filter(|p| p.dir == PinDir::Out && !p.operand.trim().is_empty()) {
                    let r = self.operand_expr(Self::pin(b, "IN")).and_then(|src| {
                        let dst = self.operand_ref(&p.operand)?;
                        self.assign(&dst, &src)
                    });
                    ok &= r.is_ok();
                }
                self.patch_here(skip);
                if ok { Ok(()) } else { Err(()) }
            }
            BoxKind::Add | BoxKind::Sub | BoxKind::Mul | BoxKind::Div => {
                let op = match b.kind {
                    BoxKind::Add => BinOp::Add,
                    BoxKind::Sub => BinOp::Sub,
                    BoxKind::Mul => BinOp::Mul,
                    _ => BinOp::Div,
                };
                self.emit(Op::Dup);
                let skip = self.emit(Op::Jz(0));
                let r = (|| {
                    let a = self.operand_expr(Self::pin(b, "IN1"))?;
                    let c = self.operand_expr(Self::pin(b, "IN2"))?;
                    let dst = self.operand_ref(Self::pin(b, "OUT"))?;
                    let span = a.span.to(c.span);
                    let e = Expr { kind: ExprKind::Binary(op, Box::new(a), Box::new(c)), span };
                    self.assign(&dst, &e)
                })();
                self.patch_here(skip);
                r
            }
            BoxKind::Conv => {
                self.emit(Op::Dup);
                let skip = self.emit(Op::Jz(0));
                let r = (|| {
                    let src = self.operand_expr(Self::pin(b, "IN"))?;
                    let dst = self.operand_ref(Self::pin(b, "OUT"))?;
                    let from = self.dry(|g| g.expr(&src))?;
                    let to = self.var_type(&dst)?;
                    match (&from, &to) {
                        // Untyped integer constants and same-type moves: an ordinary assignment.
                        (CType::AnyInt, _) => self.assign(&dst, &src),
                        _ if from == to => self.assign(&dst, &src),
                        (CType::AnyReal | CType::Elem(_), CType::Elem(t)) => {
                            let f = if let CType::Elem(f) = from { f } else { E::LReal };
                            self.expr(&src)?;
                            self.explicit(f, *t, src.span)?;
                            let lv = self.var(&dst)?;
                            self.store_top(&lv, dst.span)
                        }
                        _ => self.err(
                            src.span,
                            format!("CONV converts elementary types, not {} to {}", self.tname(&from), self.tname(&to)),
                        ),
                    }
                })();
                self.patch_here(skip);
                r
            }
            BoxKind::SetClock => {
                self.emit(Op::Dup);
                let skip = self.emit(Op::Jz(0));
                let r = (|| {
                    let mut args = Vec::new();
                    for name in ["DATE", "TOD"] {
                        let e = self.operand_expr(Self::pin(b, name))?;
                        args.push(Arg { name: Some(name.into()), span: e.span, value: ArgValue::In(e) });
                    }
                    let span = Span::default();
                    let call = Expr { kind: ExprKind::Call(Call { target: CallTarget::Name("SET_CLOCK".into()), args, span }), span };
                    if Self::pin(b, "RET_VAL").trim().is_empty() {
                        self.expr(&call)?;
                        self.emit(Op::Pop);
                        Ok(())
                    } else {
                        let dst = self.operand_ref(Self::pin(b, "RET_VAL"))?;
                        self.assign(&dst, &call)
                    }
                })();
                self.patch_here(skip);
                r
            }
            BoxKind::ComRead | BoxKind::ComWrite => {
                let write = b.kind == BoxKind::ComWrite;
                self.emit(Op::Dup);
                let skip = self.emit(Op::Jz(0));
                let r = (|| {
                    let mut args = Vec::new();
                    for name in ["LADDR", "LEN"] {
                        let op = Self::pin(b, name);
                        if name == "LEN" && op.is_empty() {
                            continue;
                        }
                        let e = self.operand_expr(op)?;
                        args.push(Arg { name: Some(name.into()), span: e.span, value: ArgValue::In(e) });
                    }
                    let v = self.operand_ref(Self::pin(b, "RECORD"))?;
                    args.push(Arg { name: Some("RECORD".into()), span: v.span, value: ArgValue::Out(v) });
                    let span = Span::default();
                    let call = Call { target: CallTarget::Name(b.kind.title()), args, span };
                    self.operand = Some(b.kind.title());
                    let ret = Self::pin(b, "RET_VAL");
                    if ret.is_empty() {
                        self.com(&call, write, false)
                    } else {
                        let dst = self.operand_ref(ret)?;
                        self.operand = Some(b.kind.title());
                        self.assign(&dst, &Expr { kind: ExprKind::Call(call), span })
                    }
                })();
                self.patch_here(skip);
                r
            }
            BoxKind::Limit | BoxKind::NormX | BoxKind::ScaleX | BoxKind::Shl | BoxKind::Shr | BoxKind::Swap => {
                let (fname, pins): (&str, &[&str]) = match b.kind {
                    BoxKind::Limit => ("LIMIT", &["MN", "IN", "MX"]),
                    BoxKind::NormX => ("NORM_X", &["MIN", "VALUE", "MAX"]),
                    BoxKind::ScaleX => ("SCALE_X", &["MIN", "VALUE", "MAX"]),
                    BoxKind::Shl => ("SHL", &["IN", "N"]),
                    BoxKind::Shr => ("SHR", &["IN", "N"]),
                    _ => ("SWAP", &["IN"]),
                };
                self.emit(Op::Dup);
                let skip = self.emit(Op::Jz(0));
                let r = (|| {
                    let mut args = Vec::new();
                    for &name in pins {
                        let e = self.operand_expr(Self::pin(b, name))?;
                        args.push(Arg { name: Some(name.into()), span: e.span, value: ArgValue::In(e) });
                    }
                    let dst = self.operand_ref(Self::pin(b, "OUT"))?;
                    let span = dst.span;
                    let call = Call { target: CallTarget::Name(fname.into()), args, span };
                    self.assign(&dst, &Expr { kind: ExprKind::Call(call), span })
                })();
                self.patch_here(skip);
                r
            }
            BoxKind::Call(name) => {
                let cx = self.cx;
                self.set_operand(&format!("\"{name}\""));
                let Some(callee) = cx.block(name) else {
                    return self.err(Span::default(), "unknown block");
                };
                // Build the call from the pins.
                let mut args = Vec::new();
                let mut ok = true;
                for p in b.pins.iter().filter(|p| !p.operand.trim().is_empty() && !p.name.eq_ignore_ascii_case("Ret_Val")) {
                    let value = match p.dir {
                        PinDir::In => self.operand_expr(&p.operand).map(ArgValue::In),
                        PinDir::Out => self.operand_ref(&p.operand).map(ArgValue::Out),
                    };
                    match value {
                        Ok(value) => args.push(Arg { name: Some(p.name.clone()), value, span: Span::default() }),
                        Err(()) => ok = false,
                    }
                }
                if !ok {
                    return Err(());
                }
                self.set_operand(&format!("\"{name}\""));
                let call = Call { target: CallTarget::Global(name.clone()), args, span: Span::default() };
                self.emit(Op::Dup);
                let skip = self.emit(Op::Jz(0));
                let r = match callee.ty {
                    BlockType::Fc => self.fc_call(callee, &call).and_then(|ret| {
                        let Some(rt) = ret else { return Ok(()) };
                        let target = Self::pin(b, "Ret_Val");
                        if target.is_empty() {
                            self.emit(Op::Pop);
                            return Ok(());
                        }
                        let v = self.operand_ref(target)?;
                        let tt = self.var_type(&v)?;
                        self.implicit(&rt, &tt, v.span)?;
                        let lv = self.var(&v)?;
                        self.store_top(&lv, v.span)
                    }),
                    BlockType::Fb => {
                        if b.instance.trim().is_empty() {
                            self.err(Span::default(), "an FB call needs instance data")
                        } else {
                            self.operand_ref(&b.instance).and_then(|v| {
                                let inst = self.var(&v)?;
                                if inst.ty != CType::Fb(FbKind::User(callee.layout.unwrap())) {
                                    return self.err(v.span, format!("the instance must be of type \"{name}\", found {}", self.tname(&inst.ty)));
                                }
                                self.fb_call(inst, &call)
                            })
                        }
                    }
                    _ => self.err(Span::default(), "an OB cannot be called"),
                };
                self.patch_here(skip);
                r
            }
        }
    }
}
