//! Over pseudo-terminals: a serial line without the hardware.

use super::*;
use plc_vm::layout::{DB_START, M_START, Q_START};
use plc_vm::modbus::{Job, JobKind, ModbusServer};
use plc_vm::rtu::RtuJob;
use serialport::{SerialPort, TTYPort};
use std::sync::Mutex;

#[derive(Clone)]
struct TestPlc(Arc<Mutex<(Vec<u8>, bool)>>);

impl Plc for TestPlc {
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut [u8], bool) -> R + Send + 'static) -> Option<R> {
        let mut g = self.0.lock().ok()?;
        let (mem, running) = &mut *g;
        Some(f(mem, *running))
    }
}

const AT: u32 = M_START + 512;

impl TestPlc {
    fn new() -> TestPlc {
        TestPlc(Arc::new(Mutex::new((vec![0u8; (DB_START + 64) as usize], true))))
    }

    fn put(&self, at: u32, b: &[u8]) {
        self.0.lock().unwrap().0[at as usize..at as usize + b.len()].copy_from_slice(b);
    }

    fn get(&self, at: u32, n: usize) -> Vec<u8> {
        self.0.lock().unwrap().0[at as usize..at as usize + n].to_vec()
    }

    fn i32(&self, at: u32) -> i32 {
        i32::from_le_bytes(self.get(at, 4).try_into().unwrap())
    }

    /// The status of the master's last round, and its failed job.
    fn outcome(&self) -> (u32, i32) {
        (self.i32(AT + 52) as u32, self.i32(AT + 72) & 0xFFFF)
    }
}

/// Two ends joined by a thread: what goes in at one comes out at the other, except when
/// `change` says otherwise. A pseudo-terminal has only one end to open by name.
struct Cable {
    a: String,
    b: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Cable {
    fn new(mut change: impl FnMut(&mut Vec<u8>) + Send + 'static) -> Cable {
        let end = || {
            let (mut m, s) = TTYPort::pair().unwrap();
            m.set_timeout(Duration::from_millis(1)).unwrap();
            let name = s.name().unwrap();
            // The object opens this end itself, for itself alone.
            drop(s);
            (m, name)
        };
        let ((mut ma, a), (mut mb, b)) = (end(), end());
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            while !st.load(Ordering::Relaxed) {
                // Reading fails at once while nobody has the other end open.
                std::thread::sleep(Duration::from_micros(200));
                if let Ok(n) = ma.read(&mut buf) {
                    let _ = mb.write_all(&buf[..n]);
                }
                if let Ok(n) = mb.read(&mut buf) {
                    let mut v = buf[..n].to_vec();
                    change(&mut v);
                    let _ = ma.write_all(&v);
                }
            }
        });
        Cable { a, b, stop, thread: Some(thread) }
    }
}

