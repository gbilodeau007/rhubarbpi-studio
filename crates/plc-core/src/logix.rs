//! Allen-Bradley Logix tag names, as a TPO_LogixClient's jobs give them:
//! `Speed`, `Line[2].Motor.Run`, `Table[1,4]`, `Program:MainProgram.Count`.

/// A part of a tag name: a tag or member, or an array index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    Name(String),
    Index(u32),
}

/// Splits a tag name into its parts. Err: what is wrong with it.
pub fn parse_tag(tag: &str) -> Result<Vec<Segment>, String> {
    let mut out = Vec::new();
    let tag = tag.trim();
    if tag.is_empty() {
        return Err("no AB tag".into());
    }
    let mut parts = tag.split('.');
    // "Program:Name" is one part, followed by the tag of that program.
    if let Some(program) = tag.get(..8).filter(|p| p.eq_ignore_ascii_case("Program:")) {
        let name = parts.next().unwrap_or_default()[program.len()..].to_string();
        check_name(&name)?;
        out.push(Segment::Name(format!("Program:{name}")));
        if tag.len() == program.len() + name.len() {
            return Err(format!("{tag} is a program: add a tag of it, as in Program:{name}.Speed"));
        }
    }
    for part in parts {
        let (name, index) = match part.split_once('[') {
            Some((n, i)) => (n, Some(i.strip_suffix(']').ok_or_else(|| format!("missing ']' in {part}"))?)),
            None => (part, None),
        };
        if !out.is_empty() && !name.is_empty() && name.bytes().all(|c| c.is_ascii_digit()) {
            return Err(format!("{tag} is one bit of an integer: use the whole integer"));
        }
        check_name(name)?;
        out.push(Segment::Name(name.to_string()));
        if let Some(index) = index {
            let list: Vec<&str> = index.split(',').collect();
            if list.len() > 3 {
                return Err(format!("{part} has more than 3 indexes"));
            }
            for i in list {
                out.push(Segment::Index(i.trim().parse().map_err(|_| format!("[{index}] must be a number, as in {name}[0]"))?));
            }
        }
    }
    Ok(out)
}

fn check_name(n: &str) -> Result<(), String> {
    // Colons occur in module tags, such as Local:1:I.
    let ok = n.len() <= 40 && n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b':');
    if ok { Ok(()) } else { Err(format!("\"{n}\" is not an AB tag name")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_names() {
        let n = |s: &str| Segment::Name(s.into());
        assert_eq!(parse_tag(" Speed "), Ok(vec![n("Speed")]));
        assert_eq!(parse_tag("Line[2].Motor.Run"), Ok(vec![n("Line"), Segment::Index(2), n("Motor"), n("Run")]));
        assert_eq!(parse_tag("Table[1, 400]"), Ok(vec![n("Table"), Segment::Index(1), Segment::Index(400)]));
        assert_eq!(parse_tag("program:Main.Count"), Ok(vec![n("Program:Main"), n("Count")]));
        assert_eq!(parse_tag("Local:1:I.Data"), Ok(vec![n("Local:1:I"), n("Data")]));
        for bad in ["", "1abc", "a b", "A[", "A[x]", "A[1,2,3,4]", "A..B", "A.", "Program:Main", "Program:.X", "é", "Word.3"] {
            assert!(parse_tag(bad).is_err(), "{bad}");
        }
    }
}
