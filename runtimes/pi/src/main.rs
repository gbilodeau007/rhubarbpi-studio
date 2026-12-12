//! RhubarbPi Studio runtime for the Raspberry Pi.
//!
//! Runs the downloaded PLC program in real time, drives the GPIOs, and listens on TCP
//! for the IDE. The program is stored on disk and restarts after a reboot in the state
//! it was left (RUN or STOP).

use plc_link::frame::{encode, Decoder};
use plc_link::server::{Config, Server, Storage};
use plc_vm::image::{Family, IoKind, IoPoint, Pull};
use plc_vm::runtime::Gpio;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const USAGE: &str = "\
RhubarbPi Studio runtime for Raspberry Pi

Usage: plc-runtime [options]

Options:
  --port N        TCP port to listen on (default 7878)
  --bind ADDR     address to listen on (default 0.0.0.0, all interfaces)
  --data DIR      where the program is stored
                  (default /var/lib/plc-runtime as root, else ~/.local/share/plc-runtime)
  --no-gpio       do not touch the GPIOs (for testing on any Linux machine)
  -h, --help      show this help
";

static START: OnceLock<Instant> = OnceLock::new();

fn clock() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

fn log(msg: &str) {
    let t = clock() / 1000;
    eprintln!("[{:>6}.{:03}] {msg}", t / 1000, t % 1000);
}

// ---- Storage ----------------------------------------------------------------------

struct Files {
    dir: PathBuf,
}

impl Files {
    fn image(&self) -> PathBuf {
        self.dir.join("program.plci")
    }
    fn run_flag(&self) -> PathBuf {
        self.dir.join("run")
    }
    fn write_atomic(&self, path: &PathBuf, data: &[u8]) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = path.with_extension("tmp");
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    }
}

impl Storage for Files {
    fn load(&mut self) -> Option<Vec<u8>> {
        std::fs::read(self.image()).ok()
    }
    fn save(&mut self, image: &[u8]) -> Result<(), String> {
        self.write_atomic(&self.image(), image).map_err(|e| format!("{}: {e}", self.image().display()))
    }
    fn erase(&mut self) {
        let _ = std::fs::remove_file(self.image());
    }
    fn run_on_boot(&mut self) -> bool {
        self.run_flag().exists()
    }
    fn set_run_on_boot(&mut self, run: bool) {
        let r = if run { self.write_atomic(&self.run_flag(), b"1") } else { std::fs::remove_file(self.run_flag()).or(Ok(())) };
        if let Err(e) = r {
            log(&format!("cannot store the RUN flag: {e}"));
        }
    }
}

// ---- Fast I/O ----------------------------------------------------------------------

/// Encoder counts and stepper targets, shared with the fast I/O thread.
static FAST: plc_vm::hsio::Shared = plc_vm::hsio::Shared::new();