impl Drop for Cable {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(8);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn log() -> (Log, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let l = lines.clone();
    (Arc::new(move |m: &str| l.lock().unwrap().push(m.to_string())), lines)
}

fn job(unit: u8, kind: JobKind, remote: u16, count: u16, local: u32) -> RtuJob {
    RtuJob { unit, job: Job { kind, remote, count, local: 8 * local, spans: vec![] } }
}

/// A PLC with a slave (unit 7) that serves 16 bytes of its DB, at 115200 8E1.
fn slave(port: &str) -> (TestPlc, Worker) {
    let plc = TestPlc::new();
    plc.put(AT, &[1]);
    plc.put(AT + 16, &7i16.to_le_bytes());
    plc.put(AT + 48, &115_200i32.to_le_bytes());
    plc.put(AT + 52, &[2, 0, 1, 0]);
    let server = ModbusServer { addr: 8 * AT, port: 0, hold: (DB_START, 16), high_first: true, spans: vec![(2, 2)] };
    let w = Worker::slave(RtuSlave { server, port: port.into() }, plc.clone(), log().0);
    (plc, w)
}

fn master(port: &str, jobs: Vec<RtuJob>, interval: i32) -> (TestPlc, Worker, Arc<Mutex<Vec<String>>>) {
    let plc = TestPlc::new();
    plc.put(AT, &[1]);
    plc.put(AT + 24, &interval.to_le_bytes());
    plc.put(AT + 28, &200i32.to_le_bytes());
    plc.put(AT + 64, &115_200i32.to_le_bytes());
    plc.put(AT + 68, &[2, 0, 1, 0]);
    let (l, lines) = log();
    let w = Worker::master(RtuMaster { addr: 8 * AT, port: port.into(), high_first: true, jobs }, plc.clone(), l);
    (plc, w, lines)
}

#[test]
fn master_and_slave_over_a_line() {
    let cable = Cable::new(|_| {});
    let (srv, slave) = slave(&cable.b);
    srv.put(DB_START, &1234u16.to_le_bytes());
    srv.put(DB_START + 4, &2.5f32.to_le_bytes());
    let mut read = job(7, JobKind::ReadHoldingRegisters, 0, 4, DB_START + 16);
    read.job.spans = vec![(2, 2)];
    let jobs = vec![
        read,
        // Nobody has unit 9: the jobs after it must run all the same.
        job(9, JobKind::ReadHoldingRegisters, 0, 1, DB_START + 32),
        job(9, JobKind::ReadHoldingRegisters, 1, 1, DB_START + 34),
        job(7, JobKind::WriteCoils, 4, 4, M_START + 8),
        // To all slaves: register 7.
        job(0, JobKind::WriteHoldingRegisters, 7, 1, DB_START + 40),
    ];
    let (cl, worker, lines) = master(&cable.a, jobs, 20);
    cl.put(M_START + 8, &[0b1011]);
    cl.put(DB_START + 40, &[0x34, 0x12]);
    wait_for("the registers", || cl.get(DB_START + 16, 8) == [0xD2, 0x04, 0, 0, 0, 0, 0x20, 0x40]);
    wait_for("the coils", || srv.get(Q_START, 1) == [0b1011_0000]);
    wait_for("the broadcast", || srv.get(DB_START + 14, 2) == [0x34, 0x12]);
    wait_for("the failed job", || cl.outcome() == (mb::STATUS_TIMEOUT, 2));
    assert_eq!(cl.get(AT + 35, 1), [1], "port open");
    // STOP in the slave refuses writes (exception 6), but the first failure is shown.
    srv.0.lock().unwrap().1 = false;
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(cl.outcome(), (mb::STATUS_TIMEOUT, 2));
    // The master in STOP lets go of the port.
    cl.0.lock().unwrap().1 = false;
    wait_for("the port closed", || cl.get(AT + 35, 1) == [0]);
    drop(worker);
    assert!(lines.lock().unwrap().iter().any(|l| l.contains("8E1")), "{:?}", lines.lock().unwrap());
    assert_eq!(srv.i32(AT + 24), 0, "no bad frames at the slave");
    drop(slave);
    assert_eq!(srv.get(AT + 22, 1), [0], "not active");
}

#[test]
fn a_disturbed_line() {
    // Every answer is changed on its way for the first ones, then only has a stray byte before it.
    let bad = Arc::new(AtomicBool::new(true));
    let b = bad.clone();
    let cable = Cable::new(move |v| if b.load(Ordering::Relaxed) { v[2] ^= 0x40 } else { v.insert(0, 0) });
    let (srv, _slave) = slave(&cable.b);
    srv.put(DB_START, &77u16.to_le_bytes());
    let (cl, _w, _) = master(&cable.a, vec![job(7, JobKind::ReadHoldingRegisters, 0, 1, DB_START + 16)], 20);
    wait_for("a bad checksum", || cl.outcome() == (rtu::STATUS_CHECKSUM, 1));
    assert_eq!(cl.get(DB_START + 16, 2), [0, 0], "a damaged answer changes nothing");
    bad.store(false, Ordering::Relaxed);
    wait_for("the value", || cl.outcome() == (0, 0) && cl.get(DB_START + 16, 2) == [77, 0]);
}

#[test]
fn a_port_that_is_not_there() {
    let (cl, _w, lines) = master("/dev/no-such-port", vec![job(1, JobKind::ReadCoils, 0, 1, M_START)], 20);
    wait_for("the status", || cl.outcome() == (rtu::STATUS_PORT, 0));
    assert_eq!(cl.get(AT + 35, 1), [0]);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(lines.lock().unwrap().len(), 1, "said once: {:?}", lines.lock().unwrap());
}
