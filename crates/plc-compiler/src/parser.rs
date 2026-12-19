//! Recursive-descent parser for Structured Text (IEC 61131-3 / SCL), over the tokens
//! of `plc_core::st_lexer`.

use crate::ast::*;
use plc_core::st_lexer::{lex, Token, TokenKind as K};

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub span: Span,
    pub message: String,
}

type PResult<T> = Result<T, ParseError>;

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    pos: usize,
}

pub fn parse(src: &str) -> PResult<Vec<Stmt>> {
    let toks: Vec<Token> = lex(src).into_iter().filter(|t| !matches!(t.kind, K::Whitespace | K::Comment)).collect();
    if let Some(t) = toks.iter().find(|t| t.kind == K::Error) {
        let text = t.text(src);
        let message = match text.as_bytes()[0] {
            b'(' | b'{' => "unterminated comment".to_string(),
            b'\'' => "unterminated string".to_string(),
            b'"' => "unterminated name (missing closing \")".to_string(),
            _ => format!("unexpected character '{text}'"),
        };
        return Err(ParseError { span: Span { start: t.start, end: t.end }, message });
    }
    let mut p = Parser { src, toks, pos: 0 };
    let stmts = p.block(&[])?;
    if let Some(t) = p.peek() {
        return Err(p.err_at(t, format!("unexpected '{}'", t.text(src))));
    }
    Ok(stmts)
}

