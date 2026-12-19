//! Syntax tree for Structured Text.

/// Byte range in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn to(self, other: Span) -> Span {
        Span { start: self.start, end: other.end }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// Integer literal, with an optional type prefix (`INT#5`).
    Int(i128, Option<String>),
    Real(f64, Option<String>),
    Bool(bool),
    /// Duration in milliseconds.
    Time(i64),
    /// A Date: days since 1990-01-01.
    Date(i64),
    /// A Time_Of_Day: milliseconds since midnight.
    Tod(i64),
    Var(VarRef),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(Call),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Or,
    Xor,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Root {
    /// `#name`, or a bare name resolved to a local first.
    Local(String),
    /// `"name"`: PLC tag or DB.
    Global(String),
    /// A bare name: a local variable if one exists, else a PLC tag.
    Bare(String),
    /// `%I0.0`, `%MW10`.
    Address(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Access {
    Member(String),
    Index(Box<Expr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct VarRef {
    pub root: Root,
    pub path: Vec<Access>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallTarget {
    /// `NAME(...)`: a standard function or an FC.
    Name(String),
    /// `"Name"(...)`: an FC, or an FB through its instance DB.
    Global(String),
    /// `#inst(...)`: an FB multi-instance.
    Instance(VarRef),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArgValue {
    /// `name := expr`
    In(Expr),
    /// `name => var`
    Out(VarRef),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    /// `None` for positional arguments.
    pub name: Option<String>,
    pub value: ArgValue,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub target: CallTarget,
    pub args: Vec<Arg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CaseLabel {
    Value(Expr),
    Range(Expr, Expr),
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum StmtKind {
    Assign(VarRef, Expr),
    Call(Call),
    If { branches: Vec<(Expr, Vec<Stmt>)>, otherwise: Vec<Stmt> },
    Case { selector: Expr, arms: Vec<(Vec<CaseLabel>, Vec<Stmt>)>, otherwise: Vec<Stmt> },
    For { var: VarRef, from: Expr, to: Expr, by: Option<Expr>, body: Vec<Stmt> },
    While { cond: Expr, body: Vec<Stmt> },
    Repeat { body: Vec<Stmt>, until: Expr },
    Exit,
    Continue,
    Return,
}
