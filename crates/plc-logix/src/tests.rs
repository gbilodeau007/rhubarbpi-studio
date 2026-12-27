use super::*;
use plc_vm::layout::{DB_START, M_START};
use plc_vm::logix::{push_index, push_name, Job, TagType};
use sim::{Tag, Tags};
use std::net::TcpListener;
use std::sync::Mutex;

#[path = "sim.rs"]
mod sim;

/// PLC memory shared by the threads; the bool is RUN.
#[derive(Clone)]
struct TestPlc(Arc<Mutex<(Vec<u8>, bool)>>);

impl Plc for TestPlc {
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut [u8], bool) -> R + Send + 'static) -> Option<R> {
        let mut g = self.0.lock().ok()?;
        let (mem, running) = &mut *g;
        Some(f(mem, *running))
    }
}

const AT: u32 = M_START + 600;

impl TestPlc {
    fn new(port: u16, slot: i16) -> TestPlc {
        let p = TestPlc(Arc::new(Mutex::new((vec![0; DB_START as usize + 1024], true))));
        p.put(AT, &[1]);
        p.put(AT + 68, &(port as i32).to_le_bytes());
        p.put(AT + 22, &slot.to_le_bytes());
        p.put(AT + 24, &10i32.to_le_bytes());
        p.put(AT + 28, &500i32.to_le_bytes());
        p
    }
    fn put(&self, at: u32, b: &[u8]) {
        self.0.lock().unwrap().0[at as usize..at as usize + b.len()].copy_from_slice(b);
    }
    fn get(&self, at: u32, n: usize) -> Vec<u8> {
        self.0.lock().unwrap().0[at as usize..at as usize + n].to_vec()
    }
    /// The status the block will show (internal field of plc_vm::modbus).
    fn status(&self) -> u32 {
        u32::from_le_bytes(self.get(AT + 52, 4).try_into().unwrap())
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn controller(slot: u8) -> (u16, Tags, Arc<Mutex<Vec<TcpStream>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let (tags, streams) = (Tags::default(), Arc::new(Mutex::new(Vec::new())));
    let (t, s) = (tags.clone(), streams.clone());
    std::thread::spawn(move || sim::serve(l, slot, t, s));
    (port, tags, streams)
}

fn job(write: bool, ty: TagType, path: &[Result<&str, u32>], first_bit: Option<u32>, count: u16, local: u32) -> Job {
    let mut p = Vec::new();
    for s in path {
        match s {
            Ok(n) => push_name(&mut p, n),
            Err(i) => push_index(&mut p, *i),
        }
    }
    Job { write, ty, tag: path[0].unwrap().into(), path: p, first_bit, count, local }
}

fn start(plc: &TestPlc, jobs: Vec<Job>) -> (Client, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let l = lines.clone();
    let c = LogixClient { addr: 8 * AT, host: "localhost".into(), jobs };
    (Client::start(c, plc.clone(), Arc::new(move |m: &str| l.lock().unwrap().push(m.to_string()))), lines)
}

#[test]
fn reads_and_writes_every_type() {
    let (port, tags, _) = controller(3);
    let db = DB_START;
    {
        let mut t = tags.lock().unwrap();
        let mut speed = Tag::new(0xCA, 4, 1);
        speed.data = 12.5f32.to_le_bytes().to_vec();
        t.insert("speed".into(), speed);
        let mut table = Tag::new(0xC4, 4, 400);
        table.data[4 * 300..4 * 300 + 8].copy_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0]);
        t.insert("program:main.table".into(), table);
        t.insert("line[2].count".into(), Tag { data: vec![0x34, 0x12], ..Tag::new(0xC3, 2, 1) });
        t.insert("text".into(), Tag { data: b"AB".to_vec(), ..Tag::new(0xC2, 1, 2) });
        t.insert("run".into(), Tag { data: vec![0xFF], ..Tag::new(0xC1, 1, 1) });
        t.insert("bits".into(), Tag { data: vec![0, 0, 0, 0x80, 1, 0, 0, 0], ..Tag::new(0xD3, 4, 2) });
        t.insert("out".into(), Tag { data: vec![0xFF; 16], ..Tag::new(0xD3, 4, 4) });
        t.insert("setpoints".into(), Tag::new(0xC4, 4, 100));
        t.insert("go".into(), Tag::new(0xC1, 1, 1));
    }
    let plc = TestPlc::new(port, 3);
    let setpoints: Vec<u8> = (0..400u32).map(|i| i as u8).collect();
    plc.put(db + 512, &setpoints);
    plc.put(M_START, &[1]);
    let (client, lines) = start(
        &plc,
        vec![
            job(false, TagType::Real, &[Ok("Speed")], None, 1, 8 * db),
            job(false, TagType::Dint, &[Ok("Program:Main"), Ok("Table"), Err(300)], None, 2, 8 * (db + 4)),
            job(false, TagType::Int, &[Ok("Line"), Err(2), Ok("Count")], None, 1, 8 * (db + 12)),
            job(false, TagType::Sint, &[Ok("Text")], None, 2, 8 * (db + 14)),
            job(false, TagType::Bool, &[Ok("Run")], None, 1, 8 * (M_START + 4) + 6),
            job(false, TagType::Bool, &[Ok("Bits")], Some(30), 4, 8 * (db + 16)),
            job(true, TagType::Dint, &[Ok("Setpoints")], None, 100, 8 * (db + 512)),
            job(true, TagType::Bool, &[Ok("Go")], None, 1, 8 * M_START),
            job(true, TagType::Bool, &[Ok("Out")], Some(31), 66, 8 * (M_START + 100)),
        ],
    );
    wait_for("a good round", || plc.get(AT + 44, 1)[0] > 1);
    assert_eq!((plc.status(), plc.get(AT + 35, 1)), (0, vec![1]), "{:?}", lines.lock().unwrap());
    let want = [&12.5f32.to_le_bytes()[..], &[1, 0, 0, 0, 2, 0, 0, 0, 0x34, 0x12, b'A', b'B', 0, 1, 1, 0]].concat();
    assert_eq!(plc.get(db, 20), want);
    assert_eq!(plc.get(M_START + 4, 1), [0b0100_0000]);
    let t = tags.lock().unwrap().clone();
    assert_eq!(t["setpoints"].data, setpoints);
    assert_eq!(t["go"].data, [0xFF]);
    // Bits 31 to 96 cleared, the others left as they were.
    assert_eq!(t["out"].data, [0xFF, 0xFF, 0xFF, 0x7F, 0, 0, 0, 0, 0, 0, 0, 0, 0xFE, 0xFF, 0xFF, 0xFF]);
    drop(client);
    assert_eq!(plc.get(AT + 35, 1), [0]);
}