/// Parses a single expression (used for ladder box operands).
pub fn parse_expr(src: &str) -> PResult<Expr> {
    let toks: Vec<Token> = lex(src).into_iter().filter(|t| !matches!(t.kind, K::Whitespace | K::Comment)).collect();
    let mut p = Parser { src, toks, pos: 0 };
    let e = p.expr()?;
    if let Some(t) = p.peek() {
        return Err(p.err_at(t, format!("unexpected '{}'", t.text(src))));
    }
    Ok(e)
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<Token> {
        self.toks.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<Token> {
        self.toks.get(self.pos + n).copied()
    }

    fn text(&self, t: Token) -> &'a str {
        t.text(self.src)
    }

    fn next(&mut self) -> Option<Token> {
        let t = self.peek();
        self.pos += 1;
        t
    }

    fn span_of(t: Token) -> Span {
        Span { start: t.start, end: t.end }
    }

    fn eof_span(&self) -> Span {
        Span { start: self.src.len(), end: self.src.len() }
    }

    fn err_at(&self, t: Token, message: impl Into<String>) -> ParseError {
        ParseError { span: Self::span_of(t), message: message.into() }
    }

    fn err_here(&self, message: impl Into<String>) -> ParseError {
        let span = self.peek().map(Self::span_of).unwrap_or(self.eof_span());
        ParseError { span, message: message.into() }
    }

    fn last_end(&self) -> usize {
        self.pos.checked_sub(1).and_then(|i| self.toks.get(i)).map_or(0, |t| t.end)
    }

    fn is_kw(&self, kw: &str) -> bool {
        self.peek().is_some_and(|t| t.kind == K::Keyword && self.text(t).eq_ignore_ascii_case(kw))
    }

    fn is_sym(&self, s: &str) -> bool {
        self.peek().is_some_and(|t| matches!(t.kind, K::Operator | K::Punct) && self.text(t) == s)
    }

    fn sym_at(&self, n: usize, s: &str) -> bool {
        self.peek_at(n).is_some_and(|t| matches!(t.kind, K::Operator | K::Punct) && self.text(t) == s)
    }

    fn eat_kw(&mut self, kw: &str) -> bool {
        let yes = self.is_kw(kw);
        if yes {
            self.pos += 1;
        }
        yes
    }

    fn eat_sym(&mut self, s: &str) -> bool {
        let yes = self.is_sym(s);
        if yes {
            self.pos += 1;
        }
        yes
    }

    fn found(&self) -> String {
        match self.peek() {
            Some(t) => format!("'{}'", self.text(t)),
            None => "the end of the code".into(),
        }
    }

    fn expect_kw(&mut self, kw: &str) -> PResult<()> {
        if self.eat_kw(kw) { Ok(()) } else { Err(self.err_here(format!("expected {kw}, found {}", self.found()))) }
    }

    fn expect_sym(&mut self, s: &str) -> PResult<()> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            // A missing ';' is reported at the end of the previous token, where it belongs.
            let span = if s == ";" { Span { start: self.last_end(), end: self.last_end() } } else { self.peek().map(Self::span_of).unwrap_or(self.eof_span()) };
            Err(ParseError { span, message: format!("expected '{s}', found {}", self.found()) })
        }
    }

    /// Statements until one of `end` keywords (not consumed) or the end of input.
    fn block(&mut self, end: &[&str]) -> PResult<Vec<Stmt>> {
        let mut out = Vec::new();
        while let Some(t) = self.peek() {
            if t.kind == K::Keyword && end.iter().any(|e| self.text(t).eq_ignore_ascii_case(e)) {
                break;
            }
            self.statement(&mut out)?;
        }
        Ok(out)
    }

    fn statement(&mut self, out: &mut Vec<Stmt>) -> PResult<()> {
        let start = self.peek().unwrap();
        let s0 = start.start;
        if self.eat_sym(";") {
            return Ok(());
        }
        let mk = |kind, end: usize| Stmt { kind, span: Span { start: s0, end } };
        if start.kind == K::Keyword {
            let kw = self.text(start).to_ascii_uppercase();
            match kw.as_str() {
                "IF" => {
                    self.pos += 1;
                    let mut branches = Vec::new();
                    let cond = self.expr()?;
                    self.expect_kw("THEN")?;
                    branches.push((cond, self.block(&["ELSIF", "ELSE", "END_IF"])?));
                    let mut otherwise = Vec::new();
                    loop {
                        if self.eat_kw("ELSIF") {
                            let c = self.expr()?;
                            self.expect_kw("THEN")?;
                            branches.push((c, self.block(&["ELSIF", "ELSE", "END_IF"])?));
                        } else if self.eat_kw("ELSE") {
                            otherwise = self.block(&["END_IF"])?;
                            self.expect_kw("END_IF")?;
                            break;
                        } else {
                            self.expect_kw("END_IF").map_err(|_| self.err_here(format!("expected ELSIF, ELSE or END_IF, found {}", self.found())))?;
                            break;
                        }
                    }
                    self.eat_sym(";");
                    out.push(mk(StmtKind::If { branches, otherwise }, self.last_end()));
                }
                "CASE" => {
                    self.pos += 1;
                    let selector = self.expr()?;
                    self.expect_kw("OF")?;
                    let mut arms = Vec::new();
                    let mut otherwise = Vec::new();
                    loop {
                        if self.eat_kw("END_CASE") {
                            break;
                        }
                        if self.eat_kw("ELSE") {
                            otherwise = self.block(&["END_CASE"])?;
                            self.expect_kw("END_CASE")?;
                            break;
                        }
                        if self.peek().is_none() {
                            return Err(self.err_here("expected END_CASE"));
                        }
                        let mut labels = vec![self.case_label()?];
                        while self.eat_sym(",") {
                            labels.push(self.case_label()?);
                        }
                        self.expect_sym(":")?;
                        let mut body = Vec::new();
                        while self.peek().is_some() && !self.is_kw("ELSE") && !self.is_kw("END_CASE") && !self.at_case_label() {
                            self.statement(&mut body)?;
                        }
                        arms.push((labels, body));
                    }
                    self.eat_sym(";");
                    out.push(mk(StmtKind::Case { selector, arms, otherwise }, self.last_end()));
                }
                "FOR" => {
                    self.pos += 1;
                    let var = self.designator()?;
                    self.expect_sym(":=")?;
                    let from = self.expr()?;
                    self.expect_kw("TO")?;
                    let to = self.expr()?;
                    let by = if self.eat_kw("BY") { Some(self.expr()?) } else { None };
                    self.expect_kw("DO")?;
                    let body = self.block(&["END_FOR"])?;
                    self.expect_kw("END_FOR")?;
                    self.eat_sym(";");
                    out.push(mk(StmtKind::For { var, from, to, by, body }, self.last_end()));
                }
                "WHILE" => {
                    self.pos += 1;
                    let cond = self.expr()?;
                    self.expect_kw("DO")?;
                    let body = self.block(&["END_WHILE"])?;
                    self.expect_kw("END_WHILE")?;
                    self.eat_sym(";");
                    out.push(mk(StmtKind::While { cond, body }, self.last_end()));
                }
                "REPEAT" => {
                    self.pos += 1;
                    let body = self.block(&["UNTIL"])?;
                    self.expect_kw("UNTIL")?;
                    let until = self.expr()?;
                    self.expect_kw("END_REPEAT")?;
                    self.eat_sym(";");
                    out.push(mk(StmtKind::Repeat { body, until }, self.last_end()));
                }
                "EXIT" | "CONTINUE" | "RETURN" => {
                    self.pos += 1;
                    self.expect_sym(";")?;
                    let kind = match kw.as_str() {
                        "EXIT" => StmtKind::Exit,
                        "CONTINUE" => StmtKind::Continue,
                        _ => StmtKind::Return,
                    };
                    out.push(mk(kind, self.last_end()));
                }
                "REGION" => {
                    // REGION <free text to end of line> ... END_REGION
                    self.pos += 1;
                    let line_end = self.src[start.end..].find('\n').map_or(self.src.len(), |i| start.end + i);
                    while self.peek().is_some_and(|t| t.start < line_end) {
                        self.pos += 1;
                    }
                    let mut body = self.block(&["END_REGION"])?;
                    self.expect_kw("END_REGION")?;
                    self.eat_sym(";");
                    out.append(&mut body);
                }
                _ => return Err(self.err_at(start, format!("a statement cannot start with {}", self.text(start)))),
            }
            return Ok(());
        }

        // Assignment or call.
        match start.kind {
            K::LocalRef | K::GlobalRef | K::Address | K::Ident | K::Builtin => {}
            _ => return Err(self.err_at(start, format!("expected a statement, found '{}'", self.text(start)))),
        }
        if let Some(call) = self.try_call()? {
            self.expect_sym(";")?;
            out.push(mk(StmtKind::Call(call), self.last_end()));
            return Ok(());
        }
        let target = self.designator()?;
        if self.is_sym("(") {
            let call = self.call_args(CallTarget::Instance(target.clone()), s0)?;
            self.expect_sym(";")?;
            out.push(mk(StmtKind::Call(call), self.last_end()));
            return Ok(());
        }
        if self.is_sym("=") {
            return Err(self.err_here("use := for assignment"));
        }
        self.expect_sym(":=")?;
        let value = self.expr()?;
        self.expect_sym(";")?;
        out.push(mk(StmtKind::Assign(target, value), self.last_end()));
        Ok(())
    }

    /// Is the next token the start of a CASE label (`5:`, `1..3:`, `-2,`, `NAME:`)?
    fn at_case_label(&self) -> bool {
        let Some(t) = self.peek() else { return false };
        let n = if t.kind == K::Operator && self.text(t) == "-" { 1 } else { 0 };
        let Some(v) = self.peek_at(n) else { return false };
        let is_value = matches!(v.kind, K::Number) || (n == 0 && matches!(v.kind, K::Ident));
        is_value && (self.sym_at(n + 1, ":") || self.sym_at(n + 1, ",") || (self.sym_at(n + 1, ".") && self.sym_at(n + 2, ".")))
    }

    fn case_label(&mut self) -> PResult<CaseLabel> {
        let a = self.expr()?;
        if self.is_sym(".") && self.sym_at(1, ".") {
            self.pos += 2;
            let b = self.expr()?;
            return Ok(CaseLabel::Range(a, b));
        }
        Ok(CaseLabel::Value(a))
    }

    /// `NAME(` or `"Name"(` call targets. Returns None if the next tokens are not a call.
    fn try_call(&mut self) -> PResult<Option<Call>> {
        let Some(t) = self.peek() else { return Ok(None) };
        if !self.sym_at(1, "(") {
            return Ok(None);
        }
        let target = match t.kind {
            K::Ident | K::Builtin => CallTarget::Name(self.text(t).to_string()),
            K::GlobalRef => {
                let s = self.text(t);
                CallTarget::Global(s[1..s.len() - 1].to_string())
            }
            _ => return Ok(None),
        };
        self.pos += 1;
        self.call_args(target, t.start).map(Some)
    }

    fn call_args(&mut self, target: CallTarget, start: usize) -> PResult<Call> {
        self.expect_sym("(")?;
        let mut args = Vec::new();
        if !self.eat_sym(")") {
            loop {
                let a0 = self.peek().map_or(self.src.len(), |t| t.start);
                let named = self.peek().is_some_and(|t| matches!(t.kind, K::Ident | K::Builtin | K::Keyword | K::TypeName))
                    && (self.sym_at(1, ":=") || self.sym_at(1, "=>"));
                if named {
                    let tok = self.next().unwrap();
                    let name = self.text(tok).to_string();
                    let value = if self.eat_sym(":=") { ArgValue::In(self.expr()?) } else {
                        self.pos += 1;
                        ArgValue::Out(self.designator()?)
                    };
                    args.push(Arg { name: Some(name), value, span: Span { start: a0, end: self.last_end() } });
                } else {
                    let e = self.expr()?;
                    args.push(Arg { name: None, value: ArgValue::In(e), span: Span { start: a0, end: self.last_end() } });
                }
                if self.eat_sym(")") {
                    break;
                }
                self.expect_sym(",").map_err(|_| self.err_here(format!("expected ',' or ')', found {}", self.found())))?;
            }
        }
        Ok(Call { target, args, span: Span { start, end: self.last_end() } })
    }

    /// A variable reference: root plus `.member` and `[index]` accesses.
    fn designator(&mut self) -> PResult<VarRef> {
        let t = self.next().ok_or_else(|| self.err_here("expected a variable"))?;
        let text = self.text(t);
        let root = match t.kind {
            K::LocalRef => Root::Local(text[1..].to_string()),
            K::GlobalRef => Root::Global(text[1..text.len() - 1].to_string()),
            K::Address => Root::Address(text.to_string()),
            K::Ident | K::Builtin => Root::Bare(text.to_string()),
            _ => return Err(self.err_at(t, format!("expected a variable, found '{text}'"))),
        };
        let mut path = Vec::new();
        loop {
            if self.is_sym(".") && !self.sym_at(1, ".") {
                self.pos += 1;
                let m = self.next().ok_or_else(|| self.err_here("expected a member name"))?;
                if !matches!(m.kind, K::Ident | K::Builtin | K::Keyword | K::TypeName) {
                    return Err(self.err_at(m, "expected a member name"));
                }
                path.push(Access::Member(self.text(m).to_string()));
            } else if self.eat_sym("[") {
                let e = self.expr()?;
                if self.is_sym(",") {
                    return Err(self.err_here("multi-dimensional arrays are not supported; use an array of arrays"));
                }
                self.expect_sym("]")?;
                path.push(Access::Index(Box::new(e)));
            } else {
                break;
            }
        }
        Ok(VarRef { root, path, span: Span { start: t.start, end: self.last_end() } })
    }

    // ---- Expressions, lowest precedence first --------------------------------------

    pub fn expr(&mut self) -> PResult<Expr> {
        self.binary(0)
    }

    fn binop(&self) -> Option<(BinOp, u8)> {
        let t = self.peek()?;
        let s = self.text(t).to_ascii_uppercase();
        let op = match (t.kind, s.as_str()) {
            (K::Keyword, "OR") => (BinOp::Or, 0),
            (K::Keyword, "XOR") => (BinOp::Xor, 1),
            (K::Keyword, "AND") | (K::Operator, "&") => (BinOp::And, 2),
            (K::Operator, "=") => (BinOp::Eq, 3),
            (K::Operator, "<>") => (BinOp::Ne, 3),
            (K::Operator, "<") => (BinOp::Lt, 4),
            (K::Operator, "<=") => (BinOp::Le, 4),
            (K::Operator, ">") => (BinOp::Gt, 4),
            (K::Operator, ">=") => (BinOp::Ge, 4),
            (K::Operator, "+") => (BinOp::Add, 5),
            (K::Operator, "-") => (BinOp::Sub, 5),
            (K::Operator, "*") => (BinOp::Mul, 6),
            (K::Operator, "/") => (BinOp::Div, 6),
            (K::Keyword, "MOD") => (BinOp::Mod, 6),
            _ => return None,
        };
        Some(op)
    }

    fn binary(&mut self, min: u8) -> PResult<Expr> {
        let mut lhs = self.unary()?;
        while let Some((op, prec)) = self.binop() {
            if prec < min {
                break;
            }
            self.pos += 1;
            let rhs = self.binary(prec + 1)?;
            let span = lhs.span.to(rhs.span);
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), span };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> PResult<Expr> {
        let t = self.peek().ok_or_else(|| self.err_here("expected an expression"))?;
        let op = if self.is_sym("-") {
            Some(UnOp::Neg)
        } else if self.is_kw("NOT") {
            Some(UnOp::Not)
        } else {
            if self.is_sym("+") {
                self.pos += 1;
            }
            None
        };
        match op {
            Some(op) => {
                self.pos += 1;
                let e = self.unary()?;
                // Fold a negated literal so that -32768 is a valid Int.
                let span = Span { start: t.start, end: e.span.end };
                Ok(match (op, e.kind) {
                    (UnOp::Neg, ExprKind::Int(v, ty)) => Expr { kind: ExprKind::Int(-v, ty), span },
                    (UnOp::Neg, ExprKind::Real(v, ty)) => Expr { kind: ExprKind::Real(-v, ty), span },
                    (UnOp::Neg, ExprKind::Time(v)) => Expr { kind: ExprKind::Time(-v), span },
                    (op, kind) => Expr { kind: ExprKind::Unary(op, Box::new(Expr { kind, span: e.span })), span },
                })
            }
            None => self.power(),
        }
    }

    fn power(&mut self) -> PResult<Expr> {
        let base = self.primary()?;
        if self.eat_sym("**") {
            let exp = self.unary()?;
            let span = base.span.to(exp.span);
            return Ok(Expr { kind: ExprKind::Binary(BinOp::Pow, Box::new(base), Box::new(exp)), span });
        }
        Ok(base)
    }

    fn primary(&mut self) -> PResult<Expr> {
        let t = self.peek().ok_or_else(|| self.err_here("expected an expression"))?;
        let span = Self::span_of(t);
        let text = self.text(t);
        match t.kind {
            K::Number => {
                self.pos += 1;
                let kind = parse_number(text).map_err(|m| self.err_at(t, m))?;
                Ok(Expr { kind, span })
            }
            K::TimeLiteral => {
                self.pos += 1;
                use plc_core::datetime::{self as dt, LiteralKind};
                let kind = match dt::split_literal(text) {
                    Some((LiteralKind::Date, body)) => ExprKind::Date(
                        dt::parse_date(body).ok_or_else(|| self.err_at(t, format!("invalid date {text} (D#yyyy-mm-dd, 1990-01-01 to 2168-12-31)")))?,
                    ),
                    Some((LiteralKind::Tod, body)) => ExprKind::Tod(
                        dt::parse_tod(body).ok_or_else(|| self.err_at(t, format!("invalid time of day {text} (TOD#hh:mm:ss.mmm)")))?,
                    ),
                    _ => ExprKind::Time(parse_time(text).ok_or_else(|| self.err_at(t, format!("invalid time literal {text}")))?),
                };
                Ok(Expr { kind, span })
            }
            K::Keyword if text.eq_ignore_ascii_case("TRUE") || text.eq_ignore_ascii_case("FALSE") => {
                self.pos += 1;
                Ok(Expr { kind: ExprKind::Bool(text.eq_ignore_ascii_case("TRUE")), span })
            }
            K::Punct if text == "(" => {
                self.pos += 1;
                let mut e = self.expr()?;
                self.expect_sym(")")?;
                e.span = Span { start: t.start, end: self.last_end() };
                Ok(e)
            }
            K::StringLiteral => Err(self.err_at(t, "strings are not supported yet")),
            K::LocalRef | K::GlobalRef | K::Address | K::Ident | K::Builtin | K::TypeName => {
                if let Some(call) = self.try_call()? {
                    let span = call.span;
                    return Ok(Expr { kind: ExprKind::Call(call), span });
                }
                if t.kind == K::TypeName {
                    return Err(self.err_at(t, format!("unexpected type name {text}")));
                }
                let v = self.designator()?;
                if self.is_sym("(") {
                    let call = self.call_args(CallTarget::Instance(v), t.start)?;
                    let span = call.span;
                    return Ok(Expr { kind: ExprKind::Call(call), span });
                }
                let span = v.span;
                Ok(Expr { kind: ExprKind::Var(v), span })
            }
            _ => Err(self.err_at(t, format!("expected an expression, found '{text}'"))),
        }
    }
}

