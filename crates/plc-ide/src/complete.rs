//! Names offered while typing an operand: at first the variables, tags and DBs, and after
//! each `.` or `[` what is in the structure, block instance or array typed so far.

use plc_core::types::{DataType, Elementary};
use plc_core::validate::STANDARD_FBS;
use plc_core::{BlockKind, BlockType, DataBlock, Interface, Project, Section, VarDecl};
use plc_vm::StdFb;

/// Something to put in the operand field.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub text: String,
    /// Its type and what it is.
    pub info: String,
    /// It has members or elements of its own to go on with.
    pub more: bool,
}

/// Array elements offered at once.
const MAX_ELEMENTS: i64 = 200;

/// A member of a structure (`.name`) or an element of an array (`[1]`), and its data type.
pub type Member = (String, String);

fn members_of(vars: &[VarDecl]) -> Vec<Member> {
    vars.iter().map(|v| (format!(".{}", v.name), v.data_type.clone())).collect()
}

/// What a value of type `ty` contains: a structure's members, a block instance's
/// parameters and statics, or an array's (first) elements. Empty for a single value.
pub fn type_members(p: &Project, ty: &DataType) -> Vec<Member> {
    match ty {
        DataType::Elementary(_) => Vec::new(),
        DataType::Array { lo, hi, elem } => {
            let last = (*hi).min(lo.saturating_add(MAX_ELEMENTS - 1));
            let elem = elem.to_string();
            (*lo..=last).map(|i| (format!("[{i}]"), elem.clone())).collect()
        }
        // In the order the compiler looks a type name up.
        DataType::Named(n) => {
            if let Some(u) = p.udt_by_name(n) {
                members_of(&u.members)
            } else if let Some(fb) = StdFb::from_name(n).filter(|_| STANDARD_FBS.iter().any(|s| s.eq_ignore_ascii_case(n))) {
                fb.fields().iter().map(|f| (format!(".{}", f.0), plc_compiler::ctypes::std_field_type(fb, f.1).name(&[]))).collect()
            } else if let Some(code) = p.block_by_name(n).filter(|b| b.block_type() == BlockType::Fb).and_then(|b| b.code()) {
                [Section::Input, Section::Output, Section::InOut, Section::Static].iter().flat_map(|s| members_of(code.interface.section(*s))).collect()
            } else {
                Vec::new()
            }
        }
    }
}

/// The members of a data block.
pub fn db_members(p: &Project, db: &DataBlock) -> Vec<Member> {
    match db {
        DataBlock::Instance { fb, .. } => type_members(p, &DataType::Named(fb.clone())),
        _ => members_of(p.global_vars(db).unwrap_or_default()),
    }
}

fn members_of_type_text(p: &Project, ty: &str) -> Vec<Member> {
    ty.parse::<DataType>().map(|t| type_members(p, &t)).unwrap_or_default()
}

/// An operand cut at its last `.` or open `[`.
#[derive(Debug, PartialEq)]
struct Typed<'a> {
    /// The first name, without `#` or quotes.
    root: &'a str,
    /// Whether it began with `#` (local) or `"` (global).
    local: bool,
    global: bool,
    /// The members and indexes passed through so far: `.name` and `[index]`.
    path: Vec<&'a str>,
    /// What follows it, being typed: `.na` or `[1`; None while still at the first name.
    last: Option<&'a str>,
}

fn split(text: &str) -> Option<Typed<'_>> {
    let text = text.trim();
    let local = text.starts_with('#');
    let global = text.starts_with('"');
    let body = if local || global { &text[1..] } else { text };
    // Numbers, times, addresses and expressions have no members.
    if !local && !global && !body.starts_with(|c: char| c.is_alphabetic() || c == '_') {
        return None;
    }
    let end = body.find(['.', '[', '"']).unwrap_or(body.len());
    let root = &body[..end];
    let mut rest = &body[end..];
    if global {
        rest = rest.strip_prefix('"').unwrap_or(rest);
    }
    let mut parts = Vec::new();
    let mut open = false;
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '.' => rest[1..].find(['.', '[']).map_or(rest.len(), |i| i + 1),
            '[' => {
                // To the matching bracket: an index can be a variable with an index.
                let mut depth = 0;
                let close = rest.char_indices().find(|(_, c)| {
                    depth += (*c == '[') as i32 - (*c == ']') as i32;
                    depth == 0
                });
                open = close.is_none();
                close.map_or(rest.len(), |(i, _)| i + 1)
            }
            _ => return None,
        };
        parts.push(&rest[..len]);
        rest = &rest[len..];
    }
    // `a[1]` is complete, as a name is before the next `.`: nothing is being typed.
    let last = if parts.last().is_some_and(|l| l.starts_with('.') || open) { parts.pop() } else { None };
    Some(Typed { root, local, global, path: parts, last })
}