#[test]
fn failures_are_told_apart() {
    let (port, tags, streams) = controller(0);
    tags.lock().unwrap().insert("a".into(), Tag::new(0xC4, 4, 1));
    let read = |ty, tag| vec![job(false, ty, &[Ok(tag)], None, 1, 8 * DB_START)];
    for (slot, jobs, status, text) in [
        (0, read(TagType::Dint, "Nope"), 5, "job 1 (Nope): tag not found"),
        (0, read(TagType::Real, "a"), lx::STATUS_WRONG_TYPE, "another data type"),
        (4, read(TagType::Dint, "a"), 0x0312_0001, "check Slot"),
        (0, vec![job(true, TagType::Dint, &[Ok("a")], None, 2, 8 * DB_START)], 0x2105_00FF, "past the end"),
    ] {
        let plc = TestPlc::new(port, slot);
        let (_client, lines) = start(&plc, jobs);
        wait_for(text, || plc.status() == status);
        // The session stays, and the message comes once although every round fails.
        wait_for("more rounds", || plc.get(AT + 48, 1)[0] > 3);
        let l = lines.lock().unwrap();
        assert_eq!(l.iter().filter(|m| m.contains(text)).count(), 1, "{l:?}");
        assert_eq!(l.len(), 2, "{l:?}");
    }
    // Without a route, and after a lost connection.
    let plc = TestPlc::new(port, -1);
    let (_client, _) = start(&plc, read(TagType::Dint, "a"));
    let rounds = || plc.get(AT + 44, 1)[0];
    wait_for("a round", || rounds() > 0);
    streams.lock().unwrap().iter().for_each(|s| drop(s.shutdown(std::net::Shutdown::Both)));
    wait_for("the loss", || plc.status() == lx::STATUS_CLOSED && plc.get(AT + 35, 1) == [0]);
    let n = rounds();
    wait_for("the reconnection", || rounds() != n && plc.status() == 0);
}

