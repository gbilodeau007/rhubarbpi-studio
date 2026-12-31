//! Modbus TCP for RhubarbPi Studio: the network side of the TPO_ModbusServer and
//! TPO_ModbusClient technology objects, used by the Raspberry Pi runtime and the
//! IDE's simulator.
//!
//! What a request means for the PLC is decided in `plc_vm::modbus`; this crate
//! only carries the requests: a [`Server`] takes connections and has each request
//! answered from the PLC memory, a [`Client`] connects to another device and runs
//! its object's jobs every round. Both reach the PLC through [`Plc`], which runs a
//! closure between two cycles. Plain threads and blocking sockets: no async runtime.

pub mod rtu;

use plc_vm::modbus::{self as mb, ModbusClient, ModbusServer, Plan};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Access to the PLC memory.
pub trait Plc: Clone + Send + 'static {
    /// Runs `f` with the PLC memory between two cycles, and whether the PLC is in
    /// RUN. None: the program is gone (replaced or deleted), or the PLC didn't
    /// answer in time.
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut [u8], bool) -> R + Send + 'static) -> Option<R>;
}

/// Where a client reports what happens to its connection.
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// Most connections a server takes at a time.
pub const MAX_CONNECTIONS: usize = 16;
/// How long a server keeps a connection that sends nothing.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// How often blocked threads look whether they should stop.
const TICK: Duration = Duration::from_millis(200);

// ---- Framing (MBAP header) ------------------------------------------------------

