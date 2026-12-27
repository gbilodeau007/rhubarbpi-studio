//! The simulated PLC's Modbus objects. The server of a TPO_ModbusServer listens on
//! this computer (127.0.0.1); the clients of TPO_ModbusClients connect from this
//! computer to their servers, which may be real devices on the network. So do the
//! EtherNet/IP clients of TPO_LogixClients.
//!
//! Their threads reach the PLC memory through a queue that the simulator works
//! off between cycles ([`SimModbus::serve`]), as a device does.

use plc_vm::logix::LogixClient;
use plc_vm::modbus::{ModbusClient, ModbusServer};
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

pub struct SimModbus {
    /// The server's settings, and where it listens or why it doesn't.
    pub server: Option<(ModbusServer, Result<plc_modbus::Server, String>)>,
    pub clients: Vec<SimClient>,
    jobs: Option<Receiver<Job>>,
    wake: Wake,
}

impl SimModbus {
    pub fn start(server: Option<ModbusServer>, clients: Vec<ModbusClient>, logix: Vec<LogixClient>) -> SimModbus {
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
        // The last message of a client, and where it writes it.
        let line = || {
            let last = Arc::new(Mutex::new("starting…".to_string()));
            let l = last.clone();
            let log: plc_modbus::Log = Arc::new(move |m: &str| {
                if let Ok(mut s) = l.lock() {
                    *s = m.to_string();
                }
            });
            (last, log)
        };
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
        SimModbus { server, clients, jobs: Some(rx), wake }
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
        self.clients.clear();
        self.server = None;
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
        let sim = SimModbus::start(Some(cfg), Vec::new(), Vec::new());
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
}
