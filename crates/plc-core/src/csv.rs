//! The file name of a TPO_CSV: text with parts the PLC fills in for each request.

/// A piece of the file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamePart {
    Text(String),
    /// `{no}`: the FileNo input; `{no:4}`: with leading zeros to that many digits.
    No(u8),
    /// `{date}`: 2026-01-31, local.
    Date,
    /// `{time}`: 235959, local.
    Time,
    /// `{name}`: text the program supplies in an array of characters.
    Name,
}

/// Splits `log_{date}.csv` into its parts. The PLC checks the finished name again.
pub fn parse_name(s: &str) -> Result<Vec<NamePart>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("no file name".into());
    }
    let mut out = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let (text, after) = match rest.split_once('{') {
            Some((t, a)) => (t, Some(a)),
            None => (rest, None),
        };
        if let Some(c) = text.chars().find(|c| !(c.is_ascii_alphanumeric() || "_-. ".contains(*c))) {
            return Err(match c {
                '/' | '\\' => "a file name, without folders: all files are in the device's CSV folder".into(),
                _ => format!("'{c}' can't be in the file name; use letters, digits, _ - . and spaces"),
            });
        }
        if !text.is_empty() {
            out.push(NamePart::Text(text.into()));
        }
        let Some(after) = after else { break };
        let (part, r) = after.split_once('}').ok_or("a { without its }")?;
        out.push(match part {
            "no" => NamePart::No(0),
            "date" => NamePart::Date,
            "time" => NamePart::Time,
            "name" => NamePart::Name,
            _ => match part.strip_prefix("no:").and_then(|n| n.parse().ok()) {
                Some(n @ 1..=10) => NamePart::No(n),
                _ => return Err(format!("{{{part}}} is not known; use {{no}}, {{no:4}}, {{date}}, {{time}} or {{name}}")),
            },
        });
        rest = r;
    }
    if s.starts_with(['.', '-']) || s.contains("..") {
        return Err("a file name can't start with . or - or have two points together".into());
    }
    if s.len() > 60 {
        return Err("the file name is too long (at most 60 characters)".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        use NamePart::*;
        let t = |s: &str| Text(s.into());
        assert_eq!(parse_name("log.csv").unwrap(), [t("log.csv")]);
        assert_eq!(parse_name(" {name} {date}_{time}-{no:3}{no}.csv").unwrap(), [Name, t(" "), Date, t("_"), Time, t("-"), No(3), No(0), t(".csv")]);
        for (bad, why) in [
            ("", "no file"), ("a/b", "without folders"), ("..\\b", "without folders"), ("a:b", "':'"), ("a{b", "without its }"), ("a}", "'}'"),
            ("{day}", "{day}"), ("{no:0}", "{no:0}"), ("{no:11}", "not known"), (".a", "start with"), ("a..b", "two points"),
        ] {
            let e = parse_name(bad).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }
}