/// The members at `path` below `members`, following array indexes whatever their value.
fn descend(p: &Project, mut members: Vec<Member>, path: &[&str]) -> Option<Vec<Member>> {
    for step in path {
        let ty = if step.starts_with('[') {
            members.first().filter(|m| m.0.starts_with('[')).map(|m| m.1.clone())?
        } else {
            let name = step.trim_end();
            members.iter().find(|m| m.0.eq_ignore_ascii_case(name)).map(|m| m.1.clone())?
        };
        members = members_of_type_text(p, &ty);
    }
    Some(members)
}

/// The name an operand begins with, as it is written in full, and what it contains.
fn root(p: &Project, iface: &Interface, t: &Typed) -> Option<(String, Vec<Member>)> {
    if !t.global
        && let Some((_, v)) = iface.find(t.root)
    {
        return Some((format!("#{}", v.name), members_of_type_text(p, &v.data_type)));
    }
    if t.local {
        return None;
    }
    let b = p.block_by_name(t.root)?;
    let BlockKind::Db(db) = &b.kind else { return None };
    Some((format!("\"{}\"", b.name), db_members(p, db)))
}

/// Every name an operand can begin with, and the members one level down, so that a
/// member is found by its own name too.
pub fn names(p: &Project, iface: &Interface) -> Vec<Suggestion> {
    let mut v = Vec::new();
    let mut add = |name: String, info: String, members: Vec<Member>| {
        // An array's elements would crowd out the rest: they come after its `[`.
        let below: Vec<Suggestion> = members
            .iter()
            .filter(|m| m.0.starts_with('.'))
            .map(|(m, ty)| Suggestion { text: format!("{name}{m}"), info: ty.clone(), more: !members_of_type_text(p, ty).is_empty() })
            .collect();
        v.push(Suggestion { text: name, info, more: !members.is_empty() });
        v.extend(below);
    };
    for (s, d) in iface.all() {
        add(format!("#{}", d.name), format!("{} · {}", d.data_type, s.label()), members_of_type_text(p, &d.data_type));
    }
    for t in &p.tags {
        add(format!("\"{}\"", t.name), format!("{} · {}", t.data_type, t.address), Vec::new());
    }
    for t in plc_core::system::SYSTEM_TAGS {
        add(format!("\"{}\"", t.name), format!("{} · system", t.data_type), Vec::new());
    }
    for b in &p.blocks {
        let BlockKind::Db(db) = &b.kind else { continue };
        let what = match db {
            DataBlock::Global { .. } => "global DB".into(),
            DataBlock::OfType { udt, .. } => format!("DB of {udt}"),
            DataBlock::Instance { fb, .. } => format!("instance of {fb}"),
        };
        add(format!("\"{}\"", b.name), what, db_members(p, db));
    }
    v
}

/// The members where `text` is being typed: what stands before them, the members, and
/// what has been typed of one (`.na`, `[1`, or nothing yet).
fn place<'a>(p: &Project, iface: &Interface, t: &Typed<'a>) -> Option<(String, Vec<Member>, &'a str)> {
    let (name, members) = root(p, iface, t)?;
    Some((format!("{name}{}", t.path.concat()), descend(p, members, &t.path)?, t.last.unwrap_or("")))
}

/// Whether `text` is the full name of something, so that nothing needs to be added to it.
pub fn is_complete(p: &Project, iface: &Interface, names: &[Suggestion], text: &str) -> bool {
    let text = text.trim();
    if names.iter().any(|n| n.text.eq_ignore_ascii_case(text)) {
        return true;
    }
    let Some(t) = split(text) else { return false };
    match place(p, iface, &t) {
        Some((_, members, typed)) if t.last.is_some() => members.iter().any(|m| m.0.eq_ignore_ascii_case(typed)),
        Some(_) => !t.path.is_empty(),
        None => false,
    }
}

