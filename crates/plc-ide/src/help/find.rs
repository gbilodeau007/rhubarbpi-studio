//! From what is selected in the IDE to the id of its help topic, for F1.

use super::topics::{self, *};
use crate::app::Tab;
use crate::editors::ladder::Target;
use crate::editors::EditorState;
use plc_compiler::functions::conversion;
use plc_core::ladder::LadElem;
use plc_core::st_lexer::{lex, Token, TokenKind};
use plc_core::tpo::TpoType;
use plc_core::types::DataType;
use plc_core::*;

/// The topic for the open editor and what is selected in it.
pub fn at_editor(p: &Project, tab: Option<Tab>, state: Option<&EditorState>) -> String {
    let Some(tab) = tab else { return CONTENTS.into() };
    match tab {
        Tab::Block(id) => {
            let Some(b) = p.block(id) else { return CONTENTS.into() };
            match (&b.kind, b.code().map(|c| &c.body)) {
                (_, Some(Body::Lad(nets))) => at_ladder(nets, state).filter(|id| exists(p, id)).unwrap_or(LADDER.into()),
                (_, Some(Body::St(src))) => {
                    let sel = state.and_then(|s| s.st.selection);
                    let iface = &b.code().expect("a code block").interface;
                    sel.and_then(|s| at_st(p, iface, src, s)).filter(|id| exists(p, id)).unwrap_or(ST_EDITOR.into())
                }
                _ => of_block(p, b),
            }
        }
        Tab::Udt(_) => UDTS.into(),
        Tab::Tags => TAGS.into(),
        Tab::Io => IO.into(),
        Tab::Profinet => PROFINET.into(),
        Tab::Settings => SETTINGS.into(),
        Tab::Watch(_) => WATCH.into(),
        Tab::Trend(_) => TREND.into(),
    }
}

/// The topic for an item clicked in the project tree, where that says more than the
/// editor it opened: an FC, FB or DB.
pub fn at_tree(p: &Project, tab: Tab) -> Option<String> {
    let Tab::Block(id) = tab else { return None };
    let b = p.block(id)?;
    (b.block_type() != BlockType::Ob).then(|| of_block(p, b))
}

fn of_block(p: &Project, b: &Block) -> String {
    match &b.kind {
        BlockKind::Db(DataBlock::Instance { fb, .. }) => of_fb(p, fb).unwrap_or(DATA_BLOCKS.into()),
        BlockKind::Db(_) => DATA_BLOCKS.into(),
        _ if matches!(b.block_type(), BlockType::Fc | BlockType::Fb) => block_id(&b.name),
        _ => BLOCKS.into(),
    }
}

/// A standard FB, technology object type or FB of the project.
fn of_fb(p: &Project, name: &str) -> Option<String> {
    if plc_vm::StdFb::from_name(name).is_some() || TpoType::from_fb(name).is_some() {
        return topics::find(name).map(|t| t.id.clone());
    }
    p.block_by_name(name).filter(|b| b.block_type() == BlockType::Fb).map(|b| block_id(&b.name))
}

pub fn exists(p: &Project, id: &str) -> bool {
    topics::find(id).is_some() || p.blocks.iter().any(|b| matches!(b.block_type(), BlockType::Fc | BlockType::Fb) && block_id(&b.name) == id)
}

// ---- Ladder --------------------------------------------------------------------------

fn at_ladder(nets: &[ladder::Network], state: Option<&EditorState>) -> Option<String> {
    let sel = state?.ladder.sel.as_ref()?;
    match &sel.target {
        Target::Elem(path) => nets.get(sel.net)?.get(path).map(of_element),
        Target::Branch(..) => Some(BRANCH.into()),
        Target::Rung => None,
    }
}

pub fn of_element(e: &LadElem) -> String {
    match e {
        LadElem::Contact { kind, .. } => contact_id(*kind).into(),
        LadElem::Coil { kind, .. } => coil_id(*kind).into(),
        LadElem::Box(b) => box_id(&b.kind),
        LadElem::Parallel(_) => BRANCH.into(),
    }
}

// ---- Structured text -------------------------------------------------------------------

/// The topic for the word at the cursor, or the first word of the selection. `sel` is the
/// two ends of the selection, in characters.
pub fn at_st(p: &Project, iface: &Interface, src: &str, sel: (usize, usize)) -> Option<String> {
    let byte = |c: usize| src.char_indices().nth(c).map_or(src.len(), |(b, _)| b);
    let (from, to) = (byte(sel.0.min(sel.1)), byte(sel.0.max(sel.1)));
    let toks: Vec<Token> = lex(src).into_iter().filter(|t| t.kind != TokenKind::Whitespace).collect();
    let st = St { p, iface, src, toks };
    if from < to {
        return (0..st.toks.len()).filter(|&i| st.toks[i].start < to && st.toks[i].end > from).find_map(|i| st.topic(i));
    }
    // A cursor between two words belongs to either: the one after it goes first.
    let after = st.toks.iter().position(|t| t.start <= from && from < t.end);
    let before = st.toks.iter().position(|t| t.end == from);
    after.into_iter().chain(before).find_map(|i| st.topic(i))
}

