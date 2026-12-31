//! The text of the files: records of memory to rows, and back.

use plc_vm::csv::*;

pub const EOL: &str = "\r\n";
pub const DAY: i64 = 86_400_000;
/// Unix days of 1990-01-01, where the PLC's Date starts.
const DATE_0: i64 = 7305;
const TIMESTAMP: &str = "Timestamp";

/// A Unix day as 2026-01-31.
pub fn date(days: i64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{:02}", doy - (153 * mp + 2) / 5 + 1)
}

/// A time of day in ms as 23:59:59.999.
pub fn time(ms: i64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}.{:03}", s / 3600, s / 60 % 60, s % 60, ms % 1000)
}

fn digits(s: &str) -> Option<i64> {
    (!s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

/// The Unix day of a date, if there is such a day.
fn parse_date(s: &str) -> Option<i64> {
    let mut p = s.split('-');
    let (y, m, d) = (digits(p.next()?)?, digits(p.next()?)?, digits(p.next()?)?);
    if p.next().is_some() || !(1990..=2168).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let (y2, mp) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let doy = (153 * mp + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    // The 31st of a shorter month comes back as another day.
    (date(days) == format!("{y:04}-{m:02}-{d:02}")).then_some(days)
}

fn parse_time(s: &str) -> Option<i64> {
    let (hms, ms) = s.split_once('.').unwrap_or((s, "0"));
    let mut p = hms.split(':');
    let (h, m, s) = (digits(p.next()?)?, digits(p.next()?)?, p.next().map_or(Some(0), digits)?);
    if p.next().is_some() || h > 23 || m > 59 || s > 59 || ms.len() > 3 {
        return None;
    }
    Some(((h * 60 + m) * 60 + s) * 1000 + digits(&format!("{ms:0<3}"))?)
}

/// Adds a value to a row, in quotes if it needs them.
fn field(out: &mut String, sep: u8, s: &str) {
    if s.bytes().any(|b| b == sep || matches!(b, b'"' | b'\r' | b'\n')) {
        out.push('"');
        out.push_str(&s.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(s);
    }
}

fn names(o: &CsvObject) -> impl Iterator<Item = &str> {
    o.timestamp.then_some(TIMESTAMP).into_iter().chain(o.columns.iter().map(|c| c.name.as_str()))
}

/// The header row.
pub fn header(o: &CsvObject) -> String {
    let mut s = String::new();
    for (i, n) in names(o).enumerate() {
        if i > 0 {
            s.push(o.separator as char);
        }
        field(&mut s, o.separator, n);
    }
    s + EOL
}

fn real(v: f64, short: String, long: String) -> String {
    // Powers of ten rather than rows of zeros.
    if v != 0.0 && v.is_finite() && !(1e-5..1e15).contains(&v.abs()) { long } else { short }
}

fn value(ty: ColType, b: &[u8], decimal_comma: bool) -> String {
    let int = |signed: bool| {
        let mut a = [if signed && b[b.len() - 1] & 0x80 != 0 { 0xFF } else { 0 }; 16];
        a[..b.len()].copy_from_slice(b);
        i128::from_le_bytes(a)
    };
    let number = |s: String| if decimal_comma { s.replace('.', ",") } else { s };
    match ty {
        ColType::Bool => (b[0] & 1).to_string(),
        ColType::I8 | ColType::I16 | ColType::I32 | ColType::I64 => int(true).to_string(),
        ColType::U8 | ColType::U16 | ColType::U32 | ColType::U64 => int(false).to_string(),
        ColType::F32 => {
            let v = f32::from_le_bytes(b.try_into().unwrap());
            number(real(v as f64, v.to_string(), format!("{v:e}")))
        }
        ColType::F64 => {
            let v = f64::from_le_bytes(b.try_into().unwrap());
            number(real(v, v.to_string(), format!("{v:e}")))
        }
        ColType::Date => date(int(false) as i64 + DATE_0),
        ColType::Tod => time(int(false) as i64),
        ColType::Text(_) => b.iter().take_while(|c| **c != 0).map(|c| *c as char).collect(),
    }
}

/// Adds the rows for the records of a request.
pub fn write_records(o: &CsvObject, job: &Job, out: &mut String) {
    let stamp = job.time.map_or(String::new(), |t| {
        let t = plc_vm::stdfb::local_time(t, o.utc_offset_min, o.dst);
        let s = format!("{} {}", date(t.div_euclid(DAY)), time(t.rem_euclid(DAY)));
        if o.decimal_comma { s.replace('.', ",") } else { s }
    });
    for rec in job.data.chunks_exact(o.stride as usize) {
        let start = out.len();
        if o.timestamp {
            field(out, o.separator, &stamp);
        }
        for (i, c) in o.columns.iter().enumerate() {
            if i > 0 || o.timestamp {
                out.push(o.separator as char);
            }
            let at = c.offset as usize;
            field(out, o.separator, &value(c.ty, &rec[at..at + c.ty.size() as usize], o.decimal_comma));
        }
        // An empty text alone on its row would look like no row at all.
        if out.len() == start {
            out.push_str("\"\"");
        }
        out.push_str(EOL);
    }
}

/// Puts a value into its bytes of a record. None: it doesn't fit there.
fn parse_value(ty: ColType, s: &str, decimal_comma: bool, b: &mut [u8]) -> Option<()> {
    if let ColType::Text(_) = ty {
        let chars: Vec<u8> = s.chars().map(|c| u8::try_from(c as u32).ok().filter(|c| *c != 0)).collect::<Option<_>>()?;
        b.fill(0);
        b.get_mut(..chars.len())?.copy_from_slice(&chars);
        return Some(());
    }
    let s = s.trim();
    let real = || -> Option<String> {
        match (decimal_comma, s.contains('.'), s.contains(',')) {
            (true, true, _) | (false, _, true) => None,
            _ => Some(s.replace(',', ".")),
        }
    };
    // Too large a number reads as infinite: only taken if the file says so.
    let named = s.bytes().any(|c| matches!(c, b'n' | b'N'));
    let mut int = |lo: i128, hi: i128| {
        let v: i128 = s.parse().ok()?;
        b.copy_from_slice(&v.to_le_bytes()[..b.len()]);
        (lo..=hi).contains(&v).then_some(())
    };
    match ty {
        ColType::Bool => {
            b[0] = match s.to_ascii_uppercase().as_str() {
                "1" | "TRUE" => 1,
                "0" | "FALSE" => 0,
                _ => return None,
            };
            Some(())
        }
        ColType::I8 => int(i8::MIN as i128, i8::MAX as i128),
        ColType::I16 => int(i16::MIN as i128, i16::MAX as i128),
        ColType::I32 => int(i32::MIN as i128, i32::MAX as i128),
        ColType::I64 => int(i64::MIN as i128, i64::MAX as i128),
        ColType::U8 => int(0, u8::MAX as i128),
        ColType::U16 => int(0, u16::MAX as i128),
        ColType::U32 => int(0, u32::MAX as i128),
        ColType::U64 => int(0, u64::MAX as i128),
        ColType::F32 => {
            let v: f32 = real()?.parse().ok()?;
            b.copy_from_slice(&v.to_le_bytes());
            (v.is_finite() || named).then_some(())
        }
        ColType::F64 => {
            let v: f64 = real()?.parse().ok()?;
            b.copy_from_slice(&v.to_le_bytes());
            (v.is_finite() || named).then_some(())
        }
        ColType::Date => {
            let d = u16::try_from(parse_date(s)? - DATE_0).ok()?;
            b.copy_from_slice(&d.to_le_bytes());
            Some(())
        }
        ColType::Tod => {
            b.copy_from_slice(&(parse_time(s)? as u32).to_le_bytes());
            Some(())
        }
        ColType::Text(_) => None,
    }
}

/// Splits a file into rows; empty lines are left out.
struct Rows<'a> {
    s: &'a [u8],
    at: usize,
    sep: u8,
}

impl Rows<'_> {
    fn new(s: &str, sep: u8) -> Rows<'_> {
        Rows { s: s.as_bytes(), at: 0, sep }
    }

    /// The next row, into `row`: false at the end. The separator, quotes and line ends
    /// are single bytes that are no part of any other character.
    fn next(&mut self, row: &mut Vec<String>) -> bool {
        while self.s.get(self.at).is_some_and(|c| matches!(c, b'\r' | b'\n')) {
            self.at += 1;
        }
        row.clear();
        if self.at >= self.s.len() {
            return false;
        }
        loop {
            let mut v = Vec::new();
            if self.s.get(self.at) == Some(&b'"') {
                self.at += 1;
                while let Some(&c) = self.s.get(self.at) {
                    self.at += 1;
                    if c != b'"' {
                        v.push(c);
                    } else if self.s.get(self.at) == Some(&b'"') {
                        v.push(b'"');
                        self.at += 1;
                    } else {
                        break;
                    }
                }
            }
            let from = self.at;
            while self.s.get(self.at).is_some_and(|c| *c != self.sep && !matches!(c, b'\r' | b'\n')) {
                self.at += 1;
            }
            v.extend_from_slice(&self.s[from..self.at]);
            row.push(String::from_utf8(v).unwrap_or_default());
            if self.s.get(self.at) != Some(&self.sep) {
                return true;
            }
            self.at += 1;
        }
    }
}

/// The text of a file: UTF-8, or else Latin-1, which older spreadsheets write.
fn text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    }
}

