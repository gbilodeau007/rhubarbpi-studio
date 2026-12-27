//! The operational panel: a page the runtime serves for the Pi's own screen, with the
//! PLC's name, address, type and program, RUN and STOP, and the runtime's messages.
//!
//! It is part of the runtime program, so it is loaded, updated and started with it.
//! `--install` makes the Pi's desktop open it in a window (`--show-panel`).

use crate::{local_ipv4, log, Files};
use plc_link::msg::{PlcState, Request, Response, Status};
use plc_link::server::Server;
use plc_vm::runtime::Gpio;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_PORT: u16 = 7880;
const PAGE: &str = include_str!("panel.html");
/// Messages kept for the panel.
const MAX_MESSAGES: usize = 200;
const MAX_CONNECTIONS: usize = 16;

// ---- Messages -------------------------------------------------------------------

struct Messages {
    /// Number of the next message.
    next: u64,
    /// Unix time (ms) and text.
    list: VecDeque<(u64, String)>,
}

static MESSAGES: Mutex<Messages> = Mutex::new(Messages { next: 0, list: VecDeque::new() });

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Keeps a line of the runtime's log for the panel.
pub fn message(text: &str) {
    let mut m = MESSAGES.lock().unwrap_or_else(|e| e.into_inner());
    m.next += 1;
    m.list.push_back((unix_ms(), text.into()));
    if m.list.len() > MAX_MESSAGES {
        m.list.pop_front();
    }
}

// ---- Server ---------------------------------------------------------------------

/// What the panel shows about this PLC that doesn't change while it runs.
pub struct Info {
    pub name: String,
    pub kind: String,
    /// Version of this runtime program.
    pub version: &'static str,
    /// The port the IDE connects to.
    pub plc_port: u16,
    /// Tells the page that the runtime restarted, so its messages start over.
    pub boot: u64,
}

impl Info {
    pub fn new(name: Option<String>, plc_port: u16) -> Info {
        let read = |p: &str| std::fs::read_to_string(p).ok().map(|s| s.trim_matches(['\0', '\n', ' ']).to_string()).filter(|s| !s.is_empty());
        Info {
            name: name.or_else(|| read("/proc/sys/kernel/hostname")).unwrap_or_else(|| "PLC".into()),
            // e.g. "Raspberry Pi 5 Model B Rev 1.0"
            kind: read("/proc/device-tree/model").unwrap_or_else(|| format!("Linux computer ({})", std::env::consts::ARCH)),
            version: crate::VERSION,
            plc_port,
            boot: unix_ms(),
        }
    }
}

/// Serves the panel. The PLC runs on without it if the port is taken.
pub fn serve<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>, bind: String, port: u16, info: Info) {
    let mut told = false;
    let listener = loop {
        match TcpListener::bind((bind.as_str(), port)) {
            Ok(l) => break l,
            Err(e) => {
                if !told {
                    log(&format!("operational panel: cannot listen on {bind}:{port}: {e} (trying again every 10 s)"));
                    told = true;
                }
                std::thread::sleep(Duration::from_secs(10));
            }
        }
    };
    log(&format!("operational panel at {}", url(&bind, port)));
    let (info, open) = (Arc::new(info), Arc::new(AtomicUsize::new(0)));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        if open.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            continue;
        }
        let (server, info, open) = (server.clone(), info.clone(), open.clone());
        open.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            connection(stream, &server, &info);
            open.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