/// A thread that counts encoders and makes step pulses, outside the PLC scan. It
/// spins on one core for as long as the program has encoders or steppers.
struct FastThread {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl FastThread {
    /// Starts the thread for the program's encoders and steppers, if it has any.
    /// Without `gpio`, steppers still count their steps (for testing).
    fn start(io: &[IoPoint], gpio: Option<&rppal::gpio::Gpio>) -> Option<FastThread> {
        use plc_vm::hsio::{KIND_ENCODER, KIND_STEPPER};
        let chans: Vec<(u8, u8, u8)> = io
            .iter()
            .filter_map(|p| match p.kind {
                IoKind::Encoder { b } => Some((KIND_ENCODER, p.gpio, b)),
                IoKind::Stepper { dir, .. } => Some((KIND_STEPPER, p.gpio, dir)),
                _ => None,
            })
            .collect();
        FAST.configure(chans.iter().copied());
        if chans.is_empty() {
            return None;
        }
        let mut inputs = HashMap::new();
        let mut outputs = HashMap::new();
        if let Some(g) = gpio {
            for &(kind, a, b) in &chans {
                for n in [a, b] {
                    match g.get(n) {
                        Ok(pin) if kind == KIND_ENCODER => {
                            inputs.insert(n, pin.into_input_pullup());
                        }
                        Ok(pin) => {
                            outputs.insert(n, pin.into_output_low());
                        }
                        Err(e) => log(&format!("GPIO{n}: {e}")),
                    }
                }
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("fast-io".into())
            .spawn(move || {
                let mut fl = plc_vm::hsio::FastLoop::new();
                while !flag.load(Ordering::Relaxed) {
                    fl.poll(
                        &FAST,
                        clock(),
                        |g| inputs.get(&g).is_some_and(|p: &rppal::gpio::InputPin| p.is_high()),
                        |g, on| {
                            if let Some(p) = outputs.get_mut(&g) {
                                if on { p.set_high() } else { p.set_low() }
                            }
                        },
                    );
                    std::thread::yield_now();
                }
            })
            .ok()?;
        Some(FastThread { stop, handle: Some(handle) })
    }
}

impl Drop for FastThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// ---- GPIO -------------------------------------------------------------------------

#[derive(Default)]
struct PiGpio {
    gpio: Option<rppal::gpio::Gpio>,
    inputs: HashMap<u8, rppal::gpio::InputPin>,
    outputs: HashMap<u8, rppal::gpio::OutputPin>,
    /// PWM pins and their frequency; software PWM, so any pin works.
    pwm: HashMap<u8, (rppal::gpio::OutputPin, f64, u16)>,
    fast: Option<FastThread>,
}

impl PiGpio {
    fn open() -> PiGpio {
        match rppal::gpio::Gpio::new() {
            Ok(g) => PiGpio { gpio: Some(g), ..Default::default() },
            Err(e) => {
                log(&format!("GPIO not available ({e}); running without I/O"));
                PiGpio::default()
            }
        }
    }
}

impl Gpio for PiGpio {
    fn configure(&mut self, io: &[IoPoint]) {
        // Dropping the pins returns them to inputs.
        self.inputs.clear();
        self.outputs.clear();
        self.pwm.clear();
        self.fast = None;
        self.fast = FastThread::start(io, self.gpio.as_ref());
        let Some(g) = &self.gpio else { return };
        for p in io {
            let pin = match g.get(p.gpio) {
                Ok(pin) => pin,
                Err(e) => {
                    log(&format!("GPIO{}: {e}", p.gpio));
                    continue;
                }
            };
            match p.kind {
                IoKind::DigitalIn { pull, .. } => {
                    let pin = match pull {
                        Pull::None => pin.into_input(),
                        Pull::Up => pin.into_input_pullup(),
                        Pull::Down => pin.into_input_pulldown(),
                    };
                    self.inputs.insert(p.gpio, pin);
                }
                IoKind::DigitalOut => {
                    self.outputs.insert(p.gpio, pin.into_output_low());
                }
                IoKind::PwmOut { freq_hz } => {
                    self.pwm.insert(p.gpio, (pin.into_output_low(), freq_hz.max(1) as f64, u16::MAX));
                }
                IoKind::ServoOut => {
                    self.pwm.insert(p.gpio, (pin.into_output_low(), plc_vm::runtime::SERVO_FREQ_HZ as f64, u16::MAX));
                }
                IoKind::AnalogIn => log(&format!("GPIO{}: the Raspberry Pi has no analog inputs", p.gpio)),
                // Owned by the fast I/O thread.
                IoKind::Encoder { .. } | IoKind::Stepper { .. } => {}
            }
        }
    }

    fn read(&mut self, gpio: u8) -> bool {
        self.inputs.get(&gpio).is_some_and(|p| p.is_high())
    }

    fn read_analog(&mut self, _: u8) -> u16 {
        0
    }

    fn write(&mut self, gpio: u8, on: bool) {
        if let Some(p) = self.outputs.get_mut(&gpio) {
            if on { p.set_high() } else { p.set_low() }
        }
    }

    fn write_pwm(&mut self, gpio: u8, duty: u16) {
        if let Some((p, freq, last)) = self.pwm.get_mut(&gpio) {
            if *last == duty {
                return;
            }
            *last = duty;
            let d = duty as f64 / plc_vm::runtime::ANALOG_FULL_SCALE as f64;
            let r = if duty == 0 {
                p.clear_pwm().map(|_| p.set_low())
            } else {
                p.set_pwm_frequency(*freq, d)
            };
            if let Err(e) = r {
                log(&format!("GPIO{gpio} PWM: {e}"));
            }
        }
    }

    fn read_count(&mut self, gpio: u8) -> i32 {
        FAST.count(gpio)
    }

    fn write_stepper(&mut self, gpio: u8, target: i32, speed: u32) {
        FAST.set_stepper(gpio, target, speed);
    }
}

/// Without hardware: keeps the output values, reads inputs as off. Steppers count
/// their steps as if they had moved.
#[derive(Default)]
struct NoGpio {
    fast: Option<FastThread>,
}

impl Gpio for NoGpio {
    fn configure(&mut self, io: &[IoPoint]) {
        self.fast = None;
        self.fast = FastThread::start(io, None);
    }
    fn read_count(&mut self, gpio: u8) -> i32 {
        FAST.count(gpio)
    }
    fn write_stepper(&mut self, gpio: u8, target: i32, speed: u32) {
        FAST.set_stepper(gpio, target, speed);
    }
    fn read(&mut self, _: u8) -> bool {
        false
    }
    fn read_analog(&mut self, _: u8) -> u16 {
        0
    }
    fn write(&mut self, _: u8, _: bool) {}
    fn write_pwm(&mut self, _: u8, _: u16) {}
}

// ---- Main -------------------------------------------------------------------------

struct Args {
    port: u16,
    bind: String,
    data: PathBuf,
    no_gpio: bool,
}

fn parse_args() -> Result<Args, String> {
    let default_dir = if is_root() {
        PathBuf::from("/var/lib/plc-runtime")
    } else {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".local/share/plc-runtime")
    };
    let mut a = Args { port: plc_link::TCP_PORT, bind: "0.0.0.0".into(), data: default_dir, no_gpio: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--port" => a.port = val("--port")?.parse().map_err(|_| "invalid --port")?,
            "--bind" => a.bind = val("--bind")?,
            "--data" => a.data = PathBuf::from(val("--data")?),
            "--no-gpio" => a.no_gpio = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    Ok(a)
}

/// Whether we run as root, from /proc (no libc dependency).
fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).map(|l| l.split_whitespace().nth(1) == Some("0")))
        .unwrap_or(false)
}

