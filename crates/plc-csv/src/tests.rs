use super::*;

/// 2026-07-04 05:06:07.089 UTC.
const T: i64 = 1_783_141_567_089;

/// A folder of the test's own, removed at its end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("plc-csv-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn store(&self) -> Store {
        Store { min_free: 0, ..Store::new(self.0.join("csv")) }
    }
    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join("csv").join(name)).unwrap()
    }
    fn put(&self, name: &str, text: impl AsRef<[u8]>) {
        std::fs::create_dir_all(self.0.join("csv")).unwrap();
        std::fs::write(self.0.join("csv").join(name), text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn object(columns: &[(&str, ColType)], rows: u32) -> CsvObject {
    let mut at = 0;
    let columns: Vec<Column> = columns
        .iter()
        .map(|(n, ty)| {
            let a = if let ColType::Text(_) = ty { 1 } else { ty.size() };
            at = u32::next_multiple_of(at, a);
            let c = Column { name: n.to_string(), ty: *ty, offset: at };
            at += ty.size();
            c
        })
        .collect();
    CsvObject {
        addr: 0,
        name: vec![NamePart::Text("log".into())],
        name_chars: (0, 0),
        separator: b',',
        decimal_comma: false,
        header: true,
        timestamp: false,
        utc_offset_min: 0,
        dst: 0,
        base: 0,
        stride: at.next_multiple_of(8),
        rows,
        columns,
    }
}

fn job(mode: Mode) -> Job {
    Job { object: 0, request: 1, mode: Some(mode), file_no: 7, row: 0, rows: 0, time: Some(T), name_chars: vec![], data: vec![] }
}

/// Records of an Int and a Real.
fn records(list: &[(i16, f32)]) -> Vec<u8> {
    list.iter().flat_map(|(a, b)| [&a.to_le_bytes()[..], &[0, 0], &b.to_le_bytes()].concat()).collect()
}

fn pair() -> CsvObject {
    object(&[("n", ColType::I16), ("level", ColType::F32)], 3)
}

fn write(s: &Store, o: &CsvObject, mode: Mode, list: &[(i16, f32)]) -> Outcome {
    s.run(o, &Job { data: records(list), ..job(mode) })
}

#[test]
fn create_append_overwrite_read_delete() {
    let d = Dir::new("modes");
    let (s, o) = (d.store(), pair());
    assert_eq!(s.run(&o, &job(Mode::Read)).status, STATUS_NOT_FOUND);
    assert_eq!(s.run(&o, &job(Mode::Delete)).status, STATUS_NOT_FOUND);
    assert_eq!(s.run(&o, &job(Mode::Create)), Outcome::default());
    assert_eq!(d.text("log.csv"), "n,level\r\n");
    assert_eq!(s.run(&o, &job(Mode::Create)).status, STATUS_EXISTS);
    assert_eq!(write(&s, &o, Mode::Append, &[(1, 0.5), (-2, 1.25)]).rows, 2);
    write(&s, &o, Mode::Append, &[(3, 1e20)]);
    assert_eq!(d.text("log.csv"), "n,level\r\n1,0.5\r\n-2,1.25\r\n3,1e20\r\n");
    let r = s.run(&o, &job(Mode::Read));
    assert_eq!((r.status, r.rows, r.file_rows, &r.data), (0, 3, 3, &records(&[(1, 0.5), (-2, 1.25), (3, 1e20)])));
    let r = s.run(&o, &Job { row: 2, rows: 1, ..job(Mode::Read) });
    assert_eq!((r.status, r.rows, r.file_rows, &r.data), (0, 1, 3, &records(&[(-2, 1.25)])));
    // Past the end there is nothing, which is no error.
    let r = s.run(&o, &Job { row: 4, ..job(Mode::Read) });
    assert_eq!((r.status, r.rows, r.file_rows), (0, 0, 3));
    write(&s, &o, Mode::Overwrite, &[(9, 9.0)]);
    assert_eq!(d.text("log.csv"), "n,level\r\n9,9\r\n");
    assert_eq!(s.run(&o, &job(Mode::Delete)), Outcome::default());
    // Nothing else is left, such as the temporary file.
    assert_eq!(std::fs::read_dir(s.dir()).unwrap().count(), 0);
    // Appending makes the file; the other errors.
    write(&s, &o, Mode::Append, &[(1, 1.0)]);
    assert_eq!(d.text("log.csv"), "n,level\r\n1,1\r\n");
    assert_eq!(s.run(&o, &Job { mode: None, ..job(Mode::Read) }).status, STATUS_BAD_MODE);
    for (row, rows) in [(-1, 0), (0, -1), (0, 4)] {
        assert_eq!(s.run(&o, &Job { row, rows, ..job(Mode::Read) }).status, STATUS_BAD_ROWS);
    }
}

#[test]
fn every_type_comes_back() {
    use ColType::*;
    let list = [
        ("b", Bool, "1"),
        ("i8", I8, "-128"),
        ("i16", I16, "-32768"),
        ("i32", I32, "-2147483648"),
        ("i64", I64, "-9223372036854775808"),
        ("u8", U8, "255"),
        ("u16", U16, "65535"),
        ("u32", U32, "4294967295"),
        ("u64", U64, "18446744073709551615"),
        ("f32", F32, "0.1"),
        ("f64", F64, "-1.5e-30"),
        ("d", Date, "2028-02-29"),
        ("t", Tod, "23:59:58.007"),
        ("s", Text(8), "\"a,\"\"é\""),
    ];
    for (sep, comma) in [(b',', false), (b';', true), (b'\t', true)] {
        let mut o = object(&list.map(|(n, t, _)| (n, t)), 1);
        (o.separator, o.decimal_comma) = (sep, comma);
        let mut row = list.map(|l| l.2.to_string());
        if comma {
            row[9] = "0,1".into();
            row[10] = "-1,5e-30".into();
        }
        if sep != b',' {
            row[13] = "\"a,\"\"é\"".into();
        }
        let text = format!("{}{}\r\n", header(&o), row.join(&(sep as char).to_string()));
        let r = parse_records(&o, &job(Mode::Read), text.as_bytes());
        assert_eq!((r.status, r.rows), (0, 1), "{text}");
        let mut out = header(&o);
        write_records(&o, &Job { data: r.data, ..job(Mode::Append) }, &mut out);
        assert_eq!(out, text);
    }
}

#[test]
fn values_that_do_not_fit_are_refused_whole() {
    use ColType::*;
    let bad = [
        (Bool, "2"), (I8, "128"), (U8, "-1"), (I16, "1.0"), (I16, ""), (I32, "x"), (U64, "18446744073709551616"),
        (F32, "1e40"), (F32, "1,5"), (F64, ""), (Date, "2027-02-29"), (Date, "1989-12-31"), (Tod, "24:00:00"), (Text(2), "abc"), (Text(9), "€"),
    ];
    for (ty, v) in bad {
        let o = CsvObject { separator: b';', ..object(&[("v", ty), ("w", Bool)], 5) };
        // A good first record isn't handed over either.
        let good = match ty { Date => "2027-01-01", Tod => "10:00", _ => "1" };
        let r = parse_records(&o, &job(Mode::Read), format!("v;w\n{good};1\n{v};1\n").as_bytes());
        assert_eq!(r, Outcome { error_row: 2, ..Outcome::error(STATUS_BAD_VALUE) }, "{ty:?} {v:?}");
    }
    // A row with a value missing.
    assert_eq!(parse_records(&pair(), &job(Mode::Read), b"n,level\n1\n").status, STATUS_BAD_VALUE);
    // But not a record that isn't asked for.
    assert_eq!(parse_records(&pair(), &Job { row: 2, ..job(Mode::Read) }, b"n,level\nx,y\n1,2\n").rows, 1);
}

#[test]
fn files_of_other_programs() {
    let o = pair();
    let want = records(&[(5, 2.5)]);
    // A byte order mark, other line ends, columns in another order and more of them,
    // quotes, spaces, empty lines, no end of line.
    for f in [&b"\xEF\xBB\xBFn,level\n5,2.5\n"[..], b"\r\nLevel,who,N\r\r\"2.5\",\"a\r\nb\", 5", b"n,level,x\xE9\r\n\r\n5,2.5,\xE9\r\n"] {
        let r = parse_records(&o, &job(Mode::Read), f);
        assert_eq!((r.status, r.file_rows, r.data), (0, 1, want.clone()));
    }
    for f in ["", "n\n5\n", "5,2.5\n"] {
        assert_eq!(parse_records(&o, &job(Mode::Read), f.as_bytes()).status, STATUS_COLUMNS_DIFFER, "{f}");
    }
    // Without a header the columns go by place.
    let bare = CsvObject { header: false, ..o.clone() };
    assert_eq!(parse_records(&bare, &job(Mode::Read), b"5,2.5").data, want);
    assert_eq!(parse_records(&bare, &job(Mode::Read), b"").file_rows, 0);
}

#[test]
fn append_checks_the_columns_and_the_last_line() {
    let d = Dir::new("append");
    let (s, o) = (d.store(), pair());
    d.put("log.csv", "n,level\n1,1");
    assert_eq!(write(&s, &o, Mode::Append, &[(2, 2.0)]).status, 0);
    assert_eq!(d.text("log.csv"), "n,level\n1,1\r\n2,2\r\n");
    d.put("log.csv", "level,n\n1,1\n");
    assert_eq!(write(&s, &o, Mode::Append, &[(2, 2.0)]).status, STATUS_COLUMNS_DIFFER);
    assert_eq!(d.text("log.csv"), "level,n\n1,1\n");
    d.put("log.csv", "");
    write(&s, &o, Mode::Append, &[(2, 2.0)]);
    assert_eq!(d.text("log.csv"), "n,level\r\n2,2\r\n");
}

#[test]
fn timestamps_are_local() {
    let d = Dir::new("stamp");
    let s = d.store();
    // Montreal: UTC-5, and summer time.
    let mut o = CsvObject { timestamp: true, utc_offset_min: -300, dst: 2, ..pair() };
    write(&s, &o, Mode::Append, &[(1, 0.5)]);
    assert_eq!(d.text("log.csv"), "Timestamp,n,level\r\n2026-07-04 01:06:07.089,1,0.5\r\n");
    assert_eq!(s.run(&o, &job(Mode::Read)).data, records(&[(1, 0.5)]));
    // Without the time the column is empty.
    s.run(&o, &Job { time: None, data: records(&[(2, 1.0)]), ..job(Mode::Append) });
    assert!(d.text("log.csv").ends_with("\r\n,2,1\r\n"));
    o.header = false;
    d.put("log.csv", "x,1,0.5\n");
    assert_eq!(s.run(&o, &job(Mode::Read)).data, records(&[(1, 0.5)]));
}

#[test]
fn file_names() {
    use NamePart::*;
    let name = |parts: &[NamePart], j: &Job| file_name(&CsvObject { name: parts.to_vec(), utc_offset_min: 60, ..pair() }, j);
    let j = job(Mode::Read);
    let t = |s: &str| Text(s.into());
    assert_eq!(name(&[t("a_"), No(3), t("-"), Date, t("_"), Time], &j).unwrap(), "a_007-2026-07-04_060607.csv");
    assert_eq!(name(&[t("My Log.CSV")], &j).unwrap(), "My Log.CSV");
    assert_eq!(name(&[No(0)], &Job { file_no: -1, ..j.clone() }), Err(STATUS_BAD_NAME));
    assert_eq!(name(&[Date], &Job { time: None, ..j.clone() }), Err(STATUS_NO_CLOCK));
    let given = |s: &[u8]| name(&[Name], &Job { name_chars: s.to_vec(), ..j.clone() });
    assert_eq!(given(b"batch 12\0/../x").unwrap(), "batch 12.csv");
    assert_eq!(given(b"recipe.csv   ").unwrap(), "recipe.csv");
    let long = [b'a'; 61];
    for bad in [
        &b""[..], b"\0", b"  ", b"..", b"../x", b"..\\x", b"/etc/passwd", b"a/b", b"a\\b", b"C:x", b"x:y", b".hidden", b".log.csv.tmp", b"-x", b"a..b", b"a\nb",
        b"\xE9", b"*", b"~x", b"CON", b"con.txt", b"nul", b"COM1", b"lpt9.csv", &long,
    ] {
        assert_eq!(given(bad), Err(STATUS_BAD_NAME), "{:?}", String::from_utf8_lossy(bad));
    }
}

#[cfg(unix)]
#[test]
fn links_lead_nowhere() {
    use std::os::unix::fs::symlink;
    let d = Dir::new("links");
    let (s, o) = (d.store(), pair());
    let outside = d.0.join("outside.csv");
    std::fs::write(&outside, "n,level\n1,1\n").unwrap();
    std::fs::create_dir_all(s.dir()).unwrap();
    let all = |want: u32| {
        for m in [Mode::Create, Mode::Append, Mode::Overwrite, Mode::Read, Mode::Delete] {
            assert_eq!(write(&s, &o, m, &[(2, 2.0)]).status, want, "{m:?}");
        }
    };
    symlink(&outside, s.dir().join("log.csv")).unwrap();
    all(STATUS_NOT_A_FILE);
    // Nor when the link appears after the check.
    assert!(open(OpenOptions::new().append(true), &s.dir().join("log.csv")).is_err());
    // A link to nothing isn't made into a file elsewhere.
    std::fs::remove_file(s.dir().join("log.csv")).unwrap();
    symlink(d.0.join("new.csv"), s.dir().join("log.csv")).unwrap();
    all(STATUS_NOT_A_FILE);
    assert!(!d.0.join("new.csv").exists());
    // A folder of that name.
    std::fs::remove_file(s.dir().join("log.csv")).unwrap();
    std::fs::create_dir(s.dir().join("log.csv")).unwrap();
    all(STATUS_NOT_A_FILE);
    // A link where the temporary file of Overwrite goes is only replaced.
    std::fs::remove_dir(s.dir().join("log.csv")).unwrap();
    symlink(&outside, s.dir().join(".log.csv.tmp")).unwrap();
    assert_eq!(write(&s, &o, Mode::Overwrite, &[(2, 2.0)]).status, 0);
    // The folder itself as a link.
    std::fs::remove_dir_all(s.dir()).unwrap();
    std::fs::create_dir(d.0.join("elsewhere")).unwrap();
    symlink(d.0.join("elsewhere"), s.dir()).unwrap();
    all(STATUS_NOT_A_FILE);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "n,level\n1,1\n");
}

#[test]
fn limits() {
    let d = Dir::new("limits");
    let o = pair();
    let s = Store { max_file: 20, max_total: 45, ..d.store() };
    // The header has 9 bytes, a row 5.
    write(&s, &o, Mode::Append, &[(1, 1.0), (2, 2.0)]);
    let before = d.text("log.csv");
    assert_eq!(write(&s, &o, Mode::Append, &[(3, 3.0)]).status, STATUS_FILE_TOO_BIG);
    assert_eq!(d.text("log.csv"), before);
    assert_eq!(write(&s, &o, Mode::Overwrite, &[(3, 3.0); 3]).status, STATUS_FILE_TOO_BIG);
    assert_eq!(d.text("log.csv"), before);
    d.put("big.csv", [b'x'; 21]);
    let big = CsvObject { name: vec![NamePart::Text("big".into())], ..o.clone() };
    assert_eq!(s.run(&big, &job(Mode::Read)).status, STATUS_FILE_TOO_BIG);
    let other = CsvObject { name: vec![NamePart::Text("other".into())], ..o.clone() };
    assert_eq!(s.run(&other, &job(Mode::Create)).status, STATUS_FOLDER_FULL);
    assert_eq!(write(&s, &other, Mode::Append, &[(1, 1.0)]).status, STATUS_FOLDER_FULL);
    assert_eq!(write(&s, &other, Mode::Overwrite, &[(1, 1.0)]).status, STATUS_FOLDER_FULL);
    // Deleting always works, and makes room.
    assert_eq!(s.run(&big, &job(Mode::Delete)).status, 0);
    assert_eq!(s.run(&other, &job(Mode::Create)).status, 0);
    #[cfg(unix)]
    {
        let s = Store { min_free: u64::MAX / 2, ..d.store() };
        assert_eq!(write(&s, &o, Mode::Append, &[(1, 1.0)]).status, STATUS_DISK_FULL);
        assert_eq!(d.text("log.csv"), before);
    }
}

#[test]
fn a_whole_file_is_quick_to_read() {
    let o = object(&[("a", ColType::I32), ("b", ColType::F32), ("c", ColType::F32), ("d", ColType::Bool)], 100);
    let mut f = header(&o);
    while f.len() < MAX_FILE as usize - 100 {
        f.push_str("123456,1234.567,0.001,1\r\n");
    }
    let t = std::time::Instant::now();
    let r = parse_records(&o, &Job { row: 1000, ..job(Mode::Read) }, f.as_bytes());
    assert_eq!((r.status, r.rows), (0, 100));
    println!("{} rows in {:?}", r.file_rows, t.elapsed());
}