#[test]
fn a_silent_controller_times_out() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let plc = TestPlc::new(l.local_addr().unwrap().port(), 0);
    let (client, _) = start(&plc, vec![job(false, TagType::Dint, &[Ok("a")], None, 1, 8 * DB_START)]);
    wait_for("the timeout", || plc.status() == lx::STATUS_TIMEOUT);
    let t = Instant::now();
    drop(client);
    assert!(t.elapsed() < Duration::from_millis(400), "stops without waiting out the timeout");
    assert_eq!(Connection::open("no-such-host.invalid", 44818, Duration::from_secs(1), Default::default()).err(), Some(lx::STATUS_HOST_NOT_FOUND));
}

/// Against a controller that isn't ours: copies its `*_In` tags to its `*_Out` tags, and
/// provokes errors. Needs LOGIX_ADDR=host:port, a controller in slot 2 and these tags, as
/// made by the cpppo simulator (Python):
/// `python -m cpppo.server.enip -a 127.0.0.1:44900 --route-path '"1/2"' Real_In=REAL
/// Real_Out=REAL Dint_In=DINT[400] Dint_Out=DINT[400] Int_In=INT[20] Int_Out=INT[20]
/// Sint_In=SINT[9] Sint_Out=SINT[9] Bool_In=BOOL Bool_Out=BOOL Motor.Speed=INT`
/// It has no BOOL arrays and no Read Modify Write, so those aren't checked here.
#[test]
#[ignore = "needs LOGIX_ADDR, a foreign controller with the tags above"]
fn foreign_controller() {
    let addr = std::env::var("LOGIX_ADDR").expect("LOGIX_ADDR=host:port");
    let port = addr.rsplit(':').next().unwrap().parse().unwrap();
    let db = DB_START;
    let mut jobs = Vec::new();
    let kinds = [
        (TagType::Real, "Real", None, 1, 0),
        (TagType::Dint, "Dint", Some(300), 100, 8),
        (TagType::Int, "Int", Some(3), 5, 408),
        (TagType::Sint, "Sint", Some(0), 9, 420),
        (TagType::Bool, "Bool", None, 1, 430),
    ];
    for write in [false, true] {
        for (ty, name, index, n, at) in kinds {
            let tag = format!("{name}_{}", if write { "Out" } else { "In" });
            let mut path = vec![Ok(tag.as_str())];
            path.extend(index.map(Err));
            jobs.push(job(write, ty, &path, None, n, 8 * (db + at)));
        }
    }
    jobs.push(job(false, TagType::Int, &[Ok("Motor"), Ok("Speed")], None, 1, 8 * (db + 600)));
    let plc = TestPlc::new(port, 2);
    let (client, lines) = start(&plc, jobs);
    wait_for("a good round", || plc.get(AT + 44, 1)[0] > 1 || plc.status() != 0);
    println!("{:?}", lines.lock().unwrap());
    assert_eq!(plc.status(), 0);
    println!("Motor.Speed = {:?}", plc.get(db + 600, 2));
    drop(client);
    for (what, slot, j) in [
        ("missing tag", 2, job(false, TagType::Dint, &[Ok("Nope")], None, 1, 8 * db)),
        ("wrong type, read", 2, job(false, TagType::Dint, &[Ok("Real_In")], None, 1, 8 * db)),
        ("wrong type, write", 2, job(true, TagType::Dint, &[Ok("Int_Out")], None, 1, 8 * db)),
        ("past the end", 2, job(false, TagType::Int, &[Ok("Int_In"), Err(19)], None, 5, 8 * db)),
        ("wrong slot", 5, job(false, TagType::Int, &[Ok("Int_In")], None, 1, 8 * db)),
    ] {
        let plc = TestPlc::new(port, slot);
        let (_client, lines) = start(&plc, vec![j]);
        wait_for(what, || plc.get(AT + 44, 8) != [0; 8]);
        println!("{what}: status {:08X} {:?}", plc.status(), lines.lock().unwrap());
    }
}