/// What to offer for `text`, best first. `names` is [`names`] for the same project.
pub fn suggest(p: &Project, iface: &Interface, names: &[Suggestion], text: &str) -> Vec<Suggestion> {
    let text = text.trim();
    let offer = |before: &str, (m, ty): &Member| Suggestion { text: format!("{before}{m}"), info: ty.clone(), more: !members_of_type_text(p, ty).is_empty() };
    let typed = split(text);
    if let Some(t) = typed.as_ref().filter(|t| t.last.is_some() || !t.path.is_empty()) {
        // Past the first name: only what is really there.
        let Some((before, members, last)) = place(p, iface, t) else { return Vec::new() };
        let last = last.to_ascii_lowercase();
        let (kind, part) = last.split_at(last.len().min(1));
        let part = part.trim();
        // `"Data".motor` with "motor" a structure: what is in it, without waiting for
        // the dot, and then "motor2".
        let inside = members.iter().find(|m| m.0.eq_ignore_ascii_case(&last));
        let mut found: Vec<Suggestion> = inside
            .map(|(m, ty)| members_of_type_text(p, ty).iter().map(|x| offer(&format!("{before}{m}"), x)).collect())
            .unwrap_or_default();
        let mut others: Vec<&Member> =
            members.iter().filter(|m| m.0.starts_with(kind) && m.0[1..].to_ascii_lowercase().contains(part) && !m.0.eq_ignore_ascii_case(&last)).collect();
        others.sort_by_key(|m| !m.0[1..].to_ascii_lowercase().starts_with(part));
        found.extend(others.into_iter().map(|m| offer(&before, m)));
        return found;
    }
    // A first name: what is in it if it is complete, then the names that contain it.
    // (`deep` is not yet: it becomes `"Deep"` first.)
    let whole = names.iter().any(|n| n.more && n.text.eq_ignore_ascii_case(text));
    let mut found: Vec<Suggestion> = match typed.as_ref().filter(|_| whole).and_then(|t| place(p, iface, t)) {
        Some((before, members, _)) => members.iter().map(|m| offer(&before, m)).collect(),
        None => Vec::new(),
    };
    let needle = text.trim_start_matches(['#', '"']).to_ascii_lowercase();
    let mut others: Vec<&Suggestion> =
        names.iter().filter(|s| !s.text.eq_ignore_ascii_case(text) && s.text.to_ascii_lowercase().contains(&needle) && !found.iter().any(|f| f.text == s.text)).collect();
    others.sort_by_key(|s| !s.text[1..].to_ascii_lowercase().starts_with(&needle));
    found.extend(others.into_iter().cloned());
    found
}

/// Longest array whose elements a list of all values includes.
const MAX_LISTED_ELEMENTS: i64 = 32;
/// Most values such a list holds.
pub const MAX_VALUES: usize = 2000;

/// Adds every single value in `prefix`, of type `ty`, to `out`, through all structures,
/// block instances and short arrays in it. Stops at [`MAX_VALUES`].
pub fn values_below(p: &Project, prefix: &str, ty: &str, out: &mut Vec<(String, String)>) {
    fn walk(p: &Project, prefix: &str, ty: &str, inside: &mut Vec<String>, out: &mut Vec<(String, String)>) {
        if out.len() >= MAX_VALUES {
            return;
        }
        let Ok(t) = ty.parse::<DataType>() else { return };
        match &t {
            DataType::Elementary(Elementary::String | Elementary::Char | Elementary::HwIo) => return,
            DataType::Elementary(_) => return out.push((prefix.to_string(), ty.to_string())),
            DataType::Array { lo, hi, .. } if hi.saturating_sub(*lo) >= MAX_LISTED_ELEMENTS => return,
            DataType::Array { .. } => {}
            DataType::Named(n) => {
                // A type that contains itself is an error, reported elsewhere.
                let n = n.to_ascii_lowercase();
                if inside.contains(&n) {
                    return;
                }
                inside.push(n);
            }
        }
        for (m, ty) in type_members(p, &t) {
            walk(p, &format!("{prefix}{m}"), &ty, inside, out);
        }
        if matches!(t, DataType::Named(_)) {
            inside.pop();
        }
    }
    walk(p, prefix, ty, &mut Vec::new(), out);
}