fn connection<G: Gpio>(mut stream: TcpStream, server: &Mutex<Server<G, Files>>, info: &Info) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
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
    let head = String::from_utf8_lossy(&buf[..len]);
    let (status, kind, body) = match route(&head) {
        Route::Page => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
        Route::Status { boot, since } => {
            let status = server.lock().unwrap().status();
            ("200 OK", "application/json", status_json(&status, info, if boot == info.boot { since } else { 0 }))
        }
        Route::Command(run) => match command(&mut server.lock().unwrap(), run) {
            Ok(()) => ("200 OK", "text/plain; charset=utf-8", String::new()),
            Err(e) => ("409 Conflict", "text/plain; charset=utf-8", e),
        },
        Route::Refused(status) => (status, "text/plain; charset=utf-8", status.to_string()),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// RUN (a warm restart, as after power-on) or STOP.
fn command<G: Gpio>(s: &mut Server<G, Files>, run: bool) -> Result<(), String> {
    // A second RUN must not restart a program that is running.
    if run && s.status().state == PlcState::Run {
        return Ok(());
    }
    log(if run { "RUN pressed on the operational panel" } else { "STOP pressed on the operational panel" });
    let r = s.request(if run { Request::Start { warm: true } } else { Request::Stop });
    for e in s.events.drain(..) {
        log(&e);
    }
    match r {
        Response::Error(e) => {
            log(&e);
            Err(e)
        }
        _ => Ok(()),
    }
}

#[derive(Debug, PartialEq)]
enum Route {
    Page,
    Status { boot: u64, since: u64 },
    /// RUN (true) or STOP.
    Command(bool),
    Refused(&'static str),
}

fn route(head: &str) -> Route {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let headers: Vec<(&str, &str)> = lines.take_while(|l| !l.is_empty()).filter_map(|l| l.split_once(':')).collect();
    let header = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim());
    // A web site open in the same browser must not reach the PLC through a host name
    // of its own that points here.
    if !header("host").is_some_and(own_host) {
        return Route::Refused("403 Forbidden");
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let number = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    match (method, path) {
        ("GET", "/") => Route::Page,
        ("GET", "/api/status") => Route::Status { boot: number("boot"), since: number("since") },
        // Other sites can't send this header without asking first, which is never granted.
        ("POST", "/api/run" | "/api/stop") if header("x-panel").is_none() => Route::Refused("403 Forbidden"),
        ("POST", "/api/run") => Route::Command(true),
        ("POST", "/api/stop") => Route::Command(false),
        _ => Route::Refused("404 Not Found"),
    }
}

/// Whether a Host header names this Pi: an IP address, localhost, or a local name.
fn own_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    };
    name.parse::<IpAddr>().is_ok() || name.eq_ignore_ascii_case("localhost") || name.to_ascii_lowercase().ends_with(".local")
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The panel's data, with the messages numbered `since` and later.
fn status_json(s: &Status, info: &Info, since: u64) -> String {
    let state = match s.state {
        PlcState::NoProgram => "none",
        PlcState::Stop => "stop",
        PlcState::Run => "run",
    };
    let address = local_ipv4().map(|ip| format!("{ip}:{}", info.plc_port)).unwrap_or_default();
    let m = MESSAGES.lock().unwrap_or_else(|e| e.into_inner());
    let first = m.next - m.list.len() as u64;
    let messages: Vec<String> =
        m.list.iter().skip(since.saturating_sub(first) as usize).map(|(t, text)| format!("{{\"t\":{t},\"text\":{}}}", quote(text))).collect();
    format!(
        "{{\"boot\":{},\"next\":{},\"name\":{},\"address\":{},\"type\":{},\"version\":{},\"state\":\"{state}\",\"program\":{},\"fault\":{},\"messages\":[{}]}}",
        info.boot,
        m.next,
        quote(&info.name),
        quote(&address),
        quote(&info.kind),
        quote(info.version),
        quote(s.program.as_ref().map_or("", |p| &p.name)),
        quote(s.fault.as_ref().map_or("", |f| &f.text)),
        messages.join(",")
    )
}

// ---- Window on the Pi's screen ----------------------------------------------------

/// The panel's address, as seen from this Pi.
fn url(bind: &str, port: u16) -> String {
    match bind.parse::<IpAddr>() {
        Ok(ip) if ip.is_unspecified() => format!("http://127.0.0.1:{port}/"),
        Ok(IpAddr::V6(ip)) => format!("http://[{ip}]:{port}/"),
        _ => format!("http://{bind}:{port}/"),
    }
}

/// Opens the panel in a browser window, once the runtime answers.
pub fn show(bind: &str, port: u16) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let url = url(bind, port);
    let addr = url.trim_start_matches("http://").trim_end_matches('/').to_string();
    let start = Instant::now();
    while TcpStream::connect(&addr).is_err() {
        if start.elapsed() > Duration::from_secs(120) {
            return Err(format!("no operational panel at {url}: is the runtime started?"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    // A plain window without address bar where the browser can do that (Chromium, on
    // Raspberry Pi OS), else an ordinary browser window.
    let app = format!("--app={url}");
    let chromium = [app.as_str(), "--window-size=480,680", "--no-first-run", "--password-store=basic"];
    let window = ["--new-window", url.as_str()];
    let plain = [url.as_str()];
    let browsers: [(&str, &[&str]); 5] =
        [("chromium", &chromium), ("chromium-browser", &chromium), ("google-chrome", &chromium), ("firefox", &window), ("xdg-open", &plain)];
    for (program, args) in browsers {
        let e = Command::new(program).args(args).exec();
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("{program}: {e}"));
        }
    }
    Err(format!("no web browser found; install one (sudo apt install chromium), or open {url}"))
}

// ---- Installation -----------------------------------------------------------------

const PROGRAM: &str = "/usr/local/bin/plc-runtime";
const UNIT: &str = "/etc/systemd/system/plc-runtime.service";

/// An argument as systemd unit files and desktop entries write it.
fn exec_arg(a: &str) -> String {
    if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=,@".contains(c)) {
        return a.into();
    }
    let mut out = String::from("\"");
    for c in a.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out + "\""
}

fn unit_file(args: &[String]) -> String {
    let exec: Vec<String> = std::iter::once(PROGRAM.to_string()).chain(args.iter().map(|a| exec_arg(a))).collect();
    format!(
        "[Unit]\nDescription=RhubarbPi Studio PLC runtime\nAfter=network.target\n\n[Service]\nExecStart={}\nRestart=always\nRestartSec=2\n\n[Install]\nWantedBy=multi-user.target\n",
        exec.join(" ")
    )
}

fn desktop_file(bind: &str, port: u16) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=RhubarbPi panel\nComment=PLC state, RUN and STOP, and messages\nExec={PROGRAM} --show-panel --panel-bind {} --panel-port {port}\nIcon=utilities-system-monitor\nTerminal=false\nCategories=Utility;\n",
        exec_arg(bind)
    )
}