struct St<'a> {
    p: &'a Project,
    iface: &'a Interface,
    src: &'a str,
    /// Without white space.
    toks: Vec<Token>,
}

impl St<'_> {
    fn text(&self, i: usize) -> &str {
        self.toks.get(i).map_or("", |t| t.text(self.src))
    }

    fn topic(&self, i: usize) -> Option<String> {
        let t = self.text(i);
        let word = matches!(self.toks[i].kind, TokenKind::Keyword | TokenKind::TypeName | TokenKind::Builtin | TokenKind::Ident);
        // `#tmr.Q`, `"Data".level`: the topic of the variable.
        if word && i >= 2 && self.text(i - 1) == "." {
            return self.topic(self.base(i));
        }
        // `PT := T#5s` in a call: the called function or block, even where the parameter
        // has the name of a function (NORM_X(MIN := …)).
        if word && matches!(self.text(i + 1), ":=" | "=>")
            && let Some(callee) = self.enclosing_call(i) {
                return self.topic(callee);
            }
        match self.toks[i].kind {
            TokenKind::Keyword => self.keyword(i).map(Into::into),
            TokenKind::TypeName => Some(TYPES.into()),
            TokenKind::Builtin | TokenKind::Ident => {
                if let Some(t) = topics::find(t) {
                    Some(t.id.clone())
                } else if conversion(t).is_some() {
                    Some(CONVERSIONS.into())
                } else {
                    self.global(t)
                }
            }
            TokenKind::LocalRef => self.data_type(&self.iface.find(t.trim_start_matches('#'))?.1.data_type),
            TokenKind::GlobalRef => self.global(t.trim_matches('"')),
            TokenKind::Address => Some(ADDRESSES.into()),
            TokenKind::Number | TokenKind::TimeLiteral => Some(LITERALS.into()),
            TokenKind::StringLiteral => Some(TYPES.into()),
            TokenKind::Operator | TokenKind::Punct => match t {
                "=" | "<>" | "<" | ">" | "<=" | ">=" | "+" | "-" | "*" | "/" | "**" | "&" => Some(OPERATORS.into()),
                ":=" | "=>" => Some(ST.into()),
                _ => None,
            },
            TokenKind::Comment | TokenKind::Whitespace | TokenKind::Error => None,
        }
    }

    fn global(&self, name: &str) -> Option<String> {
        if system::system_tag(name).is_some() {
            return Some(SYSTEM.into());
        }
        if let Some(b) = self.p.block_by_name(name) {
            return Some(of_block(self.p, b));
        }
        self.p.tags.iter().any(|t| t.name.eq_ignore_ascii_case(name)).then(|| TAGS.into())
    }

    fn data_type(&self, ty: &str) -> Option<String> {
        match ty.parse::<DataType>().ok()? {
            DataType::Named(n) => of_fb(self.p, &n).or(Some(UDTS.into())),
            _ => Some(TYPES.into()),
        }
    }

    /// The first token of the operand that token `i` is a member of.
    fn base(&self, mut i: usize) -> usize {
        while i >= 2 && self.text(i - 1) == "." {
            i -= 2;
            // Over an index: `#motors[#i].speed`.
            if self.text(i) == "]" {
                let mut depth = 0;
                while i > 0 {
                    match self.text(i) {
                        "]" => depth += 1,
                        "[" => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                    i -= 1;
                }
                i = i.saturating_sub(1);
            }
        }
        i
    }

    /// The name before the bracket that token `i` stands in.
    fn enclosing_call(&self, i: usize) -> Option<usize> {
        let mut depth = 0;
        for k in (1..i).rev() {
            match self.text(k) {
                ")" => depth += 1,
                "(" if depth > 0 => depth -= 1,
                "(" => return Some(k - 1),
                ";" => return None,
                _ => {}
            }
        }
        None
    }

    /// ELSE and DO belong to more than one statement: look at what they are part of.
    fn keyword(&self, i: usize) -> Option<&'static str> {
        let upper = |k: usize| self.text(k).to_ascii_uppercase();
        let is_kw = |k: usize| self.toks[k].kind == TokenKind::Keyword;
        match upper(i).as_str() {
            "ELSE" => {
                let mut depth = 0;
                for k in (0..i).rev().filter(|&k| is_kw(k)) {
                    match upper(k).as_str() {
                        "END_IF" | "END_CASE" => depth += 1,
                        "IF" | "CASE" if depth > 0 => depth -= 1,
                        "IF" => return Some("IF"),
                        "CASE" => return Some("CASE"),
                        _ => {}
                    }
                }
                Some("IF")
            }
            "DO" => (0..i).rev().filter(|&k| is_kw(k)).find_map(|k| match upper(k).as_str() {
                "FOR" => Some("FOR"),
                "WHILE" => Some("WHILE"),
                _ => None,
            }),
            kw => keyword_id(kw),
        }
    }
}
