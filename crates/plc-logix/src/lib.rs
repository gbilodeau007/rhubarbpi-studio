//! EtherNet/IP for RhubarbPi Studio: the network side of the TPO_LogixClient
//! technology object, used by the Raspberry Pi runtime and the IDE's simulator.
//!
//! What the requests say and what the answers mean for the PLC is decided in
//! `plc_vm::logix`; this crate carries them: it opens an EtherNet/IP session with the
//! controller and sends each request unconnected (CIP "Unconnected Send" to the
//! controller's slot), one at a time. The PLC is reached as in plc-modbus.

pub mod adapter;

use plc_modbus::{Log, Plc};
use plc_vm::logix::{self as lx, LogixClient, Plan};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

// ---- Encapsulation ----------------------------------------------------------------

const REGISTER_SESSION: u16 = 0x65;
const UNREGISTER_SESSION: u16 = 0x66;
const SEND_RR_DATA: u16 = 0x6F;
const HEADER: usize = 24;

/// An encapsulation message. `context` comes back in the answer.
fn encapsulate(command: u16, session: u32, context: u64, data: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(HEADER + data.len());
    m.extend_from_slice(&command.to_le_bytes());
    m.extend_from_slice(&(data.len() as u16).to_le_bytes());
    m.extend_from_slice(&session.to_le_bytes());
    m.extend_from_slice(&[0; 4]); // Status.
    m.extend_from_slice(&context.to_le_bytes());
    m.extend_from_slice(&[0; 4]); // Options.
    m.extend_from_slice(data);
    m
}

/// The data of a SendRRData: one unconnected CIP message.
fn rr_data(cip: &[u8]) -> Vec<u8> {
    // Interface CIP, timeout 0 (the CIP one counts), 2 items: null address, data.
    let mut d = vec![0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0xB2, 0];
    d.extend_from_slice(&(cip.len() as u16).to_le_bytes());
    d.extend_from_slice(cip);
    d
}

/// The CIP message in the data of a SendRRData answer.
fn rr_cip(d: &[u8]) -> Option<&[u8]> {
    let word = |at: usize| Some(u16::from_le_bytes([*d.get(at)?, *d.get(at + 1)?]) as usize);
    let mut at = 8;
    for _ in 0..word(6)? {
        let (kind, len) = (word(at)?, word(at + 2)?);
        let item = d.get(at + 4..at + 4 + len)?;
        if kind == 0xB2 {
            return Some(item);
        }
        at += 4 + len;
    }
    None
}

/// Wraps a request in an Unconnected Send through the backplane to `slot`.
fn routed(cip: &[u8], slot: u8, timeout: Duration) -> Vec<u8> {
    // To the Connection Manager (class 6, instance 1). Ticks of 2^7 ms.
    let ticks = timeout.as_millis().div_ceil(128).clamp(1, 255) as u8;
    let mut m = vec![0x52, 2, 0x20, 6, 0x24, 1, 7, ticks];
    m.extend_from_slice(&(cip.len() as u16).to_le_bytes());
    m.extend_from_slice(cip);
    if !cip.len().is_multiple_of(2) {
        m.push(0);
    }
    // The route: 1 word; port 1 (backplane), the slot.
    m.extend_from_slice(&[1, 0, 1, slot]);
    m
}

struct Message {
    command: u16,
    session: u32,
    status: u32,
    context: u64,
    data: Vec<u8>,
}

fn read_full(s: &mut TcpStream, buf: &mut [u8], stop: &AtomicBool, deadline: Instant) -> Result<(), u32> {
    let mut got = 0;
    while got < buf.len() {
        match s.read(&mut buf[got..]) {
            Ok(0) => return Err(lx::STATUS_CLOSED),
            Ok(n) => got += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
                    return Err(lx::STATUS_TIMEOUT);
                }
            }
            Err(_) => return Err(lx::STATUS_CLOSED),
        }
    }
    Ok(())
}