/// Installs this program as a service started at boot, and the panel's window in the
/// desktop's autostart and menu. `args` are the options the service gets.
pub fn install(args: &[String], bind: &str, port: u16) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let why = |p: &str| {
        let p = p.to_string();
        move |e: std::io::Error| format!("{p}: {e}")
    };
    let me = std::env::current_exe().map_err(why("this program"))?;
    let mut restart = false;
    if std::fs::canonicalize(PROGRAM).ok() != Some(me.clone()) {
        // Renamed into place: the old one may be running.
        let tmp = format!("{PROGRAM}.new");
        std::fs::create_dir_all("/usr/local/bin").map_err(why("/usr/local/bin"))?;
        std::fs::copy(&me, &tmp).map_err(why(&tmp))?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(why(&tmp))?;
        std::fs::rename(&tmp, PROGRAM).map_err(why(PROGRAM))?;
        println!("installed {PROGRAM}");
        restart = true;
    }
    if Path::new(UNIT).exists() {
        println!("kept {UNIT} as it is");
        if !args.is_empty() {
            println!("  (to change the runtime's options, edit its ExecStart line)");
        }
    } else {
        std::fs::write(UNIT, unit_file(args)).map_err(why(UNIT))?;
        println!("installed {UNIT}");
        restart = true;
    }
    for dir in ["/etc/xdg/autostart", "/usr/local/share/applications"] {
        let file = format!("{dir}/rhubarbpi-panel.desktop");
        std::fs::create_dir_all(dir).map_err(why(dir))?;
        std::fs::write(&file, desktop_file(bind, port)).map_err(why(&file))?;
        println!("installed {file}");
    }
    let systemctl = |a: &[&str]| match Command::new("systemctl").args(a).status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("systemctl {}: {s}", a.join(" "))),
        Err(e) => Err(format!("systemctl: {e}")),
    };
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "plc-runtime"])?;
    // Without a new program or unit, a PLC that is running is left alone.
    systemctl(&[if restart { "restart" } else { "start" }, "plc-runtime"])?;
    println!("the runtime is started, and starts at every boot");
    match open_on_desktop(bind, port) {
        true => println!("opening the panel on the desktop"),
        false => println!("the panel opens at the next desktop login, or now with: plc-runtime --show-panel"),
    }
    Ok(())
}

