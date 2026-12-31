//! Lexer for Structured Text (IEC 61131-3 ST / SCL flavour).
//!
//! Every byte of the input belongs to exactly one token, so the token list can drive
//! syntax highlighting directly. TIA-style `#local` and `"Global"` references are
//! separate token kinds.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Whitespace,
    Comment,
    Keyword,
    /// Elementary type names (`Int`, `Bool`, ...).
    TypeName,
    /// Standard functions and FBs (`ABS`, `TON`, ...).
    Builtin,
    Ident,
    /// `#name`: a variable of the block interface.
    LocalRef,
    /// `"name"`: a PLC tag, DB, or other global.
    GlobalRef,
    /// `%I0.0`, `%MW10`.
    Address,
    Number,
    /// `T#5s`, `TIME#1h2m`, and dates and times of day: `D#2024-05-01`, `TOD#12:30`.
    TimeLiteral,
    /// `'text'`.
    StringLiteral,
    Operator,
    Punct,
    /// Unterminated comment or string, or a stray character.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    pub fn text<'a>(&self, src: &'a str) -> &'a str {
        &src[self.start..self.end]
    }
}

pub const KEYWORDS: &[&str] = &[
    "IF", "THEN", "ELSIF", "ELSE", "END_IF", "CASE", "OF", "END_CASE", "FOR", "TO", "BY", "DO", "END_FOR", "WHILE",
    "END_WHILE", "REPEAT", "UNTIL", "END_REPEAT", "EXIT", "CONTINUE", "RETURN", "AND", "OR", "XOR", "NOT", "MOD",
    "TRUE", "FALSE", "REGION", "END_REGION",
];

pub const TYPE_NAMES: &[&str] = &[
    "BOOL", "BYTE", "WORD", "DWORD", "LWORD", "SINT", "INT", "DINT", "LINT", "USINT", "UINT", "UDINT", "ULINT",
    "REAL", "LREAL", "TIME", "DATE", "TIME_OF_DAY", "TOD", "CHAR", "STRING", "ARRAY",
];

pub const BUILTINS: &[&str] = &[
    "ABS", "SQRT", "LN", "LOG", "EXP", "SIN", "COS", "TAN", "ASIN", "ACOS", "ATAN", "MIN", "MAX", "LIMIT", "SEL", "NORM_X", "SCALE_X", "SET_CLOCK", "COM_READ", "COM_WRITE",
    "MUX", "SHL", "SHR", "ROL", "ROR", "SWAP", "TRUNC", "ROUND", "LEN", "CONCAT", "LEFT", "RIGHT", "MID", "TON", "TOF", "TP",
    "CTU", "CTD", "CTUD", "R_TRIG", "F_TRIG", "TPO_RFG", "TPO_RCSERVO", "TPO_STEPPER", "TPO_ENCDIAL", "TPO_ENCPOS", "TPO_NEOPIXEL", "TPO_SERIAL", "TPO_WEBSERVER", "TPO_OPCUA", "TPO_MODBUSSERVER", "TPO_MODBUSCLIENT", "TPO_LOGIXCLIENT", "TPO_CSV", "TPO_MODBUSRTUMASTER", "TPO_MODBUSRTUSLAVE", "TPO_ETHERNETIP", "TPO_PROFINET",
];

fn is_word_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

