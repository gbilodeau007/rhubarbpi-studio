//! Modbus RTU: the serial side of the TPO_ModbusRTUMaster and TPO_ModbusRTUSlave
//! technology objects. One thread per object owns its serial port.
//!
//! A half-duplex (RS-485) adapter must switch its driver by itself, as USB adapters do:
//! there is no direction pin. It must not echo what is sent either.

use crate::{Log, Plc};
use plc_vm::modbus as mb;
use plc_vm::rtu::{self, Line, Plan, Receiver, RtuMaster, RtuSlave};
use std::io::{ErrorKind, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// After the port couldn't be opened or was lost, the wait before the next try.
const REOPEN_AFTER: Duration = Duration::from_secs(2);
/// Longest read, so that blocked threads look whether they should stop.
const TICK: Duration = Duration::from_millis(20);
/// Bytes of one frame can come in several pieces from a USB adapter, this far apart.
const USB_GAP: Duration = Duration::from_millis(30);
/// After a broadcast, the time slaves get to carry it out (nobody answers).
const TURNAROUND: Duration = Duration::from_millis(100);
/// A slave's answer that took longer than this to work out is not sent: the master has
/// given up, and may be talking to someone else.
const TOO_LATE: Duration = Duration::from_millis(500);

/// An open serial port.
struct Port {
    io: Box<dyn serialport::SerialPort>,
    line: Line,
    /// When the line was last busy.
    busy_until: Instant,
}

fn open(path: &str, line: Line) -> Result<Port, String> {
    use serialport::{DataBits, FlowControl, Parity, StopBits};
    let parity = [Parity::None, Parity::Odd, Parity::Even][line.parity as usize % 3];
    let io = serialport::new(path, line.baud)
        .data_bits(DataBits::Eight)
        .parity(parity)
        .stop_bits(if line.stop_bits == 2 { StopBits::Two } else { StopBits::One })
        .flow_control(FlowControl::None)
        .timeout(TICK)
        .open()
        .map_err(|e| e.to_string())?;
    let _ = io.clear(serialport::ClearBuffer::All);
    Ok(Port { io, line, busy_until: Instant::now() })
}

/// "19200 baud, 8E1".
fn describe(l: Line) -> String {
    format!("{} baud, 8{}{}", l.baud, ["N", "O", "E"][l.parity as usize % 3], l.stop_bits)
}

impl Port {
    fn time(&self, chars: usize) -> Duration {
        Duration::from_micros(self.line.chars_us(chars))
    }

    /// Reads what is there, waiting up to `TICK` for something. Err: the port is gone.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, ()> {
        match self.io.read(buf) {
            Ok(0) => Err(()),
            Ok(n) => {
                self.busy_until = Instant::now();
                Ok(n)
            }
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(0),
            Err(_) => Err(()),
        }
    }

    /// Sends a frame after the silence that must come before it.
    fn send(&mut self, frame: &[u8]) -> Result<(), ()> {
        let from = self.busy_until + Duration::from_micros(self.line.silence_us());
        std::thread::sleep(from.saturating_duration_since(Instant::now()));
        self.io.write_all(frame).map_err(drop)?;
        self.busy_until = Instant::now() + self.time(frame.len());
        Ok(())
    }

    /// Sends a request and waits for its answer (a PDU). Err: a master status.
    fn transact(&mut self, unit: u8, pdu: &[u8], timeout: Duration) -> Result<Vec<u8>, u32> {
        // What came since the last answer is noise, or an answer that came too late.
        self.io.clear(serialport::ClearBuffer::Input).map_err(|_| rtu::STATUS_PORT)?;
        self.send(&rtu::frame(unit, pdu)).map_err(|_| rtu::STATUS_PORT)?;
        if unit == 0 {
            std::thread::sleep(self.busy_until.saturating_duration_since(Instant::now()) + TURNAROUND);
            // Nobody answers a broadcast: as if it were done.
            return Ok(pdu[..5].to_vec());
        }
        let deadline = self.busy_until + timeout;
        let gap = USB_GAP + self.time(20);
        let mut got = Vec::new();
        let mut last = Instant::now();
        let mut buf = [0u8; rtu::MAX_FRAME];
        loop {
            let n = self.read(&mut buf).map_err(|_| rtu::STATUS_PORT)?;
            if n > 0 {
                last = Instant::now();
                got.extend_from_slice(&buf[..n]);
                if let Some(a) = rtu::find_answer(&got, unit, pdu[0]) {
                    return Ok(a);
                }
            }
            // An answer under way when the time is up may still finish.
            let silent = last.elapsed() > gap;
            if (Instant::now() >= deadline && (got.is_empty() || silent)) || got.len() > 2 * rtu::MAX_FRAME {
                // Up to 3 stray bytes are no answer.
                return Err(if got.len() < 4 { mb::STATUS_TIMEOUT } else { rtu::STATUS_CHECKSUM });
            }
        }
    }
}