/// Parses an integer or real literal: `42`, `1_000`, `16#FF`, `2#1010`, `1.5E-3`, `INT#5`.
pub fn parse_number(text: &str) -> Result<ExprKind, String> {
    let clean: String = text.chars().filter(|c| *c != '_').collect();
    let (prefix, body) = match clean.split_once('#') {
        Some((p, b)) if p.chars().all(|c| c.is_ascii_alphabetic()) => (Some(p.to_ascii_uppercase()), b.to_string()),
        _ => (None, clean.clone()),
    };
    let bad = || format!("invalid number {text}");
    if let Some((radix, digits)) = body.split_once('#') {
        let radix: u32 = radix.parse().map_err(|_| bad())?;
        if ![2, 8, 16].contains(&radix) {
            return Err(format!("base {radix} is not supported (use 2#, 8# or 16#)"));
        }
        let v = i128::from_str_radix(digits, radix).map_err(|_| bad())?;
        return Ok(ExprKind::Int(v, prefix));
    }
    let is_real = body.contains('.') || body.contains(['e', 'E']);
    if is_real || matches!(prefix.as_deref(), Some("REAL" | "LREAL")) {
        let v: f64 = body.parse().map_err(|_| bad())?;
        Ok(ExprKind::Real(v, prefix))
    } else {
        let v: i128 = body.parse().map_err(|_| bad())?;
        Ok(ExprKind::Int(v, prefix))
    }
}

