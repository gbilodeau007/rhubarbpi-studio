//! EtherNet/IP adapter: the network side of the TPO_EtherNetIP technology object. A
//! controller connects over TCP (port 44818) to open its I/O connection; the data then
//! goes both ways over UDP (port 2222).
//!
//! What is said is in [`cip`]. Here are the sockets, and a thread that exchanges the
//! data with the PLC between two cycles.

pub mod cip;

use cip::{refused_text, Adapter, Identity, Peers};
use plc_modbus::{Log, Plc};
use plc_vm::enip;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Most TCP connections at a time, and how long one may say nothing.
const MAX_SESSIONS: usize = 16;
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const TICK: Duration = Duration::from_millis(100);
/// Longest message taken.
const MAX_MESSAGE: usize = 1024;
/// Time between two exchanges with the PLC.
const EXCHANGE: Duration = Duration::from_millis(2);
/// The PLC gave no answer for this long: as if it were in STOP.
const PLC_GONE: Duration = Duration::from_secs(1);

/// The ports; other ones for tests, or when the simulator can't have them.
#[derive(Debug, Clone, Copy)]
pub struct Ports {
    pub tcp: u16,
    pub io: u16,
}

pub const PORTS: Ports = Ports { tcp: 44818, io: cip::IO_PORT };

/// A running adapter. Dropping it stops it.
pub struct Server {
    ports: Ports,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

fn lock(a: &Mutex<Adapter>) -> MutexGuard<'_, Adapter> {
    a.lock().unwrap_or_else(|e| e.into_inner())
}

impl Server {
    /// Listens on `host`. `log` gets a line when a controller connects, leaves or is
    /// refused.
    pub fn start<P: Plc>(host: Ipv4Addr, ports: Ports, cfg: enip::Adapter, identity: Identity, plc: P, log: Log) -> Result<Server, String> {
        let listener = TcpListener::bind((host, ports.tcp)).map_err(|e| format!("cannot listen on TCP port {}: {e}", ports.tcp))?;
        let io = UdpSocket::bind((host, ports.io)).map_err(|e| format!("cannot listen on UDP port {}: {e}", ports.io))?;
        let ports = Ports {
            tcp: listener.local_addr().map_or(ports.tcp, |a| a.port()),
            io: io.local_addr().map_or(ports.io, |a| a.port()),
        };
        // For tools that look for devices. It is a convenience: the rest works without.
        let browse = UdpSocket::bind((host, ports.tcp)).ok();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let _ = io.set_multicast_ttl_v4(1);
        let adapter = Arc::new(Mutex::new(Adapter::new(identity, enip::assembly_size(cfg.recv.1), ports.io)));
        let stop = Arc::new(AtomicBool::new(false));
        let mut server = Server { ports, stop: stop.clone(), threads: Vec::new() };
        let mut run = |name: &str, f: Box<dyn FnOnce() + Send>| {
            let t = std::thread::Builder::new().name(name.into()).spawn(f).map_err(|e| e.to_string())?;
            server.threads.push(t);
            Ok::<(), String>(())
        };
        let (a, s) = (adapter.clone(), stop.clone());
        run("enip-plc", Box::new(move || exchange(&cfg, &a, &plc, &log, &s)))?;
        let (a, s) = (adapter.clone(), stop.clone());
        run("enip-io", Box::new(move || cyclic(&io, &a, &s)))?;
        if let Some(b) = browse {
            let (a, s) = (adapter.clone(), stop.clone());
            run("enip-browse", Box::new(move || answer_browsers(&b, &a, &s)))?;
        }
        run("enip-server", Box::new(move || accept(&listener, &adapter, &stop)))?;
        Ok(server)
    }

