//! The simulated PLC's Modbus objects. The server of a TPO_ModbusServer listens on
//! this computer (127.0.0.1); the clients of TPO_ModbusClients connect from this
//! computer to their servers, which may be real devices on the network. So do the
//! EtherNet/IP clients of TPO_LogixClients. The Modbus RTU objects use a serial port of
//! this computer once one is picked for them: the project names the Raspberry Pi's. The
//! EtherNet/IP adapter of a TPO_EtherNetIP listens on this computer too.
//!
//! Their threads reach the PLC memory through a queue that the simulator works
//! off between cycles ([`SimModbus::serve`]), as a device does.

use plc_vm::logix::LogixClient;
use plc_modbus::rtu::Worker;
use plc_vm::modbus::{ModbusClient, ModbusServer};
use plc_vm::rtu::{RtuMaster, RtuSlave};
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Ports tried after the configured one, which may need root (502) or be in use.
const FALLBACK_PORTS: std::ops::RangeInclusive<u16> = 5020..=5029;

/// Work on the PLC memory, with whether the PLC is in RUN.
type Job = Box<dyn FnOnce(&mut [u8], bool) + Send>;

/// The UI's context, to wake it when work comes in while nothing else repaints.
type Wake = Arc<Mutex<Option<egui::Context>>>;

#[derive(Clone)]
struct SimPlc {
    jobs: Sender<Job>,
    wake: Wake,
}

impl plc_modbus::Plc for SimPlc {
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut [u8], bool) -> R + Send + 'static) -> Option<R> {
        let (tx, rx) = channel();
        self.jobs.send(Box::new(move |mem, running| drop(tx.send(f(mem, running))))).ok()?;
        if let Ok(Some(c)) = self.wake.lock().map(|c| c.clone()) {
            c.request_repaint();
        }
        rx.recv_timeout(Duration::from_secs(2)).ok()
    }
}

/// A client of the simulation and its last message.
pub struct SimClient {
    pub host: String,
    /// "Modbus client 1", "EtherNet/IP client 1".
    pub what: String,
    pub last: Arc<Mutex<String>>,
    /// Stops when dropped.
    _client: Box<dyn std::any::Any>,
}

/// A Modbus RTU object of the simulation.
pub struct SimRtu {
    object: RtuObject,
    /// "Modbus RTU master (/dev/ttyUSB0)".
    pub what: String,
    /// This computer's port it uses, if one is picked.
    pub port: Option<String>,
    pub last: Arc<Mutex<String>>,
    worker: Option<Worker>,
}

enum RtuObject {
    Master(RtuMaster),
    Slave(RtuSlave),
}

/// The ports picked in this session, by the port the project names: a new download or
/// simulation uses them again.
static PICKED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Stops a worker without waiting for it: it may be waiting for an answer.
fn let_go(w: Option<Worker>) {
    if let Some(w) = w {
        std::thread::spawn(move || drop(w));
    }
}

impl SimRtu {
    fn project_port(&self) -> &str {
        match &self.object {
            RtuObject::Master(m) => &m.port,
            RtuObject::Slave(s) => &s.port,
        }
    }
}

/// The last message of an object.
type Last = Arc<Mutex<String>>;

/// A line for the last message of an object, and where it writes it.
fn last_line(first: &str) -> (Last, plc_modbus::Log) {
    let last = Arc::new(Mutex::new(first.to_string()));
    let l = last.clone();
    let log: plc_modbus::Log = Arc::new(move |m: &str| {
        if let Ok(mut s) = l.lock() {
            *s = m.to_string();
        }
    });
    (last, log)
}

pub struct SimModbus {
    /// The server's settings, and where it listens or why it doesn't.
    pub server: Option<(ModbusServer, Result<plc_modbus::Server, String>)>,
    pub clients: Vec<SimClient>,
    pub rtu: Vec<SimRtu>,
    /// The EtherNet/IP adapter, or why it doesn't run, and its last message.
    pub adapter: Option<(Result<plc_logix::adapter::Server, String>, Last)>,
    plc: Option<SimPlc>,
    jobs: Option<Receiver<Job>>,
    wake: Wake,
}