fn read_message(s: &mut TcpStream, stop: &AtomicBool, deadline: Instant) -> Result<Message, u32> {
    let mut h = [0u8; HEADER];
    read_full(s, &mut h, stop, deadline)?;
    let u32_at = |at: usize| u32::from_le_bytes(h[at..at + 4].try_into().unwrap());
    let mut data = vec![0u8; u16::from_le_bytes([h[2], h[3]]) as usize];
    read_full(s, &mut data, stop, deadline)?;
    Ok(Message {
        command: u16::from_le_bytes([h[0], h[1]]),
        session: u32_at(4),
        status: u32_at(8),
        context: u64::from_le_bytes(h[12..20].try_into().unwrap()),
        data,
    })
}

// ---- Connection --------------------------------------------------------------------

/// An EtherNet/IP session with a controller, or with the Ethernet module of its rack.
pub struct Connection {
    stream: TcpStream,
    session: u32,
    context: u64,
    stop: Arc<AtomicBool>,
    /// The address connected to, for messages.
    pub peer: String,
}

impl Connection {
    /// Connects and registers a session. Err: a client status (STATUS_CONNECT_FAILED,
    /// ...). `stop`, once set, ends any wait.
    pub fn open(host: &str, port: u16, timeout: Duration, stop: Arc<AtomicBool>) -> Result<Connection, u32> {
        let addrs: Vec<_> = (host, port).to_socket_addrs().map_err(|_| lx::STATUS_HOST_NOT_FOUND)?.collect();
        let addr = addrs.iter().find(|a| a.is_ipv4()).or(addrs.first()).ok_or(lx::STATUS_HOST_NOT_FOUND)?;
        let stream = TcpStream::connect_timeout(addr, timeout).map_err(|_| lx::STATUS_CONNECT_FAILED)?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
        let _ = stream.set_write_timeout(Some(timeout));
        let mut c = Connection { stream, session: 0, context: 0, stop, peer: addr.to_string() };
        // Protocol version 1, no options.
        let a = c.exchange(REGISTER_SESSION, &[1, 0, 0, 0], timeout)?;
        if a.status != 0 || a.session == 0 {
            return Err(lx::STATUS_NO_SESSION);
        }
        c.session = a.session;
        Ok(c)
    }

    /// Sends a message and waits for the answer to it.
    fn exchange(&mut self, command: u16, data: &[u8], timeout: Duration) -> Result<Message, u32> {
        self.context += 1;
        self.stream.write_all(&encapsulate(command, self.session, self.context, data)).map_err(|_| lx::STATUS_CLOSED)?;
        let deadline = Instant::now() + timeout;
        loop {
            let m = read_message(&mut self.stream, &self.stop, deadline)?;
            // Anything else is a late answer to an earlier request.
            if m.command == command && m.context == self.context {
                return Ok(m);
            }
        }
    }

    /// Sends a CIP request to the controller in `slot` (-1: to the device itself) and
    /// gives its CIP answer. Err: a client status; the connection should then be dropped.
    pub fn transact(&mut self, slot: i16, cip: &[u8], timeout: Duration) -> Result<Vec<u8>, u32> {
        let a = match u8::try_from(slot) {
            Ok(slot) => self.exchange(SEND_RR_DATA, &rr_data(&routed(cip, slot, timeout)), timeout)?,
            Err(_) => self.exchange(SEND_RR_DATA, &rr_data(cip), timeout)?,
        };
        if a.status != 0 {
            // Such as 0x64: the session is not (or no longer) valid.
            return Err(lx::STATUS_NO_SESSION);
        }
        rr_cip(&a.data).map(<[u8]>::to_vec).ok_or(lx::STATUS_BAD_ANSWER)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if self.session != 0 {
            let _ = self.stream.write_all(&encapsulate(UNREGISTER_SESSION, self.session, 0, &[]));
        }
    }
}

// ---- Client ------------------------------------------------------------------------