#[cfg(test)]
mod tests {
    use super::*;
    

    /// DB "Plant" with line[1..3] of Line, Line.motor of Motor, Motor.speed of Limits.
    fn project() -> (Project, Interface) {
        let mut p = plc_core::example::example_project();
        let mut udt = |name: &str, members: &[(&str, &str)]| {
            let id = p.add_udt(name);
            p.udt_mut(id).unwrap().members = members.iter().map(|(n, t)| VarDecl::new(n, t)).collect();
        };
        udt("Limits", &[("low", "Real"), ("high", "Real")]);
        udt("Motor", &[("run", "Bool"), ("speed", "\"Limits\""), ("spare", "Int")]);
        udt("Line", &[("motor", "\"Motor\""), ("count", "DInt")]);
        let vars = vec![VarDecl::new("line", "Array[1..3] of \"Line\""), VarDecl::new("total", "DInt")];
        p.add_block("Plant", 50, BlockKind::Db(DataBlock::Global { vars }));
        p.add_block("Line_DB", 51, BlockKind::Db(DataBlock::of_type("Line")));
        let iface = Interface {
            in_out: vec![VarDecl::new("m", "\"Line\"")],
            stat: vec![VarDecl::new("tmr", "TON"), VarDecl::new("belt", "\"Conveyor\""), VarDecl::new("grid", "Array[0..1] of Array[0..1] of \"Limits\"")],
            ..Default::default()
        };
        (p, iface)
    }

    fn texts(text: &str) -> Vec<String> {
        let (p, i) = project();
        let n = names(&p, &i);
        suggest(&p, &i, &n, text).into_iter().map(|s| s.text).collect()
    }

    #[test]
    fn goes_on_after_every_dot() {
        assert_eq!(texts("\"Line_DB\"."), ["\"Line_DB\".motor", "\"Line_DB\".count"]);
        assert_eq!(texts("\"Line_DB\".motor."), ["\"Line_DB\".motor.run", "\"Line_DB\".motor.speed", "\"Line_DB\".motor.spare"]);
        assert_eq!(texts("\"Line_DB\".motor.speed."), ["\"Line_DB\".motor.speed.low", "\"Line_DB\".motor.speed.high"]);
        assert_eq!(texts("#m.motor.speed.hi"), ["#m.motor.speed.high"]);
        // Nothing below a single value, or after a name that isn't there.
        assert!(texts("\"Line_DB\".motor.speed.low.").is_empty());
        assert!(texts("\"Line_DB\".nothing.").is_empty());
    }

    #[test]
    fn filters_and_puts_what_starts_with_it_first() {
        assert_eq!(texts("\"Line_DB\".motor.sp"), ["\"Line_DB\".motor.speed", "\"Line_DB\".motor.spare"]);
        assert_eq!(texts("\"Line_DB\".motor.R"), ["\"Line_DB\".motor.run", "\"Line_DB\".motor.spare"]);
    }

    #[test]
    fn a_complete_structure_shows_its_members() {
        assert_eq!(texts("\"Line_DB\".motor.speed"), ["\"Line_DB\".motor.speed.low", "\"Line_DB\".motor.speed.high"]);
        assert_eq!(texts("\"Line_DB\"")[0], "\"Line_DB\".motor");
        // A complete single value: nothing more to offer.
        assert!(texts("\"Line_DB\".motor.speed.low").is_empty());
    }

    #[test]
    fn a_name_that_begins_another_hides_neither() {
        let (mut p, mut i) = project();
        i.stat.push(VarDecl::new("mode", "Int"));
        let id = p.udt_by_name("Line").unwrap().id;
        p.udt_mut(id).unwrap().members.push(VarDecl::new("motor2", "Int"));
        let n = names(&p, &i);
        let t = |s: &str| suggest(&p, &i, &n, s).into_iter().map(|s| s.text).collect::<Vec<_>>();
        assert!(t("#m").contains(&"#mode".to_string()) && t("#m")[0] == "#m.motor", "{:?}", t("#m"));
        assert_eq!(t("#m.motor"), ["#m.motor.run", "#m.motor.speed", "#m.motor.spare", "#m.motor2"]);
    }