impl SimModbus {
    pub fn start(server: Option<ModbusServer>, clients: Vec<ModbusClient>, logix: Vec<LogixClient>, masters: Vec<RtuMaster>, slaves: Vec<RtuSlave>) -> SimModbus {
        let (tx, rx) = channel::<Job>();
        let wake: Wake = Default::default();
        let plc = SimPlc { jobs: tx, wake: wake.clone() };
        let server = server.map(|cfg| {
            let ports = std::iter::once(cfg.port).chain(FALLBACK_PORTS.filter(|p| *p != cfg.port));
            let mut last = String::new();
            let mut started = Err(String::new());
            for port in ports {
                match plc_modbus::Server::start("127.0.0.1", port, cfg.clone(), plc.clone()) {
                    Ok(s) => {
                        started = Ok(s);
                        break;
                    }
                    Err(e) => last = e,
                }
            }
            (cfg, started.map_err(|_: String| format!("no free port ({last})")))
        });
        let line = || last_line("starting…");
        let mut list = Vec::new();
        for (i, c) in clients.into_iter().enumerate() {
            let ((last, log), host) = (line(), c.host.clone());
            list.push(SimClient { host, what: format!("Modbus client {}", i + 1), last, _client: Box::new(plc_modbus::Client::start(c, plc.clone(), log)) });
        }
        for (i, c) in logix.into_iter().enumerate() {
            let ((last, log), host) = (line(), c.host.clone());
            list.push(SimClient { host, what: format!("EtherNet/IP client {}", i + 1), last, _client: Box::new(plc_logix::Client::start(c, plc.clone(), log)) });
        }
        let clients = list;
        let rtu = masters.into_iter().map(RtuObject::Master).chain(slaves.into_iter().map(RtuObject::Slave));
        let rtu = rtu
            .map(|object| {
                let what = match &object {
                    RtuObject::Master(m) => format!("Modbus RTU master ({})", m.port),
                    RtuObject::Slave(s) => format!("Modbus RTU slave ({})", s.port),
                };
                SimRtu { object, what, port: None, last: Default::default(), worker: None }
            })
            .collect();
        let mut s = SimModbus { server, clients, rtu, adapter: None, plc: Some(plc), jobs: Some(rx), wake };
        for i in 0..s.rtu.len() {
            let picked = PICKED.lock().ok().and_then(|p| p.get(s.rtu[i].project_port()).cloned());
            if picked.is_some() {
                s.pick_port(i, picked);
            }
        }
        s
    }

    /// Starts the program's EtherNet/IP adapter on this computer.
    pub fn start_adapter(&mut self, cfg: plc_vm::enip::Adapter, ports: plc_logix::adapter::Ports) {
        use plc_logix::adapter::{cip::Identity, Server};
        let Some(plc) = &self.plc else { return };
        let (last, log) = last_line("no controller");
        let identity = Identity { serial: 1, name: "RhubarbPi Studio simulator".into(), revision: (1, 1) };
        let server = Server::start(std::net::Ipv4Addr::LOCALHOST, ports, cfg, identity, plc.clone(), log);
        self.adapter = Some((server, last));
    }

    /// Gives a Modbus RTU object a serial port of this computer, or none.
    pub fn pick_port(&mut self, i: usize, port: Option<String>) {
        let (Some(o), Some(plc)) = (self.rtu.get_mut(i), &self.plc) else { return };
        let_go(o.worker.take());
        if let Ok(mut p) = PICKED.lock() {
            match &port {
                Some(n) => p.insert(o.project_port().to_string(), n.clone()),
                None => p.remove(o.project_port()),
            };
        }
        let (last, log) = last_line("");
        o.last = last;
        o.worker = port.clone().map(|port| match &o.object {
            RtuObject::Master(m) => Worker::master(RtuMaster { port, ..m.clone() }, plc.clone(), log),
            RtuObject::Slave(s) => Worker::slave(RtuSlave { port, ..s.clone() }, plc.clone(), log),
        });
        o.port = port;
    }

    /// The server's address, or why it isn't served.
    pub fn server_address(&self) -> Option<Result<String, String>> {
        let (_, s) = self.server.as_ref()?;
        Some(s.as_ref().map(|s| format!("127.0.0.1:{}", s.port())).map_err(|e| e.clone()))
    }

    /// Whether the server listens (for the block's Active output).
    pub fn server_up(&self) -> bool {
        matches!(&self.server, Some((_, Ok(_))))
    }

    /// Answers the requests and runs the client work that came in. Call between cycles.
    pub fn serve(&self, ctx: &egui::Context, mem: &mut [u8], running: bool) {
        if let Ok(mut c) = self.wake.lock()
            && c.is_none()
        {
            *c = Some(ctx.clone());
        }
        let Some(jobs) = &self.jobs else { return };
        for job in jobs.try_iter().take(256) {
            job(mem, running);
        }
    }
}