pub fn lex(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let c = b[i];
        let kind = if c.is_ascii_whitespace() {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            TokenKind::Whitespace
        } else if src[i..].starts_with("//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            TokenKind::Comment
        } else if src[i..].starts_with("(*") || c == b'{' {
            let close = if c == b'{' { "}" } else { "*)" };
            let from = i + if c == b'{' { 1 } else { 2 };
            match src[from..].find(close) {
                Some(p) => {
                    i = from + p + close.len();
                    TokenKind::Comment
                }
                None => {
                    i = b.len();
                    TokenKind::Error
                }
            }
        } else if c == b'\'' || c == b'"' {
            // In SCL '...' is a string and "..." a global name; both end at the matching quote
            // on the same line ('' or $' escape a quote inside a string).
            i += 1;
            let mut closed = false;
            while i < b.len() && b[i] != b'\n' {
                if b[i] == b'$' && c == b'\'' {
                    i = (i + 2).min(b.len());
                    continue;
                }
                if b[i] == c {
                    if c == b'\'' && b.get(i + 1) == Some(&b'\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            match (closed, c) {
                (false, _) => TokenKind::Error,
                (true, b'\'') => TokenKind::StringLiteral,
                _ => TokenKind::GlobalRef,
            }
        } else if c == b'#' {
            i += 1;
            while i < b.len() && is_word_char(b[i]) {
                i += 1;
            }
            if i == start + 1 { TokenKind::Error } else { TokenKind::LocalRef }
        } else if c == b'%' {
            i += 1;
            while i < b.len() && (is_word_char(b[i]) || b[i] == b'.') {
                i += 1;
            }
            TokenKind::Address
        } else if c.is_ascii_digit() {
            // 123, 1_000, 3.14, 1.0E-3, 16#FF, 2#1010
            while i < b.len() && (is_word_char(b[i]) || b[i] == b'#') {
                i += 1;
            }
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                i += 1;
                while i < b.len() && is_word_char(b[i]) {
                    i += 1;
                }
                if i < b.len() && (b[i] == b'-' || b[i] == b'+') && matches!(b[i - 1], b'e' | b'E') {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            TokenKind::Number
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && is_word_char(b[i]) {
                i += 1;
            }
            let word = src[start..i].to_ascii_uppercase();
            if i < b.len() && b[i] == b'#' && matches!(word.as_str(), "T" | "TIME" | "LT" | "LTIME" | "D" | "DATE" | "TOD" | "TIME_OF_DAY") {
                // Also dates (D#2024-05-01) and times of day (TOD#12:30:00.5).
                let extra: &[u8] = match word.as_str() {
                    "D" | "DATE" => b"-",
                    "TOD" | "TIME_OF_DAY" => b":",
                    _ => b"",
                };
                i += 1;
                while i < b.len() && (is_word_char(b[i]) || b[i] == b'.' || extra.contains(&b[i])) {
                    i += 1;
                }
                TokenKind::TimeLiteral
            } else if i < b.len() && b[i] == b'#' && TYPE_NAMES.contains(&word.as_str()) {
                // Typed literal such as INT#5 or REAL#1.5
                i += 1;
                while i < b.len() && (is_word_char(b[i]) || matches!(b[i], b'.' | b'-' | b'#')) {
                    i += 1;
                }
                TokenKind::Number
            } else if KEYWORDS.contains(&word.as_str()) {
                TokenKind::Keyword
            } else if TYPE_NAMES.contains(&word.as_str()) {
                TokenKind::TypeName
            } else if BUILTINS.contains(&word.as_str()) {
                TokenKind::Builtin
            } else {
                TokenKind::Ident
            }
        } else {
            const OPS: [&str; 15] = [":=", "=>", "<>", "<=", ">=", "**", "+", "-", "*", "/", "=", "<", ">", "&", "."];
            if let Some(op) = OPS.iter().find(|op| src[i..].starts_with(**op)) {
                i += op.len();
                if *op == "." { TokenKind::Punct } else { TokenKind::Operator }
            } else if b"();:,[]".contains(&c) {
                i += 1;
                TokenKind::Punct
            } else {
                // Skip one whole UTF-8 character.
                i += src[i..].chars().next().map_or(1, char::len_utf8);
                TokenKind::Error
            }
        };
        out.push(Token { kind, start, end: i });
    }
    out
}

/// A name referenced from ST code, for cross-checking against the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    Local(String),
    Global(String),
}

/// All `#local` and `"global"` references in `src`, with their byte offsets.
pub fn references(src: &str) -> Vec<(usize, Reference)> {
    lex(src)
        .into_iter()
        .filter_map(|t| {
            let text = t.text(src);
            match t.kind {
                TokenKind::LocalRef => Some((t.start, Reference::Local(text[1..].to_string()))),
                TokenKind::GlobalRef => Some((t.start, Reference::Global(text[1..text.len() - 1].to_string()))),
                _ => None,
            }
        })
        .collect()
}

/// 1-based line and column for a byte offset.
pub fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let before = &src[..offset.min(src.len())];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use TokenKind::*;

    fn kinds(src: &str) -> Vec<(TokenKind, &str)> {
        lex(src).into_iter().filter(|t| t.kind != Whitespace).map(|t| (t.kind, t.text(src))).collect()
    }

    #[test]
    fn covers_every_byte() {
        let src = "IF #a > 10 THEN \"Motor\".run := TRUE; END_IF // done\n(* c *) x := 'it''s'; ü";
        let toks = lex(src);
        let mut pos = 0;
        for t in &toks {
            assert_eq!(t.start, pos);
            pos = t.end;
        }
        assert_eq!(pos, src.len());
    }

    #[test]
    fn classifies_tokens() {
        assert_eq!(
            kinds("IF #start AND NOT \"Stop\" THEN %Q0.0 := T#5s; END_IF"),
            vec![
                (Keyword, "IF"),
                (LocalRef, "#start"),
                (Keyword, "AND"),
                (Keyword, "NOT"),
                (GlobalRef, "\"Stop\""),
                (Keyword, "THEN"),
                (Address, "%Q0.0"),
                (Operator, ":="),
                (TimeLiteral, "T#5s"),
                (Punct, ";"),
                (Keyword, "END_IF"),
            ]
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(kinds("16#FF 1.5E-3 1_000 INT#5"), vec![(Number, "16#FF"), (Number, "1.5E-3"), (Number, "1_000"), (Number, "INT#5")]);
    }

    #[test]
    fn unterminated_things_are_errors() {
        assert_eq!(kinds("(* open")[0].0, Error);
        assert_eq!(kinds("'open")[0].0, Error);
        assert_eq!(kinds("\"open\nx")[0].0, Error);
    }

    #[test]
    fn finds_references() {
        let r = references("#a := \"Tag\" + \"DB\".x; // #notme");
        assert_eq!(
            r,
            vec![(0, Reference::Local("a".into())), (6, Reference::Global("Tag".into())), (14, Reference::Global("DB".into()))]
        );
    }

    #[test]
    fn line_and_column() {
        assert_eq!(line_col("ab\ncd", 4), (2, 2));
        assert_eq!(line_col("ab", 0), (1, 1));
    }
}