    #[test]
    fn complete_names() {
        let (p, i) = project();
        let n = names(&p, &i);
        for t in ["\"Line_DB\"", "#m", "\"Line_DB\".motor", "#m.motor.speed.low", "\"Plant\".line[2]", "#grid[1][0].LOW", "\"Start\""] {
            assert!(is_complete(&p, &i, &n, t), "{t}");
        }
        for t in ["", "\"Line", "\"Line_DB\".", "#m.motor.sp", "\"Plant\".line[", "#nothing", "12"] {
            assert!(!is_complete(&p, &i, &n, t), "{t}");
        }
    }

    #[test]
    fn through_arrays() {
        assert_eq!(texts("\"Plant\".line["), ["\"Plant\".line[1]", "\"Plant\".line[2]", "\"Plant\".line[3]"]);
        assert_eq!(texts("\"Plant\".line[2]"), ["\"Plant\".line[2].motor", "\"Plant\".line[2].count"]);
        assert_eq!(texts("\"Plant\".line[2].motor.speed.l"), ["\"Plant\".line[2].motor.speed.low"]);
        assert_eq!(texts("\"Plant\".line[#ix[1]].co"), ["\"Plant\".line[#ix[1]].count"]);
        assert_eq!(texts("#grid[1][0].h"), ["#grid[1][0].high"]);
        // An array has no members, only elements.
        assert!(texts("\"Plant\".line.").is_empty());
    }

    #[test]
    fn through_block_instances() {
        assert_eq!(texts("#tmr.E"), ["#tmr.ET"]);
        assert!(texts("#belt.").contains(&"#belt.tmr".to_string()));
        assert!(texts("#belt.tmr.").contains(&"#belt.tmr.Q".to_string()));
        assert!(texts("\"Conveyor_DB\".tmr.").contains(&"\"Conveyor_DB\".tmr.ET".to_string()));
    }

    #[test]
    fn names_without_quotes_are_completed() {
        assert_eq!(texts("line_db.motor.ru"), ["\"Line_DB\".motor.run"]);
        assert_eq!(texts("m.motor.ru"), ["#m.motor.run"]);
        assert_eq!(texts("\"Line_DB.mo"), ["\"Line_DB\".motor"]);
    }

    #[test]
    fn numbers_and_addresses_get_no_members() {
        for t in ["3.", "%I0.", "T#1.5s", "-2.5"] {
            assert!(texts(t).is_empty(), "{t}");
        }
    }

    #[test]
    fn first_names() {
        let t = texts("Line");
        assert_eq!(t[0], "\"Line_DB\"");
        assert!(t.contains(&"\"Plant\".line".to_string()));
        assert!(texts("").len() > 10);
        assert_eq!(texts("line_db")[0], "\"Line_DB\"");
    }

    #[test]
    fn deep_suggestions_compile() {
        let (p, _) = project();
        let c = plc_compiler::compile(&p).expect("compiles");
        let mut out = Vec::new();
        values_below(&p, "\"Plant\".line", "Array[1..3] of \"Line\"", &mut out);
        assert_eq!(out.len(), 3 * 5);
        assert!(out.iter().any(|o| o.0 == "\"Plant\".line[3].motor.speed.high"));
        for (op, _) in out {
            assert!(c.resolve(&op, None).unwrap_or_else(|e| panic!("{op}: {e}")).1.vm_ty().is_some());
        }
    }

    #[test]
    fn a_type_containing_itself_does_not_hang() {
        let mut p = plc_core::example::example_project();
        let id = p.add_udt("Loop");
        p.udt_mut(id).unwrap().members = vec![VarDecl::new("a", "Int"), VarDecl::new("next", "\"Loop\"")];
        let mut out = Vec::new();
        values_below(&p, "\"X\"", "\"Loop\"", &mut out);
        assert_eq!(out, [("\"X\".a".to_string(), "Int".to_string())]);
    }
}