/// Reads exactly `buf.len()` bytes, waiting out read timeouts until `deadline` or
/// until `stop` is set. Ok(false): the stream ended before any byte.
fn read_full(s: &mut TcpStream, buf: &mut [u8], stop: &AtomicBool, deadline: Instant) -> std::io::Result<bool> {
    let mut got = 0;
    while got < buf.len() {
        if stop.load(Ordering::Relaxed) {
            return Err(ErrorKind::Interrupted.into());
        }
        match s.read(&mut buf[got..]) {
            Ok(0) if got == 0 => return Ok(false),
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if Instant::now() >= deadline {
                    return Err(ErrorKind::TimedOut.into());
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// A frame: MBAP header (transaction, protocol 0, length, unit) and the PDU.
fn frame(transaction: u16, unit: u8, pdu: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(7 + pdu.len());
    f.extend_from_slice(&transaction.to_be_bytes());
    f.extend_from_slice(&[0, 0]);
    f.extend_from_slice(&(pdu.len() as u16 + 1).to_be_bytes());
    f.push(unit);
    f.extend_from_slice(pdu);
    f
}

/// Reads one frame: (transaction, unit, PDU). Ok(None): the peer closed the connection.
fn read_frame(s: &mut TcpStream, stop: &AtomicBool, deadline: Instant) -> std::io::Result<Option<(u16, u8, Vec<u8>)>> {
    let mut h = [0u8; 7];
    if !read_full(s, &mut h, stop, deadline)? {
        return Ok(None);
    }
    let len = u16::from_be_bytes([h[4], h[5]]) as usize;
    if h[2..4] != [0, 0] || !(2..=254).contains(&len) {
        return Err(std::io::Error::new(ErrorKind::InvalidData, "not a Modbus TCP frame"));
    }
    let mut pdu = vec![0u8; len - 1];
    read_full(s, &mut pdu, stop, deadline + Duration::from_secs(5))?;
    Ok(Some((u16::from_be_bytes([h[0], h[1]]), h[6], pdu)))
}

// ---- Server ---------------------------------------------------------------------

/// A Modbus TCP server answering from the PLC memory. Dropping it stops it.
pub struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Listens on `host:port` (port 0: any free one) and answers requests with
    /// `plc_vm::modbus::serve`.
    pub fn start<P: Plc>(host: &str, port: u16, cfg: ModbusServer, plc: P) -> Result<Server, String> {
        let listener = TcpListener::bind((host, port)).map_err(|e| format!("cannot listen on port {port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        let stop = Arc::new(AtomicBool::new(false));
        let cfg = Arc::new(cfg);
        let st = stop.clone();
        let thread = std::thread::Builder::new()
            .name("modbus-server".into())
            .spawn(move || {
                let open = Arc::new(AtomicUsize::new(0));
                while !st.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) if open.load(Ordering::Relaxed) < MAX_CONNECTIONS => {
                            let (cfg, plc, st, open) = (cfg.clone(), plc.clone(), st.clone(), open.clone());
                            open.fetch_add(1, Ordering::Relaxed);
                            let _ = std::thread::Builder::new().name("modbus-conn".into()).spawn(move || {
                                serve_connection(stream, &cfg, &plc, &st);
                                open.fetch_sub(1, Ordering::Relaxed);
                            });
                        }
                        Ok((stream, _)) => drop(stream), // Too many: refused.
                        Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
                        Err(_) => std::thread::sleep(TICK),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Server { port, stop, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn serve_connection<P: Plc>(mut s: TcpStream, cfg: &Arc<ModbusServer>, plc: &P, stop: &AtomicBool) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_nodelay(true);
    let _ = s.set_read_timeout(Some(TICK));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    while let Ok(Some((transaction, unit, pdu))) = read_frame(&mut s, stop, Instant::now() + IDLE_TIMEOUT) {
        let cfg = cfg.clone();
        let f = pdu.first().copied().unwrap_or(0);
        // No PLC (the program is being replaced): "server device failure".
        let answer = plc.with(move |mem, running| mb::serve(mem, &cfg, running, &pdu)).unwrap_or_else(|| vec![f | 0x80, 4]);
        if s.write_all(&frame(transaction, unit, &answer)).is_err() {
            break;
        }
    }
    let _ = s.shutdown(Shutdown::Both);
}

// ---- Client ---------------------------------------------------------------------

/// A connection to a Modbus TCP server.
pub struct Connection {
    stream: TcpStream,
    transaction: u16,
    /// The address connected to, for messages.
    pub peer: String,
}

impl Connection {
    /// Connects to `host:port`; Err: a client status (STATUS_HOST_NOT_FOUND,
    /// STATUS_CONNECT_FAILED).
    pub fn open(host: &str, port: u16, timeout: Duration) -> Result<Connection, u32> {
        let addrs: Vec<_> = (host, port).to_socket_addrs().map_err(|_| mb::STATUS_HOST_NOT_FOUND)?.collect();
        let addr = addrs.iter().find(|a| a.is_ipv4()).or(addrs.first()).ok_or(mb::STATUS_HOST_NOT_FOUND)?;
        let stream = TcpStream::connect_timeout(addr, timeout).map_err(|_| mb::STATUS_CONNECT_FAILED)?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
        let _ = stream.set_write_timeout(Some(timeout));
        Ok(Connection { stream, transaction: 0, peer: addr.to_string() })
    }

    /// Sends a request PDU and waits for its answer PDU. Err: a client status
    /// (STATUS_TIMEOUT, STATUS_CLOSED, STATUS_BAD_ANSWER); the connection should then
    /// be dropped.
    pub fn transact(&mut self, unit: u8, pdu: &[u8], timeout: Duration) -> Result<Vec<u8>, u32> {
        self.exchange(unit, pdu, timeout).result
    }

    /// Like `transact`, and also gives the frames as they were on the wire.
    pub fn exchange(&mut self, unit: u8, pdu: &[u8], timeout: Duration) -> Exchange {
        self.transaction = self.transaction.wrapping_add(1);
        let t = self.transaction;
        let sent = frame(t, unit, pdu);
        let mut received = Vec::new();
        if self.stream.write_all(&sent).is_err() {
            return Exchange { sent, received, result: Err(mb::STATUS_CLOSED) };
        }
        let deadline = Instant::now() + timeout;
        let never = AtomicBool::new(false);
        let result = loop {
            match read_frame(&mut self.stream, &never, deadline) {
                Ok(Some((got, u, answer))) => {
                    received.push(frame(got, u, &answer));
                    // A late answer to an earlier request: skipped.
                    if got == t {
                        break Ok(answer);
                    }
                }
                Ok(None) => break Err(mb::STATUS_CLOSED),
                Err(e) if e.kind() == ErrorKind::TimedOut => break Err(mb::STATUS_TIMEOUT),
                Err(e) if e.kind() == ErrorKind::InvalidData => break Err(mb::STATUS_BAD_ANSWER),
                Err(_) => break Err(mb::STATUS_CLOSED),
            }
        };
        Exchange { sent, received, result }
    }
}

/// One request and what came back, for logging.
#[derive(Debug, Clone)]
pub struct Exchange {
    /// The request frame (MBAP header and PDU).
    pub sent: Vec<u8>,
    /// Every frame read while waiting, late answers to earlier requests included.
    pub received: Vec<Vec<u8>>,
    /// The answer PDU, or a client status (STATUS_TIMEOUT, ...).
    pub result: Result<Vec<u8>, u32>,
}

/// A Modbus TCP client running its object's jobs. Dropping it stops it.
pub struct Client {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// After a failed connection, the wait before the next try.
const RECONNECT_AFTER: Duration = Duration::from_secs(1);

impl Client {
    /// Starts the client. `log` gets a line when the connection is made, lost or
    /// fails (once per kind of failure).
    pub fn start<P: Plc>(cfg: ModbusClient, plc: P, log: Log) -> Client {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let thread = std::thread::Builder::new().name("modbus-client".into()).spawn(move || run_client(Arc::new(cfg), plc, log, &st)).ok();
        Client { stop, thread }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run_client<P: Plc>(cfg: Arc<ModbusClient>, plc: P, log: Log, stop: &AtomicBool) {
    let mut conn: Option<(u16, Connection)> = None;
    let mut next_round = Instant::now();
    let mut retry_at = Instant::now();
    // The last failure logged, so a server that stays away is reported once.
    let mut logged: u32 = 0;
    let mut shown_connected = false;
    let report = |plc: &P, shown: &mut bool, connected: bool| {
        if connected != *shown {
            *shown = connected;
            let c = cfg.clone();
            let _ = plc.with(move |mem, _| mb::client_connected(mem, &c, connected));
        }
    };
    while !stop.load(Ordering::Relaxed) {
        let due = Instant::now() >= next_round;
        let c = cfg.clone();
        let Some(plan) = plc.with(move |mem, running| mb::client_plan(mem, &c, running, due)) else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let settings = match &plan {
            Plan::Off => {
                if let Some((_, c)) = conn.take() {
                    log(&format!("disconnected from {} (Enable is FALSE or STOP)", c.peer));
                }
                report(&plc, &mut shown_connected, false);
                logged = 0;
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Plan::Wait(s) | Plan::Round(s, _) => *s,
        };
        let timeout = Duration::from_millis(settings.timeout_ms as u64);
        // A changed port: reconnect.
        if conn.as_ref().is_some_and(|(p, _)| *p != settings.port) {
            conn = None;
        }
        let round = matches!(plan, Plan::Round(..));
        let mut failure = None;
        if conn.is_none() && (round || Instant::now() >= retry_at) {
            match Connection::open(&cfg.host, settings.port, timeout.max(Duration::from_millis(500))) {
                Ok(c) => {
                    log(&format!("connected to {}", c.peer));
                    logged = 0;
                    conn = Some((settings.port, c));
                }
                Err(status) => {
                    if logged != status {
                        log(&format!("{}:{}: {}", cfg.host, settings.port, mb::status_text(status)));
                        logged = status;
                    }
                    retry_at = Instant::now() + RECONNECT_AFTER;
                    failure = Some(status);
                }
            }
        }
        report(&plc, &mut shown_connected, conn.is_some());
        let Plan::Round(_, requests) = plan else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        let started = Instant::now();
        next_round = started + Duration::from_millis(settings.interval_ms.max(1) as u64);
        let mut answers = Vec::with_capacity(requests.len());
        match (&mut conn, failure) {
            (_, Some(status)) => answers.push(Err(status)),
            (Some((_, c)), None) => {
                for r in &requests {
                    match c.transact(settings.unit, r, timeout) {
                        Ok(a) => {
                            let exception = a.first().is_some_and(|f| f & 0x80 != 0);
                            answers.push(Ok(a));
                            if exception {
                                break;
                            }
                        }
                        Err(status) => {
                            answers.push(Err(status));
                            break;
                        }
                    }
                }
            }
            (None, None) => answers.push(Err(mb::STATUS_CONNECT_FAILED)),
        }
        if let Some(Err(status)) = answers.last()
            && let Some((_, c)) = conn.take()
        {
            log(&format!("connection to {} dropped: {}", c.peer, mb::status_text(*status)));
            logged = *status;
            retry_at = Instant::now() + RECONNECT_AFTER;
        }
        let connected = conn.is_some();
        shown_connected = connected;
        let c = cfg.clone();
        let _ = plc.with(move |mem, running| mb::client_done(mem, &c, running, &requests, &answers, connected));
        // The next round: Interval after the start of this one.
        let wait = next_round.saturating_duration_since(Instant::now()).min(Duration::from_millis(10));
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    if conn.is_some() {
        let c = cfg.clone();
        let _ = plc.with(move |mem, _| mb::client_connected(mem, &c, false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_vm::layout::{DB_START, M_START, Q_START};
    use plc_vm::modbus::{Job, JobKind};
    use std::sync::Mutex;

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

    const SERVER: u32 = M_START + 512;
    const CLIENT: u32 = M_START + 600;

    fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ok() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn client_and_server_over_tcp() {
        // One PLC serves 8 holding registers from DB_START (a Real at register 2)...
        let srv_plc = TestPlc(Arc::new(Mutex::new((vec![0u8; (DB_START + 64) as usize], true))));
        let cfg = ModbusServer { addr: 8 * SERVER, port: 0, hold: (DB_START, 16), high_first: true, spans: vec![(2, 2)] };
        let server = Server::start("127.0.0.1", 0, cfg, srv_plc.clone()).unwrap();
        srv_plc.with(|mem, _| {
            mem[SERVER as usize] = 1; // Enable
            mem[DB_START as usize..DB_START as usize + 2].copy_from_slice(&1234u16.to_le_bytes());
            mem[(DB_START + 4) as usize..(DB_START + 8) as usize].copy_from_slice(&2.5f32.to_le_bytes());
        });
        // ...the other reads them into its DB and writes 4 coils from %M8.0.
        let cl_plc = TestPlc(Arc::new(Mutex::new((vec![0u8; (DB_START + 64) as usize], true))));
        let client = ModbusClient {
            addr: 8 * CLIENT,
            host: "localhost".into(),
            high_first: true,
            jobs: vec![
                Job { kind: JobKind::ReadHoldingRegisters, remote: 0, count: 4, local: 8 * (DB_START + 16), spans: vec![(2, 2)] },
                Job { kind: JobKind::WriteCoils, remote: 4, count: 4, local: 8 * (M_START + 8), spans: vec![] },
            ],
        };
        let port = server.port();
        cl_plc.with(move |mem, _| {
            let at = CLIENT as usize;
            mem[at] = 1; // Enable
            mem[at + 20..at + 22].copy_from_slice(&(port as i16).to_le_bytes());
            mem[at + 22..at + 24].copy_from_slice(&1i16.to_le_bytes());
            mem[at + 24..at + 28].copy_from_slice(&20i32.to_le_bytes());
            mem[at + 28..at + 32].copy_from_slice(&1000i32.to_le_bytes());
            mem[(M_START + 8) as usize] = 0b1011;
        });
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let l = lines.clone();
        let c = Client::start(client, cl_plc.clone(), Arc::new(move |m: &str| l.lock().unwrap().push(m.to_string())));
        let peek = |p: &TestPlc, at: u32, n: usize| p.with(move |mem, _| mem[at as usize..at as usize + n].to_vec()).unwrap();
        wait_for("the registers", || peek(&cl_plc, DB_START + 16, 8) == [0xD2, 0x04, 0, 0, 0, 0, 0x20, 0x40]);
        wait_for("the coils", || peek(&srv_plc, Q_START, 1) == [0b1011_0000]);
        assert!(lines.lock().unwrap().iter().any(|m| m.starts_with("connected to 127.0.0.1:")), "{:?}", lines.lock().unwrap());
        assert_eq!(peek(&cl_plc, CLIENT + 35, 1), [1], "connected");
        // In STOP the server refuses writes: the client's round fails with exception 6.
        srv_plc.0.lock().unwrap().1 = false;
        wait_for("exception 6", || u32::from_le_bytes(peek(&cl_plc, CLIENT + 52, 4).try_into().unwrap()) == mb::SERVER_BUSY as u32);
        // The server goes away: the client reports it, then reconnects when it is back.
        drop(server);
        wait_for("the error", || {
            let s = u32::from_le_bytes(peek(&cl_plc, CLIENT + 52, 4).try_into().unwrap());
            s == mb::STATUS_CLOSED || s == mb::STATUS_CONNECT_FAILED
        });
        assert_eq!(peek(&cl_plc, CLIENT + 35, 1), [0], "not connected");
        drop(c);
    }

    #[test]
    fn raw_requests_and_bad_frames() {
        let plc = TestPlc(Arc::new(Mutex::new((vec![0u8; (DB_START + 64) as usize], true))));
        let cfg = ModbusServer { addr: 8 * SERVER, port: 0, hold: (DB_START, 4), high_first: true, spans: vec![] };
        let server = Server::start("127.0.0.1", 0, cfg, plc.clone()).unwrap();
        let mut c = Connection::open("127.0.0.1", server.port(), Duration::from_secs(1)).unwrap();
        assert_eq!(c.transact(7, &[3, 0, 0, 0, 2], Duration::from_secs(1)), Ok(vec![3, 4, 0, 0, 0, 0]));
        assert_eq!(c.transact(7, &[3, 0, 1, 0, 2], Duration::from_secs(1)), Ok(vec![0x83, 2]));
        // A frame with protocol id 1 is not Modbus: the server hangs up.
        let mut s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        s.write_all(&[0, 1, 0, 1, 0, 6, 1, 3, 0, 0, 0, 1]).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut b = [0u8; 16];
        assert!(matches!(s.read(&mut b), Ok(0) | Err(_)));
        // Unit id and transaction come back as sent.
        let mut s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        s.write_all(&frame(0xBEEF, 0x11, &[4, 0, 0, 0, 1])).unwrap();
        let mut b = [0u8; 11];
        s.read_exact(&mut b).unwrap();
        assert_eq!(b, [0xBE, 0xEF, 0, 0, 0, 5, 0x11, 4, 2, 0, 0]);
        assert_eq!(Connection::open("no-such-host.invalid", 502, Duration::from_secs(1)).err(), Some(mb::STATUS_HOST_NOT_FOUND));
    }
}