/// Whether a file starting with these bytes has our header, so that rows can be added.
pub fn same_header(o: &CsvObject, start: &[u8]) -> bool {
    let mut row = Vec::new();
    // Only the line itself: the end of `start` may be half a character.
    let line = start.split_inclusive(|b| *b == b'\n').find(|l| !l.trim_ascii().is_empty()).unwrap_or_default();
    Rows::new(&text(line), o.separator).next(&mut row) && row.iter().map(|s| s.trim()).eq(names(o))
}

/// Reads records from a file into the layout of memory. All or none: an unfit value
/// among them is an error that names its record.
pub fn parse_records(o: &CsvObject, job: &Job, file: &[u8]) -> Outcome {
    let file = text(file);
    let mut rows = Rows::new(&file, o.separator);
    let mut row = Vec::new();
    // Where in a row each column is: by its name if there is a header.
    let first = usize::from(o.timestamp);
    let mut places: Vec<usize> = (first..first + o.columns.len()).collect();
    if o.header {
        rows.next(&mut row);
        for (p, c) in places.iter_mut().zip(&o.columns) {
            match row.iter().position(|n| n.trim().eq_ignore_ascii_case(&c.name)) {
                Some(i) => *p = i,
                None => return Outcome::error(STATUS_COLUMNS_DIFFER),
            }
        }
    }
    let from = job.row.max(1) as u32;
    let most = if job.rows == 0 { o.rows } else { job.rows as u32 };
    let mut out = Outcome::default();
    while rows.next(&mut row) {
        out.file_rows += 1;
        if out.file_rows < from || out.rows >= most {
            continue;
        }
        let at = out.data.len();
        out.data.resize(at + o.stride as usize, 0);
        for (c, p) in o.columns.iter().zip(&places) {
            let b = at + c.offset as usize;
            let ok = row.get(*p).and_then(|s| parse_value(c.ty, s, o.decimal_comma, &mut out.data[b..b + c.ty.size() as usize]));
            if ok.is_none() {
                return Outcome { error_row: out.file_rows, ..Outcome::error(STATUS_BAD_VALUE) };
            }
        }
        out.rows += 1;
    }
    out
}