/// Parses `T#1h2m3s4ms`, `TIME#1.5s`, `T#500ms` into milliseconds.
pub fn parse_time(text: &str) -> Option<i64> {
    let body = text.split_once('#')?.1.to_ascii_lowercase().replace('_', "");
    let (neg, body) = match body.strip_prefix('-') {
        Some(b) => (true, b.to_string()),
        None => (false, body),
    };
    let mut total = 0f64;
    let mut rest = body.as_str();
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let num_len = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
        if num_len == 0 {
            return None;
        }
        let n: f64 = rest[..num_len].parse().ok()?;
        rest = &rest[num_len..];
        let (unit, len) = if rest.starts_with("ms") {
            (1.0, 2)
        } else if rest.starts_with("us") {
            (0.001, 2)
        } else if rest.starts_with("ns") {
            (0.000_001, 2)
        } else if rest.starts_with('d') {
            (86_400_000.0, 1)
        } else if rest.starts_with('h') {
            (3_600_000.0, 1)
        } else if rest.starts_with('m') {
            (60_000.0, 1)
        } else if rest.starts_with('s') {
            (1000.0, 1)
        } else {
            return None;
        };
        total += n * unit;
        rest = &rest[len..];
    }
    let ms = total.round() as i64;
    Some(if neg { -ms } else { ms })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Vec<Stmt> {
        parse(src).unwrap_or_else(|e| panic!("{src}: {e:?}"))
    }

    fn err(src: &str) -> ParseError {
        parse(src).expect_err(src)
    }

    #[test]
    fn literals() {
        assert_eq!(parse_number("16#FF"), Ok(ExprKind::Int(255, None)));
        assert_eq!(parse_number("2#1010"), Ok(ExprKind::Int(10, None)));
        assert_eq!(parse_number("1_000"), Ok(ExprKind::Int(1000, None)));
        assert_eq!(parse_number("INT#5"), Ok(ExprKind::Int(5, Some("INT".into()))));
        assert_eq!(parse_number("1.5E-3"), Ok(ExprKind::Real(0.0015, None)));
        assert_eq!(parse_time("T#1h2m3s4ms"), Some(3_723_004));
        assert_eq!(parse_time("TIME#1.5s"), Some(1500));
        assert_eq!(parse_time("t#500MS"), Some(500));
        assert_eq!(parse_time("T#"), None);
        assert_eq!(parse_time("T#5x"), None);
    }

    #[test]
    fn precedence() {
        let s = ok("#x := 1 + 2 * 3 ** 2 = 19 AND NOT #b OR #c;");
        let StmtKind::Assign(_, e) = &s[0].kind else { panic!() };
        // OR at the top, AND below it, = below AND.
        let ExprKind::Binary(BinOp::Or, lhs, _) = &e.kind else { panic!("{e:?}") };
        let ExprKind::Binary(BinOp::And, cmp, _) = &lhs.kind else { panic!() };
        let ExprKind::Binary(BinOp::Eq, sum, _) = &cmp.kind else { panic!() };
        let ExprKind::Binary(BinOp::Add, _, prod) = &sum.kind else { panic!() };
        let ExprKind::Binary(BinOp::Mul, _, pow) = &prod.kind else { panic!() };
        assert!(matches!(pow.kind, ExprKind::Binary(BinOp::Pow, _, _)));
    }

    #[test]
    fn negative_literal_is_folded() {
        let s = ok("#x := -32768;");
        assert!(matches!(&s[0].kind, StmtKind::Assign(_, Expr { kind: ExprKind::Int(-32768, None), .. })));
    }

    #[test]
    fn control_flow() {
        let src = "
            IF #a THEN #x := 1; ELSIF #b THEN #x := 2; ELSE #x := 3; END_IF;
            CASE #state OF
                0: #x := 0;
                1, 2: #x := 1; #y := 2;
                5..9: ;
            ELSE
                #x := -1;
            END_CASE;
            FOR #i := 0 TO 9 BY 2 DO
                IF #i = 4 THEN CONTINUE; END_IF;
                #arr[#i] := #i;
            END_FOR;
            WHILE #n > 0 DO #n := #n - 1; END_WHILE;
            REPEAT #n := #n + 1; UNTIL #n >= 10 END_REPEAT;
            REGION Outputs and more
                \"Motor\" := #run;
            END_REGION
            RETURN;
        ";
        let s = ok(src);
        assert_eq!(s.len(), 7);
        let StmtKind::Case { arms, otherwise, .. } = &s[1].kind else { panic!() };
        assert_eq!(arms.len(), 3);
        assert_eq!(arms[1].0.len(), 2);
        assert_eq!(arms[1].1.len(), 2);
        assert!(matches!(arms[2].0[0], CaseLabel::Range(..)));
        assert_eq!(otherwise.len(), 1);
        assert!(matches!(s[5].kind, StmtKind::Assign(..)), "REGION contents are inlined");
    }

    #[test]
    fn calls() {
        let s = ok("#tmr(IN := #start, PT := T#5s, Q => #done); \"Scale\"(raw := 5, pct => \"Data\".x); #y := LIMIT(0, #v, 100); \"Conveyor_DB\"(start := TRUE);");
        let StmtKind::Call(c) = &s[0].kind else { panic!() };
        assert!(matches!(&c.target, CallTarget::Instance(v) if v.root == Root::Local("tmr".into())));
        assert_eq!(c.args.len(), 3);
        assert!(matches!(c.args[2].value, ArgValue::Out(_)));
        let StmtKind::Call(c) = &s[1].kind else { panic!() };
        assert_eq!(c.target, CallTarget::Global("Scale".into()));
        let StmtKind::Assign(_, e) = &s[2].kind else { panic!() };
        assert!(matches!(&e.kind, ExprKind::Call(c) if c.target == CallTarget::Name("LIMIT".into()) && c.args.len() == 3));
    }

    #[test]
    fn member_and_index_paths() {
        let s = ok("\"Data\".motors[#i + 1].speed := #data.runtime;");
        let StmtKind::Assign(v, _) = &s[0].kind else { panic!() };
        assert_eq!(v.root, Root::Global("Data".into()));
        assert_eq!(v.path.len(), 3);
        assert!(matches!(v.path[1], Access::Index(_)));
    }

    #[test]
    fn helpful_errors() {
        let e = err("#x := 1\n#y := 2;");
        assert!(e.message.contains("expected ';'"), "{e:?}");
        assert_eq!(e.span.start, 7, "reported at the end of the previous line");
        assert!(err("IF #a THEN #x := 1;").message.contains("END_IF"));
        assert!(err("#x = 1;").message.contains(":="));
        assert!(err("#x := (1 + 2;").message.contains("')'"));
        assert!(err("#x := 'abc';").message.contains("strings"));
        assert!(err("END_IF;").message.contains("cannot start"));
        assert!(err("#x := \"open;").message.contains("unterminated"));
    }
}
