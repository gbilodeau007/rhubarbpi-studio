//! The simulated PLC's OPC UA server: serves the tags of a TPO_OPCUA on this
//! computer (127.0.0.1), so a client such as UaExpert or pi_opcua_client can be
//! tried before downloading.
//!
//! The server starts in the background (its certificate takes a few seconds the
//! first time); the simulator exchanges values with it between cycles
//! ([`SimOpcUa::exchange`]), as a device does.

use plc_vm::opcua::OpcUaServer;
use std::sync::{Arc, Mutex};

/// Ports tried after the configured one, when it is taken.
const FALLBACK_PORTS: std::ops::RangeInclusive<u16> = 4841..=4849;

enum State {
    Starting,
    Running(Box<plc_opcua::Bridge>),
    Failed(String),
}

pub struct SimOpcUa {
    pub server: OpcUaServer,
    state: Arc<Mutex<State>>,
}

impl SimOpcUa {
    pub fn start(server: OpcUaServer, plc_name: &str) -> SimOpcUa {
        let state = Arc::new(Mutex::new(State::Starting));
        let (cfg, st) = (server.clone(), state.clone());
        let pki_dir = pki_dir();
        let plc_name = plc_name.to_string();
        let _ = std::thread::Builder::new().name("sim-opcua".into()).spawn(move || {
            let ports = std::iter::once(cfg.port).chain(FALLBACK_PORTS.filter(|p| *p != cfg.port));
            let mut last = String::new();
            for port in ports {
                let opts = plc_opcua::Options { host: "127.0.0.1".into(), port: Some(port), pki_dir: pki_dir.clone(), plc_name: plc_name.clone() };
                match plc_opcua::Bridge::start(&cfg, &opts) {
                    Ok(b) => {
                        if let Ok(mut s) = st.lock() {
                            // Stopped meanwhile (the simulation was closed): the bridge goes.
                            if matches!(*s, State::Starting) {
                                *s = State::Running(Box::new(b));
                            }
                        }
                        return;
                    }
                    Err(e) if e.contains("cannot listen") => last = e,
                    Err(e) => {
                        last = e;
                        break;
                    }
                }
            }
            if let Ok(mut s) = st.lock() {
                *s = State::Failed(last);
            }
        });
        SimOpcUa { server, state }
    }

    /// The endpoint URL, or why there is none (Ok(None) while starting).
    pub fn url(&self) -> Result<Option<String>, String> {
        match &*self.state.lock().map_err(|_| "poisoned".to_string())? {
            State::Starting => Ok(None),
            State::Running(b) => b.status().map(|()| Some(b.url.clone())),
            State::Failed(e) => Err(e.clone()),
        }
    }

    /// Whether the server runs (for the block's Active output).
    pub fn up(&self) -> bool {
        matches!(self.url(), Ok(Some(_)))
    }

    /// Between cycles: puts the values clients wrote into memory and publishes the
    /// PLC's values.
    pub fn exchange(&self, mem: &mut [u8], running: bool) {
        let Ok(state) = self.state.lock() else { return };
        let State::Running(b) = &*state else { return };
        for (i, v) in b.take_writes() {
            let _ = plc_vm::opcua::write(mem, &self.server, running, i, v);
        }
        let values: Vec<Option<u64>> = (0..self.server.tags.len()).map(|i| plc_vm::opcua::value(mem, &self.server, i)).collect();
        b.publish(&values, running && plc_vm::opcua::enabled(mem, &self.server));
    }
}

impl Drop for SimOpcUa {
    fn drop(&mut self) {
        // Stops the server now, freeing its port for the next program.
        if let Ok(mut s) = self.state.lock() {
            *s = State::Failed("stopped".into());
        }
    }
}

/// Where the simulator keeps its OPC UA certificates.
fn pki_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .or_else(|| std::env::var_os("APPDATA").map(std::path::PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    base.join("rhubarbpi-studio").join("opcua-pki")
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_vm::web::WebTag;

    #[test]
    fn serves_on_the_next_port_when_taken() {
        // Takes a port of the fallback range so the configured one is busy.
        let Ok(busy) = std::net::TcpListener::bind(("127.0.0.1", 4848)) else { return };
        let tag = WebTag { name: "Speed".into(), type_name: "Int".into(), ty: plc_vm::Ty::I16, addr: 8 * 12, writable: true };
        let server = OpcUaServer { addr: 0, port: 4848, security: 0, user: String::new(), password: String::new(), tags: vec![tag] };
        let sim = SimOpcUa::start(server, "Sim test");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let url = loop {
            match sim.url() {
                Ok(Some(u)) => break u,
                Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(50)),
                other => panic!("{other:?}"),
            }
        };
        assert!(url.starts_with("opc.tcp://127.0.0.1:484") && !url.contains(":4848/"), "{url}");
        let mut mem = vec![0u8; 64];
        mem[0] = 1; // Enable
        sim.exchange(&mut mem, true);
        assert!(sim.up());
        drop(sim);
        drop(busy);
    }
}