fn serve<G: Gpio + Send + 'static>(hw: G, args: &Args) -> std::io::Result<()> {
    let cfg = Config {
        family: Family::RaspberryPi,
        runtime: format!("RhubarbPi Studio runtime {} for Raspberry Pi", env!("CARGO_PKG_VERSION")),
        max_image: 16 * 1024 * 1024,
        max_mem: 64 * 1024 * 1024,
        clock,
        budget: plc_vm::plc::DEFAULT_BUDGET,
        sample_capacity: 10_000,
    };
    let server = Arc::new(Mutex::new(Server::new(hw, Files { dir: args.data.clone() }, cfg)));
    let listener = TcpListener::bind((args.bind.as_str(), args.port))?;
    log(&format!("listening on {}:{}; program stored in {}", args.bind, args.port, args.data.display()));

    {
        let server = server.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                match conn {
                    Ok(stream) => {
                        let server = server.clone();
                        std::thread::spawn(move || connection(stream, server));
                    }
                    Err(e) => log(&format!("accept: {e}")),
                }
            }
        });
    }

    // The scan loop.
    loop {
        let next = {
            let mut s = server.lock().unwrap();
            let next = s.poll();
            for e in s.events.drain(..) {
                log(&e);
            }
            next
        };
        let now = (clock() / 1000) as i64;
        if next > now {
            std::thread::sleep(Duration::from_millis((next - now).min(100) as u64));
        }
    }
}

fn connection<G: Gpio>(mut stream: TcpStream, server: Arc<Mutex<Server<G, Files>>>) {
    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    log(&format!("{peer} connected"));
    let _ = stream.set_nodelay(true);
    let mut dec = Decoder::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if let Some(payload) = dec.push(b) {
                let answer = {
                    let mut s = server.lock().unwrap();
                    let a = s.handle(&payload);
                    for e in s.events.drain(..) {
                        log(&e);
                    }
                    a
                };
                if stream.write_all(&encode(&answer)).is_err() {
                    return;
                }
            }
        }
    }
    log(&format!("{peer} disconnected"));
}

fn main() {
    clock();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let r = if args.no_gpio { serve(NoGpio::default(), &args) } else { serve(PiGpio::open(), &args) };
    if let Err(e) = r {
        eprintln!("plc-runtime: {e}");
        std::process::exit(1);
    }
}