/// A thread that stops when dropped.
pub struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(name: &str, f: impl FnOnce(&AtomicBool) + Send + 'static) -> Worker {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let thread = std::thread::Builder::new().name(name.into()).spawn(move || f(&st)).ok();
        Worker { stop, thread }
    }

    /// Runs a master's jobs. `log` gets a line when its port opens or is lost, and when a
    /// round fails in another way than the one before.
    pub fn master<P: Plc>(cfg: RtuMaster, plc: P, log: Log) -> Worker {
        Worker::start("rtu-master", move |stop| run_master(Arc::new(cfg), plc, log, stop))
    }

    /// Answers a slave's requests. `log` gets a line when its port opens or is lost.
    pub fn slave<P: Plc>(cfg: RtuSlave, plc: P, log: Log) -> Worker {
        Worker::start("rtu-slave", move |stop| run_slave(Arc::new(cfg), plc, log, stop))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Opens the port of an object, now and then until it works, saying once why it doesn't.
struct Opener {
    path: String,
    retry_at: Instant,
    failed: Option<String>,
}

impl Opener {
    fn new(path: &str) -> Opener {
        Opener { path: path.into(), retry_at: Instant::now(), failed: None }
    }

    fn open(&mut self, line: Line, log: &Log) -> Option<Port> {
        if Instant::now() < self.retry_at {
            return None;
        }
        match open(&self.path, line) {
            Ok(p) => {
                log(&format!("{} open, {}", self.path, describe(line)));
                self.failed = None;
                Some(p)
            }
            Err(e) => {
                if self.failed.as_ref() != Some(&e) {
                    log(&format!("{}: {e}", self.path));
                    self.failed = Some(e);
                }
                self.retry_at = Instant::now() + REOPEN_AFTER;
                None
            }
        }
    }

    fn lost(&mut self, log: &Log) {
        log(&format!("{} lost", self.path));
        self.retry_at = Instant::now() + REOPEN_AFTER;
    }
}

fn run_master<P: Plc>(cfg: Arc<RtuMaster>, plc: P, log: Log, stop: &AtomicBool) {
    let mut opener = Opener::new(&cfg.port);
    let mut port: Option<Port> = None;
    let mut next_round = Instant::now();
    let mut shown_open = false;
    // The last failure logged.
    let mut logged = (0u32, None);
    while !stop.load(Ordering::Relaxed) {
        let due = Instant::now() >= next_round;
        let c = cfg.clone();
        let Some(plan) = plc.with(move |mem, running| rtu::master_plan(mem, &c, running, due)) else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let (line, settings, round) = match plan {
            Plan::Off => {
                if port.take().is_some() {
                    log(&format!("{} closed (Enable is FALSE or STOP)", cfg.port));
                }
                (Line { baud: 0, parity: 0, stop_bits: 0 }, None, false)
            }
            Plan::Wait(l, s) => (l, Some(s), false),
            Plan::Round(l, s) => (l, Some(s), true),
        };
        if let Some(s) = settings {
            // Another baud rate, parity or stop bits, written online.
            if port.as_ref().is_some_and(|p| p.line != line) {
                port = None;
            }
            if port.is_none() {
                port = opener.open(line, &log);
            }
            if round {
                next_round = Instant::now() + Duration::from_millis(s.interval_ms.max(1) as u64);
            }
        }
        if port.is_some() != shown_open {
            shown_open = port.is_some();
            let (c, open) = (cfg.clone(), shown_open);
            let _ = plc.with(move |mem, _| rtu::master_open(mem, &c, open));
        }
        let Some(s) = settings.filter(|_| round) else {
            std::thread::sleep(Duration::from_millis(if settings.is_some() { 5 } else { 50 }));
            continue;
        };
        let timeout = Duration::from_millis(s.timeout_ms as u64);
        let outcome = match &mut port {
            Some(p) => run_jobs(&cfg, &plc, p, timeout, stop),
            None => Some((rtu::STATUS_PORT, None)),
        };
        // Stopped in the middle of the round: it doesn't count.
        let Some((status, job)) = outcome else { continue };
        if status == rtu::STATUS_PORT && port.take().is_some() {
            opener.lost(&log);
        }
        if (status, job) != logged {
            logged = (status, job);
            match job {
                Some(j) => log(&format!("job {} (unit {}): {}", j + 1, cfg.jobs[j].unit, rtu::status_text(status))),
                None if status == 0 => log("all jobs OK"),
                None => {}
            }
        }
        shown_open = port.is_some();
        let (c, open) = (cfg.clone(), shown_open);
        let _ = plc.with(move |mem, _| rtu::master_done(mem, &c, status, job, open));
    }
    if shown_open {
        let c = cfg.clone();
        let _ = plc.with(move |mem, _| rtu::master_open(mem, &c, false));
    }
}

/// Runs all jobs of a master once. A failed job doesn't stop the others; a slave that
/// doesn't answer is not asked again in the same round. Some: the first failure (status 0:
/// none); None: the PLC was stopped or the program replaced.
fn run_jobs<P: Plc>(cfg: &Arc<RtuMaster>, plc: &P, port: &mut Port, timeout: Duration, stop: &AtomicBool) -> Option<(u32, Option<usize>)> {
    let mut first = (0, None);
    let mut dead = Vec::new();
    // The answer of the job before: handed over with the request for the next.
    let mut answered: Option<(usize, Vec<u8>, Vec<u8>)> = None;
    let mut next = 0;
    loop {
        while cfg.jobs.get(next).is_some_and(|j| dead.contains(&j.unit)) {
            next += 1;
        }
        let i = next;
        let (c, a) = (cfg.clone(), answered.take());
        let job_done = a.as_ref().map(|a| a.0);
        let (status, request) = plc.with(move |mem, running| {
            let status = a.map_or(0, |(i, req, answer)| rtu::master_answer(mem, &c, i, &req, &answer, running));
            // None at the end of the list; Some(None) when the PLC was stopped.
            (status, (i < c.jobs.len()).then(|| rtu::master_request(mem, &c, i, running)))
        })?;
        if status != 0 && first.0 == 0 {
            first = (status, job_done);
        }
        let Some(request) = request else { return Some(first) };
        let request = request?;
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let unit = cfg.jobs[i].unit;
        match port.transact(unit, &request, timeout) {
            Ok(answer) => answered = Some((i, request, answer)),
            Err(rtu::STATUS_PORT) => return Some((rtu::STATUS_PORT, None)),
            Err(status) => {
                if first.0 == 0 {
                    first = (status, Some(i));
                }
                if status == mb::STATUS_TIMEOUT {
                    dead.push(unit);
                }
            }
        }
        next += 1;
    }
}

fn run_slave<P: Plc>(cfg: Arc<RtuSlave>, plc: P, log: Log, stop: &AtomicBool) {
    let mut opener = Opener::new(&cfg.port);
    let mut port: Option<Port> = None;
    let mut rx = Receiver::default();
    let mut unit = 1;
    let mut next_look = Instant::now();
    let mut buf = [0u8; rtu::MAX_FRAME];
    while !stop.load(Ordering::Relaxed) {
        // Now and then: the settings, which can be written online, and the block's state.
        if Instant::now() >= next_look {
            next_look = Instant::now() + Duration::from_millis(250);
            let (c, open, errors) = (cfg.clone(), port.is_some(), rx.errors);
            let Some((line, u)) = plc.with(move |mem, _| {
                rtu::slave_status(mem, &c, open, errors);
                rtu::slave_settings(mem, &c)
            }) else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            unit = u;
            if port.as_ref().is_some_and(|p| p.line != line) {
                port = None;
            }
            if port.is_none() {
                port = opener.open(line, &log);
                if port.is_some() {
                    next_look = Instant::now();
                }
            }
        }
        let Some(p) = &mut port else {
            std::thread::sleep(TICK);
            continue;
        };
        let request = match p.read(&mut buf) {
            Ok(0) if p.busy_until.elapsed() > USB_GAP + p.time(4) => rx.silence(unit),
            Ok(n) => rx.push(&buf[..n], unit),
            Err(()) => {
                opener.lost(&log);
                port = None;
                next_look = Instant::now();
                continue;
            }
        };
        let Some((to, pdu)) = request else { continue };
        // A broadcast is only ever a write, and gets no answer.
        if to == 0 && !matches!(pdu.first(), Some(5 | 6 | 15 | 16)) {
            continue;
        }
        let f = pdu.first().copied().unwrap_or(0);
        let c = cfg.clone();
        let asked = Instant::now();
        let answer = plc.with(move |mem, running| mb::serve(mem, &c.server, running, &pdu)).unwrap_or_else(|| vec![f | 0x80, 4]);
        if to != 0 && asked.elapsed() < TOO_LATE && p.send(&rtu::frame(to, &answer)).is_err() {
            opener.lost(&log);
            port = None;
        }
    }
    if port.is_some() {
        let (c, errors) = (cfg.clone(), rx.errors);
        let _ = plc.with(move |mem, _| rtu::slave_status(mem, &c, false, errors));
    }
}

#[cfg(all(test, unix))]
mod tests;