impl Drop for SimModbus {
    fn drop(&mut self) {
        // First the queue: threads waiting on the simulator get their answer (none)
        // at once, so they stop without waiting for a cycle that won't come.
        self.jobs = None;
        self.plc = None;
        self.clients.clear();
        for o in &mut self.rtu {
            let_go(o.worker.take());
        }
        self.server = None;
        self.adapter = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_vm::layout::{DB_START, M_START};

    #[test]
    fn serves_on_a_fallback_port_and_answers_between_cycles() {
        // 502 needs root on Linux, so this lands on 5020.. unless run as root.
        let cfg = ModbusServer { addr: 8 * (M_START + 512), port: 502, hold: (DB_START, 4), high_first: true, spans: vec![] };
        let sim = SimModbus::start(Some(cfg), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let addr = sim.server_address().unwrap().unwrap();
        assert!(sim.server_up());
        let port: u16 = addr.rsplit(':').next().unwrap().parse().unwrap();
        let mut mem = vec![0u8; (DB_START + 8) as usize];
        mem[DB_START as usize..DB_START as usize + 2].copy_from_slice(&777u16.to_le_bytes());
        let ask = std::thread::spawn(move || {
            let mut c = plc_modbus::Connection::open("127.0.0.1", port, Duration::from_secs(1)).unwrap();
            c.transact(1, &[3, 0, 0, 0, 1], Duration::from_secs(2))
        });
        let ctx = egui::Context::default();
        let end = std::time::Instant::now() + Duration::from_secs(3);
        while !ask.is_finished() && std::time::Instant::now() < end {
            sim.serve(&ctx, &mut mem, true);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(ask.join().unwrap(), Ok(vec![3, 2, 0x03, 0x09]));
        drop(sim);
    }

    #[cfg(unix)]
    #[test]
    fn a_picked_port_works_and_is_remembered() {
        use serialport::SerialPort;
        use std::io::{Read, Write};
        let start = || {
            let server = ModbusServer { addr: 8 * (M_START + 512), port: 0, hold: (DB_START, 4), high_first: true, spans: vec![] };
            SimModbus::start(None, Vec::new(), Vec::new(), Vec::new(), vec![RtuSlave { server, port: "/dev/test-line".into() }])
        };
        let (mut line, end) = serialport::TTYPort::pair().unwrap();
        let name = end.name().unwrap();
        drop(end);
        line.set_timeout(Duration::from_millis(5)).unwrap();
        let mut sim = start();
        assert_eq!(sim.rtu[0].port, None, "nothing is opened unasked");
        sim.pick_port(0, Some(name.clone()));
        let mut mem = vec![0u8; (DB_START + 8) as usize];
        mem[DB_START as usize] = 9;
        // UnitId 5, 19200 baud, 8E1.
        let at = (M_START + 512) as usize;
        mem[at + 16] = 5;
        mem[at + 48..at + 52].copy_from_slice(&19_200i32.to_le_bytes());
        mem[at + 52] = 2;
        let ctx = egui::Context::default();
        let (mut got, mut sent) = (Vec::new(), false);
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while got.len() < 7 && std::time::Instant::now() < end {
            sim.serve(&ctx, &mut mem, true);
            if !sent && sim.rtu[0].last.lock().unwrap().contains("open") {
                line.write_all(&plc_vm::rtu::frame(5, &[3, 0, 0, 0, 1])).unwrap();
                sent = true;
            }
            let mut b = [0; 16];
            if let Ok(n) = line.read(&mut b) {
                got.extend_from_slice(&b[..n]);
            }
        }
        assert_eq!(got, plc_vm::rtu::frame(5, &[3, 2, 0, 9]), "{}", sim.rtu[0].last.lock().unwrap());
        drop(sim);
        let mut sim = start();
        assert_eq!(sim.rtu[0].port, Some(name));
        sim.pick_port(0, None);
        assert_eq!(sim.rtu[0].port, None);
    }

    #[test]
    fn the_adapter_is_served_here() {
        use std::io::{Read, Write};
        let mut sim = SimModbus::start(None, Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let cfg = plc_vm::enip::Adapter { addr: 8 * (M_START + 512), send: (DB_START, 4), recv: (0, 0) };
        sim.start_adapter(cfg, plc_logix::adapter::Ports { tcp: 0, io: 0 });
        let port = sim.adapter.as_ref().unwrap().0.as_ref().unwrap().ports().tcp;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        // ListIdentity.
        s.write_all(&[&[0x63][..], &[0; 23]].concat()).unwrap();
        let mut h = [0; 24];
        s.read_exact(&mut h).unwrap();
        let mut d = vec![0; h[2] as usize];
        s.read_exact(&mut d).unwrap();
        assert!(d.ends_with(b"RhubarbPi Studio simulator\x03"));
        // Between cycles, the block is told that it listens.
        let mut mem = vec![0u8; (DB_START + 8) as usize];
        let end = std::time::Instant::now() + Duration::from_secs(3);
        while mem[(M_START + 512 + 32) as usize] == 0 && std::time::Instant::now() < end {
            sim.serve(&egui::Context::default(), &mut mem, true);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(mem[(M_START + 512 + 32) as usize], 1);
    }
}