    pub fn ports(&self) -> Ports {
        self.ports
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Copies the data between the PLC and the connection, and tells what happens to it.
fn exchange<P: Plc>(cfg: &enip::Adapter, adapter: &Mutex<Adapter>, plc: &P, log: &Log, stop: &AtomicBool) {
    let mut answered = Instant::now();
    let mut before = enip::Net::default();
    while !stop.load(Ordering::Relaxed) {
        let (net, received) = lock(adapter).take();
        if net != before {
            let who = |n: &enip::Net| Ipv4Addr::from(n.peer);
            if net.opened != before.opened && net.connected {
                log(&format!("controller {} connected", who(&net)));
            } else if before.connected && !net.connected {
                log(&format!("controller {} gone", who(&before)));
            } else if net.connected && net.run != before.run {
                log(&format!("controller {} is {}", who(&net), if net.run { "in Run mode" } else { "not in Run mode" }));
            }
            if net.error != before.error && net.error != 0 {
                log(&format!("a connection was refused: {} (16#{:04X})", refused_text(net.error), net.error));
            }
            before = net;
        }
        let c = cfg.clone();
        match plc.with(move |mem, running| enip::exchange(mem, &c, running, net, received)) {
            Some(data) => {
                answered = Instant::now();
                lock(adapter).put(data);
            }
            None if answered.elapsed() > PLC_GONE => lock(adapter).put(None),
            None => {}
        }
        std::thread::sleep(EXCHANGE);
    }
}

/// Sends and receives the cyclic data.
fn cyclic(io: &UdpSocket, adapter: &Mutex<Adapter>, stop: &AtomicBool) {
    let mut buf = [0u8; MAX_MESSAGE];
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let (packets, next) = {
            let mut a = lock(adapter);
            a.expire(now);
            (a.due(now), a.next_due())
        };
        for (to, p) in packets {
            let _ = io.send_to(&p, to);
        }
        // Until the next packet of ours, but soon enough for a new connection.
        let wait = next.map_or(EXCHANGE * 5, |n| n.saturating_duration_since(Instant::now()).min(EXCHANGE * 5));
        if wait < Duration::from_micros(50) {
            continue;
        }
        let _ = io.set_read_timeout(Some(wait));
        if let Ok((n, SocketAddr::V4(from))) = io.recv_from(&mut buf) {
            lock(adapter).packet(&buf[..n], *from.ip(), Instant::now());
        }
    }
}

/// Answers who we are to tools that ask everyone on the network.
fn answer_browsers(s: &UdpSocket, adapter: &Mutex<Adapter>, stop: &AtomicBool) {
    let _ = s.set_read_timeout(Some(TICK));
    let mut buf = [0u8; MAX_MESSAGE];
    while !stop.load(Ordering::Relaxed) {
        let Ok((n, SocketAddr::V4(from))) = s.recv_from(&mut buf) else { continue };
        let m = &buf[..n];
        // Only questions that need no session.
        if n < 24 || !matches!(m[0], 0x04 | 0x63 | 0x64) || m[1] != 0 {
            continue;
        }
        let peers = Peers { controller: *from.ip(), own: own_address(from) };
        let answer = lock(adapter).message(m, &mut 0, peers, Instant::now());
        if let Ok(Some(a)) = answer {
            let _ = s.send_to(&a, from);
        }
    }
}

/// Our address on the way to `to`: nothing is sent to find it.
fn own_address(to: SocketAddrV4) -> Ipv4Addr {
    let found = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|s| s.connect(to).and_then(|()| s.local_addr()));
    match found {
        Ok(SocketAddr::V4(a)) => *a.ip(),
        _ => Ipv4Addr::UNSPECIFIED,
    }
}

fn accept(listener: &TcpListener, adapter: &Arc<Mutex<Adapter>>, stop: &Arc<AtomicBool>) {
    let open = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) if open.load(Ordering::Relaxed) < MAX_SESSIONS => {
                let (adapter, stop, open) = (adapter.clone(), stop.clone(), open.clone());
                open.fetch_add(1, Ordering::Relaxed);
                let _ = std::thread::Builder::new().name("enip-session".into()).spawn(move || {
                    let _ = session(stream, &adapter, &stop);
                    open.fetch_sub(1, Ordering::Relaxed);
                });
            }
            Ok((stream, _)) => drop(stream), // Too many: refused.
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => std::thread::sleep(TICK),
        }
    }
}

/// Reads exactly `buf.len()` bytes, or fails.
fn read_full(s: &mut TcpStream, buf: &mut [u8], stop: &AtomicBool, deadline: Instant) -> std::io::Result<()> {
    let mut got = 0;
    while got < buf.len() {
        match s.read(&mut buf[got..]) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {
                if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
                    return Err(ErrorKind::TimedOut.into());
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// One TCP connection. An I/O connection opened on it lives on when it closes.
fn session(mut s: TcpStream, adapter: &Mutex<Adapter>, stop: &AtomicBool) -> std::io::Result<()> {
    s.set_nonblocking(false)?;
    s.set_nodelay(true)?;
    s.set_read_timeout(Some(TICK))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (IpAddr::V4(controller), IpAddr::V4(own)) = (s.peer_addr()?.ip(), s.local_addr()?.ip()) else { return Ok(()) };
    let mut id = 0;
    loop {
        let mut m = vec![0u8; 24];
        // A controller with an I/O connection may say nothing here for days.
        loop {
            match read_full(&mut s, &mut m[..1], stop, Instant::now() + IDLE_TIMEOUT) {
                Err(e) if e.kind() == ErrorKind::TimedOut && !stop.load(Ordering::Relaxed) && lock(adapter).connections.iter().any(|c| c.controller == controller) => {}
                r => break r?,
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        read_full(&mut s, &mut m[1..], stop, deadline)?;
        let len = u16::from_le_bytes([m[2], m[3]]) as usize;
        if len > MAX_MESSAGE {
            return Ok(());
        }
        m.resize(24 + len, 0);
        read_full(&mut s, &mut m[24..], stop, deadline)?;
        let answer = lock(adapter).message(&m, &mut id, Peers { controller, own }, Instant::now());
        match answer {
            Ok(Some(a)) => s.write_all(&a)?,
            Ok(None) => {}
            Err(cip::HangUp) => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
