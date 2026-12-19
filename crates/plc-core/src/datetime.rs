//! Date and Time_Of_Day values as TIA Portal stores them: a Date is the number of days
//! since 1990-01-01, a Time_Of_Day the milliseconds since midnight.

/// The first day a Date can hold.
pub const DATE_EPOCH: (i32, u32, u32) = (1990, 1, 1);
/// Days from 1970-01-01 (Unix time) to 1990-01-01.
pub const UNIX_TO_DATE_DAYS: i64 = 7305;
/// The last day a Date can hold: 2168-12-31.
pub const DATE_MAX: i64 = 65_378;
pub const MS_PER_DAY: i64 = 86_400_000;

/// Days since 1970-01-01 of a calendar date (proleptic Gregorian).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The calendar date of a number of days since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as i32;
    (y, m, d)
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Parses the body of a Date literal (`2024-05-01`, after `D#` or `DATE#`) into days
/// since 1990-01-01.
pub fn parse_date(body: &str) -> Option<i64> {
    let mut it = body.trim().split('-');
    let y: i32 = it.next()?.trim().parse().ok()?;
    let m: u32 = it.next()?.trim().parse().ok()?;
    let d: u32 = it.next()?.trim().parse().ok()?;
    if it.next().is_some() || !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    let days = days_from_civil(y, m, d) - UNIX_TO_DATE_DAYS;
    (0..=DATE_MAX).contains(&days).then_some(days)
}

/// Parses the body of a Time_Of_Day literal (`12:30`, `12:30:15`, `12:30:15.250`,
/// after `TOD#` or `TIME_OF_DAY#`) into milliseconds since midnight.
pub fn parse_tod(body: &str) -> Option<i64> {
    let mut it = body.trim().split(':');
    let h: i64 = it.next()?.trim().parse().ok()?;
    let m: i64 = it.next()?.trim().parse().ok()?;
    let s: f64 = match it.next() {
        Some(s) => s.trim().parse().ok()?,
        None => 0.0,
    };
    if it.next().is_some() || !(0..24).contains(&h) || !(0..60).contains(&m) || !(0.0..60.0).contains(&s) {
        return None;
    }
    Some(h * 3_600_000 + m * 60_000 + (s * 1000.0).round() as i64)
}

/// A Date as `D#2024-05-01`.
pub fn format_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days + UNIX_TO_DATE_DAYS);
    format!("D#{y:04}-{m:02}-{d:02}")
}

/// A Time_Of_Day as `TOD#12:30:15` (with `.250` when there are milliseconds).
pub fn format_tod(ms: i64) -> String {
    let ms = ms.rem_euclid(MS_PER_DAY);
    let (h, m, s, f) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
    if f == 0 { format!("TOD#{h:02}:{m:02}:{s:02}") } else { format!("TOD#{h:02}:{m:02}:{s:02}.{f:03}") }
}

/// Splits a literal such as `D#2024-05-01` or `TOD#12:00` into its kind and body.
pub fn split_literal(text: &str) -> Option<(LiteralKind, &str)> {
    let (prefix, body) = text.split_once('#')?;
    let kind = match prefix.to_ascii_uppercase().as_str() {
        "D" | "DATE" => LiteralKind::Date,
        "TOD" | "TIME_OF_DAY" => LiteralKind::Tod,
        "T" | "TIME" | "LT" | "LTIME" => LiteralKind::Time,
        _ => return None,
    };
    Some((kind, body))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiteralKind {
    Time,
    Date,
    Tod,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        assert_eq!(parse_date("1990-01-01"), Some(0));
        assert_eq!(parse_date("2168-12-31"), Some(DATE_MAX));
        assert_eq!(parse_date("2169-01-01"), None);
        assert_eq!(parse_date("1989-12-31"), None);
        assert_eq!(parse_date("2024-02-30"), None);
        let d = parse_date("2024-02-29").unwrap();
        assert_eq!(format_date(d), "D#2024-02-29");
        for days in [0, 1, 59, 60, 365, 10_000, 12_477, DATE_MAX] {
            let (y, m, dd) = civil_from_days(days + UNIX_TO_DATE_DAYS);
            assert_eq!(parse_date(&format!("{y}-{m}-{dd}")), Some(days));
        }
    }

    #[test]
    fn times_of_day() {
        assert_eq!(parse_tod("00:00"), Some(0));
        assert_eq!(parse_tod("12:30:15.25"), Some(45_015_250));
        assert_eq!(parse_tod("23:59:59.999"), Some(MS_PER_DAY - 1));
        assert_eq!(parse_tod("24:00"), None);
        assert_eq!(format_tod(45_015_250), "TOD#12:30:15.250");
        assert_eq!(format_tod(8 * 3_600_000), "TOD#08:00:00");
        assert_eq!(split_literal("tod#8:00").map(|l| l.0), Some(LiteralKind::Tod));
    }
}