/// An EtherNet/IP client running its object's jobs. Dropping it stops it.
pub struct Client {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// After a failed connection, the wait before the next try.
const RECONNECT_AFTER: Duration = Duration::from_secs(1);

impl Client {
    /// Starts the client. `log` gets a line when the connection is made, lost or fails,
    /// and when a job fails (once per kind of failure).
    pub fn start<P: Plc>(cfg: LogixClient, plc: P, log: Log) -> Client {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let thread = std::thread::Builder::new().name("logix-client".into()).spawn(move || run(Arc::new(cfg), plc, log, st)).ok();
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

fn run<P: Plc>(cfg: Arc<LogixClient>, plc: P, log: Log, stop: Arc<AtomicBool>) {
    // With the port it was made to.
    let mut conn: Option<(u16, Connection)> = None;
    let mut next_round = Instant::now();
    let mut retry_at = Instant::now();
    // The last connection failure and job failure logged, to report each once.
    let mut logged = 0;
    let mut job_logged = None;
    let mut shown = false;
    let report = |shown: &mut bool, connected: bool| {
        if connected != *shown {
            *shown = connected;
            let c = cfg.clone();
            let _ = plc.with(move |mem, _| lx::set_connected(mem, &c, connected));
        }
    };
    while !stop.load(Ordering::Relaxed) {
        let due = Instant::now() >= next_round;
        let c = cfg.clone();
        let Some(plan) = plc.with(move |mem, running| lx::plan(mem, &c, running, due)) else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let (settings, slot, requests) = match plan {
            Plan::Off => {
                if let Some((_, c)) = conn.take() {
                    log(&format!("disconnected from {} (Enable is FALSE or STOP)", c.peer));
                }
                report(&mut shown, false);
                (logged, job_logged) = (0, None);
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Plan::Wait(s, slot) => (s, slot, None),
            Plan::Round(s, slot, r) => (s, slot, Some(r)),
        };
        let timeout = Duration::from_millis(settings.timeout_ms as u64);
        if conn.as_ref().is_some_and(|(p, _)| *p != settings.port) {
            conn = None;
        }
        let mut failure = lx::STATUS_CONNECT_FAILED;
        if conn.is_none() && Instant::now() >= retry_at {
            match Connection::open(&cfg.host, settings.port, timeout.max(Duration::from_millis(500)), stop.clone()) {
                Ok(c) => {
                    log(&format!("connected to {}", c.peer));
                    logged = 0;
                    conn = Some((settings.port, c));
                }
                Err(status) => {
                    failure = status;
                    if logged != status {
                        log(&format!("{}:{}: {}", cfg.host, settings.port, lx::status_text(status)));
                        logged = status;
                    }
                    retry_at = Instant::now() + RECONNECT_AFTER;
                }
            }
        } else if conn.is_none() && logged != 0 {
            failure = logged;
        }
        report(&mut shown, conn.is_some());
        let Some(requests) = requests else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        next_round = Instant::now() + Duration::from_millis(settings.interval_ms.max(1) as u64);
        let mut answers = Vec::with_capacity(requests.len());
        match &mut conn {
            None => answers.push(Err(failure)),
            Some((_, c)) => {
                for r in &requests {
                    let a = c.transact(slot, &r.cip, timeout);
                    let good = a.as_ref().is_ok_and(|a| lx::accepted(r.cip[0], a));
                    answers.push(a);
                    if !good {
                        break;
                    }
                }
            }
        }
        if let Some(Err(status)) = answers.last()
            && let Some((_, c)) = conn.take()
        {
            if !stop.load(Ordering::Relaxed) {
                log(&format!("connection to {} dropped: {}", c.peer, lx::status_text(*status)));
            }
            logged = *status;
            retry_at = Instant::now() + RECONNECT_AFTER;
        }
        let connected = conn.is_some();
        shown = connected;
        let c = cfg.clone();
        let failed = plc.with(move |mem, running| lx::done(mem, &c, running, &requests, &answers, connected)).flatten();
        match failed {
            Some(f) if !lx::is_connection(f.1) => {
                if job_logged != failed {
                    let tag = cfg.jobs.get(f.0).map_or("", |j| &j.tag);
                    log(&format!("job {} ({tag}): {} (Status 16#{:08X})", f.0 + 1, lx::status_text(f.1), f.1));
                }
                job_logged = failed;
            }
            Some(_) => {}
            None => {
                if job_logged.take().is_some() {
                    log("all jobs work again");
                }
            }
        }
        let wait = next_round.saturating_duration_since(Instant::now()).min(Duration::from_millis(10));
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    if conn.is_some() {
        let c = cfg.clone();
        let _ = plc.with(move |mem, _| lx::set_connected(mem, &c, false));
    }
}

#[cfg(test)]
mod tests;