/// Opens the panel's window for the user who ran sudo, if they are logged in to the
/// Pi's desktop.
fn open_on_desktop(bind: &str, port: u16) -> bool {
    use std::os::unix::process::CommandExt;
    let (Ok(user), Ok(uid)) = (std::env::var("SUDO_USER"), std::env::var("SUDO_UID")) else { return false };
    if uid == "0" {
        return false;
    }
    let home = std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|p| p.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.first() == Some(&user.as_str())).and_then(|f| f.get(5).map(PathBuf::from)));
    let Some(home) = home else { return false };
    let runtime_dir = format!("/run/user/{uid}");
    let wayland = std::fs::read_dir(&runtime_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("wayland-") && !n.ends_with(".lock"));
    let x11 = Path::new("/tmp/.X11-unix/X0").exists() && home.join(".Xauthority").exists();
    if wayland.is_none() && !x11 {
        return false;
    }
    let mut c = Command::new("runuser");
    c.args(["-u", &user, "--", PROGRAM, "--show-panel", "--panel-bind", bind, "--panel-port", &port.to_string()]);
    c.env("HOME", &home).env("USER", &user).env("LOGNAME", &user).env("XDG_RUNTIME_DIR", &runtime_dir).env("DISPLAY", ":0");
    c.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={runtime_dir}/bus")).current_dir(&home);
    if let Some(w) = wayland {
        c.env("WAYLAND_DISPLAY", w);
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_link::msg::ProgramInfo;

    fn req(first: &str, headers: &str) -> Route {
        route(&format!("{first} HTTP/1.1\r\n{headers}\r\n"))
    }

    #[test]
    fn routes() {
        let host = "Host: 127.0.0.1:7880\r\n";
        assert_eq!(req("GET /", host), Route::Page);
        assert_eq!(req("GET /api/status?boot=5&since=12", host), Route::Status { boot: 5, since: 12 });
        assert_eq!(req("POST /api/run", "host: raspberrypi.local\r\nx-panel: 1\r\n"), Route::Command(true));
        assert_eq!(req("POST /api/stop", "Host: [::1]:7880\r\nX-Panel: 1\r\n"), Route::Command(false));
        assert_eq!(req("GET /api/run", "Host: localhost\r\nX-Panel: 1\r\n"), Route::Refused("404 Not Found"));
    }

    #[test]
    fn other_sites_cannot_command_the_plc() {
        assert_eq!(req("POST /api/run", "Host: 127.0.0.1:7880\r\n"), Route::Refused("403 Forbidden"));
        assert_eq!(req("POST /api/run", "Host: evil.example:7880\r\nX-Panel: 1\r\n"), Route::Refused("403 Forbidden"));
        assert_eq!(req("GET /api/status", ""), Route::Refused("403 Forbidden"));
        // A header hidden in the body doesn't count.
        assert_eq!(req("POST /api/stop", "Host: localhost\r\n\r\nX-Panel: 1\r\n"), Route::Refused("403 Forbidden"));
    }

    #[test]
    fn status_names_the_program_and_quotes_it() {
        let s = Status {
            state: PlcState::Run,
            program: Some(ProgramInfo { name: "Pump \"A\"\n".into(), id: 1 }),
            fault: None,
            cycle_count: 0,
            overruns: 0,
            cycle_us: 0,
            max_cycle_us: 0,
            uptime_ms: 0,
        };
        let info = Info { name: "PLC_1".into(), kind: "Raspberry Pi 5".into(), version: "1.2.3", plc_port: 7878, boot: 9 };
        let j = status_json(&s, &info, 0);
        assert!(j.contains(r#""name":"PLC_1""#) && j.contains(r#""state":"run""#), "{j}");
        assert!(j.contains(r#""version":"1.2.3""#), "{j}");
        assert!(j.contains(r#""program":"Pump \"A\"\u000a""#), "{j}");
    }

    #[test]
    fn installed_files() {
        let unit = unit_file(&["--name".into(), "Line 1 50%".into(), "--port".into(), "7900".into()]);
        assert!(unit.contains("ExecStart=/usr/local/bin/plc-runtime --name \"Line 1 50%%\" --port 7900\n"), "{unit}");
        assert!(desktop_file("127.0.0.1", 7880).contains("--show-panel --panel-bind 127.0.0.1 --panel-port 7880\n"));
        assert_eq!(url("0.0.0.0", 7880), "http://127.0.0.1:7880/");
        assert_eq!(url("10.0.0.5", 80), "http://10.0.0.5:80/");
    }
}
