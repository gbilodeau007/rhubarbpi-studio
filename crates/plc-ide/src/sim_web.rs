//! The simulated PLC's web server: serves the page of a TPO_WebServer on this
//! computer (127.0.0.1), so it can be tried in a browser before downloading.
//!
//! A listener thread takes the connections and reads each request; the simulator
//! answers them between cycles (see [`SimWeb::serve`]), as a device does.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A request and where its answer goes.
type Job = (Vec<u8>, Sender<Vec<u8>>);

pub struct SimWeb {
    pub server: plc_vm::web::WebServer,
    /// Where the page is, or why it isn't served.
    pub url: Result<String, String>,
    jobs: Option<Receiver<Job>>,
    /// To wake the UI when a request comes in while nothing else repaints.
    ctx: Arc<Mutex<Option<egui::Context>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Ports tried after the configured one, which may need root (80) or be in use.
const FALLBACK_PORTS: std::ops::RangeInclusive<u16> = 8080..=8089;

impl SimWeb {
    pub fn start(server: plc_vm::web::WebServer) -> SimWeb {
        let mut web = SimWeb { server, url: Err(String::new()), jobs: None, ctx: Default::default(), stop: Default::default(), thread: None };
        let ports = std::iter::once(web.server.port).chain(FALLBACK_PORTS.filter(|p| *p != web.server.port));
        let mut last_err = String::new();
        let listener = ports.into_iter().find_map(|port| match TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => Some(l),
            Err(e) => {
                last_err = format!("port {port}: {e}");
                None
            }
        });
        let Some(listener) = listener else {
            web.url = Err(format!("no free port to serve the page on ({last_err})"));
            return web;
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(web.server.port);
        web.url = Ok(if port == 80 { "http://127.0.0.1/".to_string() } else { format!("http://127.0.0.1:{port}/") });
        let _ = listener.set_nonblocking(true);
        let (tx, rx) = channel::<Job>();
        web.jobs = Some(rx);
        let (stop, ctx) = (web.stop.clone(), web.ctx.clone());
        web.thread = std::thread::Builder::new()
            .name("sim-web".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (tx, ctx) = (tx.clone(), ctx.clone());
                            std::thread::spawn(move || connection(stream, tx, ctx));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                        Err(_) => std::thread::sleep(Duration::from_millis(200)),
                    }
                }
            })
            .ok();
        web
    }

    /// Answers the requests that came in. Call between cycles.
    pub fn serve(&mut self, ctx: &egui::Context, mem: &mut [u8], name: &str, running: bool, now: i64) {
        if let Ok(mut c) = self.ctx.lock()
            && c.is_none()
        {
            *c = Some(ctx.clone());
        }
        let Some(jobs) = &self.jobs else { return };
        for (req, reply) in jobs.try_iter().take(32) {
            let answer = plc_vm::web::handle(&self.server, plc_vm::web::Plc { mem, name, running, now }, &req);
            let _ = reply.send(answer);
        }
    }
}

impl Drop for SimWeb {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn connection(mut stream: TcpStream, jobs: Sender<Job>, ctx: Arc<Mutex<Option<egui::Context>>>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let len = loop {
        if let Some(n) = plc_vm::web::request_len(&buf) {
            break n;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    buf.truncate(len);
    let (tx, rx) = channel();
    if jobs.send((buf, tx)).is_err() {
        return;
    }
    if let Ok(Some(c)) = ctx.lock().map(|c| c.clone()) {
        c.request_repaint();
    }
    if let Ok(answer) = rx.recv_timeout(Duration::from_secs(3)) {
        let _ = stream.write_all(&answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_the_page_on_localhost() {
        let tag = plc_vm::web::WebTag { name: "Speed".into(), type_name: "Int".into(), ty: plc_vm::Ty::I16, addr: 8 * 16, writable: true };
        let server = plc_vm::web::WebServer { addr: 0, port: 80, pin: 0, ssid: String::new(), password: String::new(), tags: vec![tag], fixed_ip: None };
        let mut web = SimWeb::start(server);
        let url = web.url.clone().unwrap();
        let port: u16 = url.trim_end_matches('/').rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(80);
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"POST /api/write HTTP/1.1\r\nContent-Length: 18\r\n\r\ntag=Speed&value=-7").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });
        let ctx = egui::Context::default();
        let mut mem = vec![0u8; 64];
        mem[0] = 1; // Enable
        let t0 = std::time::Instant::now();
        while !client.is_finished() && t0.elapsed() < Duration::from_secs(5) {
            web.serve(&ctx, &mut mem, "t", true, 0);
            std::thread::sleep(Duration::from_millis(5));
        }
        let out = client.join().unwrap();
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");
        assert_eq!(i16::from_le_bytes([mem[16], mem[17]]), -7);
    }
}
