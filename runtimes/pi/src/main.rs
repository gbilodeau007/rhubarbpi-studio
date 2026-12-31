//! RhubarbPi Studio runtime for the Raspberry Pi.
//!
//! Runs the downloaded PLC program in real time, drives the GPIOs, and listens on TCP
//! for the IDE. The program is stored on disk and restarts after a reboot in the state
//! it was left (RUN or STOP).

mod panel;
mod profinet;

use plc_link::frame::{encode, Decoder};
use plc_link::server::{AfterReply, Config, FirmwareUpdate, Server, Storage};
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
  --serial PATH   device of the serial port (TX GPIO14, RX GPIO15; default
                  /dev/serial0). With --no-gpio, serial ports work only if given.
  --name NAME     PLC name shown on the operational panel (default: the host name)
  --panel-port N  port of the operational panel (default 7880)
  --panel-bind A  address the panel listens on (default 127.0.0.1: this Pi only).
                  With 0.0.0.0, anyone on the network can press RUN and STOP.
  --no-panel      no operational panel
  -h, --help      show this help

Instead of running the PLC:
  --install       install this program as a service that starts at boot, with the
                  panel opening on the Pi's desktop (run with sudo); the service gets
                  the other options given
  --show-panel    open the panel of the running runtime in a window
";

static START: OnceLock<Instant> = OnceLock::new();

/// Version of this runtime, as the IDE and the operational panel show it.
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn clock() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

fn log(msg: &str) {
    let t = clock() / 1000;
    eprintln!("[{:>6}.{:03}] {msg}", t / 1000, t % 1000);
    panel::message(msg);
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
    /// The project the program was made from: the program's checksum, then the project.
    fn source(&self) -> PathBuf {
        self.dir.join("project.src")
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
    fn max_source(&self) -> u32 {
        16 * 1024 * 1024
    }
    fn load_source(&mut self) -> Option<(u32, Vec<u8>)> {
        let mut data = std::fs::read(self.source()).ok()?;
        let id = u32::from_le_bytes(data.get(..4)?.try_into().ok()?);
        data.drain(..4);
        Some((id, data))
    }
    fn save_source(&mut self, program: u32, source: &[u8]) -> Result<(), String> {
        let data = [&program.to_le_bytes(), source].concat();
        self.write_atomic(&self.source(), &data).map_err(|e| format!("{}: {e}", self.source().display()))
    }
    fn erase_source(&mut self) {
        let _ = std::fs::remove_file(self.source());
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
    leds: Option<LedThread>,
    serial: SerialPort,
}

/// The serial port of a TPO_Serial: the Pi's UART, or a device given on the command line.
#[derive(Default)]
struct SerialPort {
    path: Option<String>,
    uart: Option<(u8, rppal::uart::Uart)>,
}

impl SerialPort {
    /// Opens the port for the first serial channel in `io`, if there is one.
    fn configure(&mut self, io: &[IoPoint], only_gpio: Option<u8>) {
        use rppal::uart::{Parity, Uart};
        self.uart = None;
        let Some(p) = io.iter().find(|p| matches!(p.kind, IoKind::Serial { .. })) else { return };
        let IoKind::Serial { line, .. } = p.kind else { return };
        if only_gpio.is_some_and(|g| g != p.gpio) {
            log(&format!("GPIO{}: the serial port is on GPIO14 (TX) and GPIO15 (RX)", p.gpio));
            return;
        }
        let Some(path) = &self.path else {
            log("serial port: not opened without hardware (give --serial PATH to use one)");
            return;
        };
        let parity = match line.parity {
            1 => Parity::Odd,
            2 => Parity::Even,
            _ => Parity::None,
        };
        let opened = Uart::with_path(path, line.baud, parity, line.data_bits, line.stop_bits).and_then(|mut u| {
            u.set_read_mode(0, Duration::ZERO)?;
            u.set_write_mode(true)?;
            Ok(u)
        });
        match opened {
            Ok(u) => {
                log(&format!("serial port {path}: {} baud, {}{}{}", line.baud, line.data_bits, ["N", "O", "E"][line.parity as usize % 3], line.stop_bits));
                self.uart = Some((p.gpio, u));
            }
            Err(e) => log(&format!("serial port {path}: {e}")),
        }
    }

    fn read(&mut self, gpio: u8, buf: &mut [u8]) -> Option<usize> {
        match &mut self.uart {
            Some((g, u)) if *g == gpio => u.read(buf).ok(),
            _ => Some(0),
        }
    }

    fn write(&mut self, gpio: u8, bytes: &[u8]) -> bool {
        match &mut self.uart {
            // Only when the kernel buffer has room for all of it, so writing never waits long.
            Some((g, u)) if *g == gpio => {
                if u.output_len().unwrap_or(0) + bytes.len() > 2048 {
                    return false;
                }
                let _ = u.write(bytes);
                true
            }
            _ => true,
        }
    }
}

/// SPI bit rate for NeoPixels: three SPI bits per LED bit gives WS2812's 800 kHz.
const LED_SPI_HZ: u32 = 2_400_000;

/// A NeoPixel frame as SPI bytes: each LED bit becomes 110 (one) or 100 (zero), then
/// ~300 µs low to latch.
fn ws2812_spi(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + bytes.len() * 3 + 90);
    out.push(0);
    for &b in bytes {
        let mut bits: u32 = 0;
        for i in (0..8).rev() {
            bits = (bits << 3) | if b >> i & 1 == 1 { 0b110 } else { 0b100 };
        }
        out.extend_from_slice(&bits.to_be_bytes()[1..]);
    }
    out.resize(out.len() + 90, 0);
    out
}

/// Sends NeoPixel frames on SPI0 (MOSI = GPIO10) from its own thread, so a long string
/// does not hold up the scan.
struct LedThread {
    tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    /// The last frame handed to the thread.
    last: Vec<u8>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl LedThread {
    fn start() -> Option<LedThread> {
        use rppal::spi::{Bus, Mode, SlaveSelect, Spi};
        let mut spi = match Spi::new(Bus::Spi0, SlaveSelect::Ss0, LED_SPI_HZ, Mode::Mode0) {
            Ok(s) => s,
            Err(e) => {
                log(&format!("NeoPixel: SPI0 not available ({e}); enable SPI with raspi-config"));
                return None;
            }
        };
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
        let handle = std::thread::Builder::new()
            .name("leds".into())
            .spawn(move || {
                for frame in rx {
                    if let Err(e) = spi.write(&ws2812_spi(&frame)) {
                        log(&format!("NeoPixel: {e}"));
                    }
                }
            })
            .ok()?;
        Some(LedThread { tx: Some(tx), last: Vec::new(), handle: Some(handle) })
    }

    fn write(&mut self, bytes: &[u8]) {
        let Some(tx) = &self.tx else { return };
        if bytes.is_empty() {
            // STOP: all off, and wait for room so it is not lost.
            if self.last.iter().any(|b| *b != 0) {
                self.last.fill(0);
                let _ = tx.send(self.last.clone());
            }
        } else if bytes != self.last && tx.try_send(bytes.to_vec()).is_ok() {
            // When the thread is still busy the next scan tries again.
            self.last = bytes.to_vec();
        }
    }
}

impl Drop for LedThread {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl PiGpio {
    fn open(serial: Option<String>) -> PiGpio {
        let serial = SerialPort { path: Some(serial.unwrap_or_else(|| "/dev/serial0".into())), uart: None };
        match rppal::gpio::Gpio::new() {
            Ok(g) => PiGpio { gpio: Some(g), serial, ..Default::default() },
            Err(e) => {
                log(&format!("GPIO not available ({e}); running without I/O"));
                PiGpio { serial, ..Default::default() }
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
        self.leds = None;
        if self.gpio.is_some() && io.iter().any(|p| p.kind == IoKind::NeoPixel && p.gpio == 10) {
            self.leds = LedThread::start();
        }
        self.serial.configure(io, Some(14));
        let Some(g) = &self.gpio else { return };
        for p in io {
            if p.kind == IoKind::NeoPixel {
                if p.gpio != 10 {
                    log(&format!("GPIO{}: NeoPixel strings need GPIO10 (SPI0 MOSI)", p.gpio));
                }
                continue;
            }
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
                IoKind::NeoPixel | IoKind::Serial { .. } => {}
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

    fn write_pixels(&mut self, gpio: u8, bytes: &[u8]) {
        if let (10, Some(l)) = (gpio, &mut self.leds) {
            l.write(bytes);
        }
    }

    fn serial_read(&mut self, gpio: u8, buf: &mut [u8]) -> Option<usize> {
        self.serial.read(gpio, buf)
    }

    fn serial_write(&mut self, gpio: u8, bytes: &[u8]) -> bool {
        self.serial.write(gpio, bytes)
    }
}

/// Without hardware: keeps the output values, reads inputs as off. Steppers count
/// their steps as if they had moved.
#[derive(Default)]
struct NoGpio {
    fast: Option<FastThread>,
    serial: SerialPort,
}

impl Gpio for NoGpio {
    fn configure(&mut self, io: &[IoPoint]) {
        self.fast = None;
        self.fast = FastThread::start(io, None);
        self.serial.configure(io, None);
    }
    fn serial_read(&mut self, gpio: u8, buf: &mut [u8]) -> Option<usize> {
        self.serial.read(gpio, buf)
    }
    fn serial_write(&mut self, gpio: u8, bytes: &[u8]) -> bool {
        self.serial.write(gpio, bytes)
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
    serial: Option<String>,
    name: Option<String>,
    panel: bool,
    panel_port: u16,
    panel_bind: String,
    action: Action,
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Run,
    Install,
    ShowPanel,
}

fn parse_args() -> Result<Args, String> {
    let default_dir = if is_root() {
        PathBuf::from("/var/lib/plc-runtime")
    } else {
        std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".local/share/plc-runtime")
    };
    let mut a = Args {
        port: plc_link::TCP_PORT,
        bind: "0.0.0.0".into(),
        data: default_dir,
        no_gpio: false,
        serial: None,
        name: None,
        panel: true,
        panel_port: panel::DEFAULT_PORT,
        panel_bind: "127.0.0.1".into(),
        action: Action::Run,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--port" => a.port = val("--port")?.parse().map_err(|_| "invalid --port")?,
            "--bind" => a.bind = val("--bind")?,
            "--data" => a.data = PathBuf::from(val("--data")?),
            "--no-gpio" => a.no_gpio = true,
            "--serial" => a.serial = Some(val("--serial")?),
            "--name" => a.name = Some(val("--name")?),
            "--panel-port" => a.panel_port = val("--panel-port")?.parse().map_err(|_| "invalid --panel-port")?,
            "--panel-bind" => a.panel_bind = val("--panel-bind")?,
            "--no-panel" => a.panel = false,
            "--install" => a.action = Action::Install,
            "--show-panel" => a.action = Action::ShowPanel,
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}\n\n{USAGE}")),
        }
    }
    Ok(a)
}

/// Whether the kernel says the system clock is synchronised (by NTP: chrony,
/// systemd-timesyncd …), from adjtimex without changing anything.
fn system_clock_synced() -> bool {
    // SAFETY: adjtimex with modes = 0 only reads the kernel's clock state into `tx`.
    let mut tx: libc::timex = unsafe { std::mem::zeroed() };
    let state = unsafe { libc::adjtimex(&mut tx) };
    state >= 0 && state != libc::TIME_ERROR && tx.status & libc::STA_UNSYNC == 0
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
        runtime: format!("RhubarbPi Studio runtime {} for Raspberry Pi", VERSION),
        max_image: 16 * 1024 * 1024,
        max_mem: 64 * 1024 * 1024,
        clock,
        budget: plc_vm::plc::DEFAULT_BUDGET,
        sample_capacity: 10_000,
        firmware: FirmwareUpdate::Replace { install: install_runtime, max_size: 64 * 1024 * 1024 },
    };
    let _ = EXE.set(std::env::current_exe()?);
    let server = Arc::new(Mutex::new(Server::new(hw, Files { dir: args.data.clone() }, cfg)));
    let listener = TcpListener::bind((args.bind.as_str(), args.port))?;
    log(&format!("listening on {}:{}; program stored in {}", args.bind, args.port, args.data.display()));

    if args.panel {
        let (server, bind, port) = (server.clone(), args.panel_bind.clone(), args.panel_port);
        let info = panel::Info::new(args.name.clone(), args.port);
        std::thread::Builder::new().name("panel".into()).spawn(move || panel::serve(server, bind, port, info))?;
    }
    {
        let (server, bind) = (server.clone(), args.bind.clone());
        std::thread::Builder::new().name("web".into()).spawn(move || web_server(server, bind))?;
    }
    {
        let (server, bind, pki) = (server.clone(), args.bind.clone(), args.data.join("opcua-pki"));
        std::thread::Builder::new().name("opcua".into()).spawn(move || opcua_server(server, bind, pki))?;
    }
    {
        let (server, bind) = (server.clone(), args.bind.clone());
        std::thread::Builder::new().name("modbus".into()).spawn(move || modbus(server, bind))?;
    }
    {
        let server = server.clone();
        std::thread::Builder::new().name("modbus-rtu".into()).spawn(move || modbus_rtu(server))?;
    }
    {
        let server = server.clone();
        std::thread::Builder::new().name("logix".into()).spawn(move || logix(server))?;
    }
    {
        let (server, bind) = (server.clone(), args.bind.clone());
        std::thread::Builder::new().name("enip".into()).spawn(move || enip_adapter(server, bind))?;
    }
    {
        let (server, dir) = (server.clone(), args.data.join("csv"));
        std::thread::Builder::new().name("csv".into()).spawn(move || csv_files(server, dir))?;
    }
    {
        let server = server.clone();
        std::thread::Builder::new().name("profinet".into()).spawn(move || profinet_controller(server))?;
    }

    {
        let server = server.clone();
        std::thread::Builder::new().name("pn-device".into()).spawn(move || profinet_device(server))?;
    }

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
            // The date and time tags follow the system clock while NTP keeps it in step
            // (network time). Without that (no network, or a clock only restored from the
            // last shutdown), the program's SET_CLOCK or the IDE sets them.
            if let Ok(unix) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                let ms = unix.as_millis() as i64;
                if ms >= plc_vm::stdfb::CLOCK_SET_AFTER_MS && system_clock_synced() {
                    s.set_network_clock(ms, 60_000);
                }
            }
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
                let (answer, after) = {
                    let mut s = server.lock().unwrap();
                    let a = s.handle(&payload);
                    for e in s.events.drain(..) {
                        log(&e);
                    }
                    (a, s.take_after_reply())
                };
                if stream.write_all(&encode(&answer)).is_err() {
                    return;
                }
                if after == Some(AfterReply::Restart) {
                    let _ = stream.flush();
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    restart();
                }
            }
        }
    }
    log(&format!("{peer} disconnected"));
}

// ---- Runtime update from the IDE ------------------------------------------------

/// This program's path, as it was started (an update replaces the file).
static EXE: OnceLock<PathBuf> = OnceLock::new();

/// ELF machine numbers of the CPUs the runtime is built for.
fn elf_machine_name(m: u16) -> &'static str {
    match m {
        40 => "32-bit ARM (armv7)",
        183 => "64-bit ARM (aarch64)",
        62 => "x86_64",
        _ => "another CPU",
    }
}

/// Checks a new runtime program sent by the IDE and puts it in place of this one.
fn install_runtime(bytes: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if bytes.len() < 64 || !bytes.starts_with(b"\x7fELF") {
        return Err("this is not a Raspberry Pi runtime (not a Linux program)".into());
    }
    let machine = u16::from_le_bytes([bytes[18], bytes[19]]);
    let here = match std::env::consts::ARCH {
        "aarch64" => 183,
        "arm" => 40,
        "x86_64" => 62,
        _ => 0,
    };
    if machine != here {
        return Err(format!(
            "this runtime is built for {}, but this device runs {} programs: pick the {} file",
            elf_machine_name(machine),
            elf_machine_name(here),
            if here == 183 { "aarch64" } else { "armv7" }
        ));
    }
    if !bytes.windows(24).any(|w| w == b"RhubarbPi Studio runtime") {
        return Err("this program is not a RhubarbPi Studio runtime".into());
    }
    let exe = EXE.get().ok_or("the runtime's own path is unknown")?;
    let name = exe.file_name().ok_or("the runtime's own path is unknown")?.to_string_lossy();
    let tmp = exe.with_file_name(format!(".{name}.new"));
    let why = |e: std::io::Error| format!("could not write {}: {e} (run the runtime as root, or make its folder writable)", exe.display());
    {
        let mut f = std::fs::File::create(&tmp).map_err(why)?;
        f.write_all(bytes).map_err(why)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o755)).map_err(why)?;
        f.sync_all().map_err(why)?;
    }
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::remove_file(&tmp);
        return Err(why(e));
    }
    log(&format!("new runtime written to {} ({} bytes)", exe.display(), bytes.len()));
    Ok(())
}

/// Starts the (new) runtime program in place of this process, with the same arguments.
fn restart() -> ! {
    use std::os::unix::process::CommandExt;
    let exe = EXE.get().cloned().unwrap_or_else(|| PathBuf::from("/proc/self/exe"));
    log(&format!("restarting {}", exe.display()));
    let e = std::process::Command::new(&exe).args(std::env::args_os().skip(1)).exec();
    log(&format!("restart failed: {e}"));
    std::process::exit(1);
}

// ---- Web server (TPO_WebServer) -------------------------------------------------

/// Most web connections handled at once.
const MAX_WEB_CONNECTIONS: usize = 16;

/// Serves the page of the program's TPO_WebServer, on the port its program sets,
/// and tells the program whether the Pi is on the network.
fn web_server<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>, bind: String) {
    use std::sync::atomic::AtomicUsize;
    let open = Arc::new(AtomicUsize::new(0));
    let mut listener: Option<(u16, TcpListener)> = None;
    let mut failed: Option<u16> = None;
    let mut next_check = Instant::now();
    loop {
        if Instant::now() >= next_check {
            next_check = Instant::now() + Duration::from_secs(2);
            let want = server.lock().unwrap().web().map(|w| w.port);
            if want != listener.as_ref().map(|l| l.0) {
                if let Some((port, _)) = listener.take() {
                    log(&format!("web server on port {port} stopped"));
                }
                if let Some(port) = want {
                    match TcpListener::bind((bind.as_str(), port)).and_then(|l| l.set_nonblocking(true).map(|_| l)) {
                        Ok(l) => {
                            log(&format!("web server listening on {bind}:{port}"));
                            listener = Some((port, l));
                            failed = None;
                        }
                        Err(e) if failed != Some(port) => {
                            let hint = if port < 1024 { " (ports below 1024 need root)" } else { "" };
                            log(&format!("web server: cannot listen on port {port}: {e}{hint}"));
                            failed = Some(port);
                        }
                        Err(_) => {}
                    }
                } else {
                    failed = None;
                }
            }
            let ip = local_ipv4();
            server.lock().unwrap().set_network(listener.is_some() && ip.is_some(), ip.map_or(0, u32::from));
        }
        let Some((_, l)) = &listener else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        match l.accept() {
            Ok((stream, _)) if open.load(Ordering::Relaxed) < MAX_WEB_CONNECTIONS => {
                let (server, open) = (server.clone(), open.clone());
                open.fetch_add(1, Ordering::Relaxed);
                std::thread::spawn(move || {
                    web_connection(stream, &server);
                    open.fetch_sub(1, Ordering::Relaxed);
                });
            }
            Ok(_) => {} // Too many: dropped, the browser retries.
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                log(&format!("web server: accept: {e}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

fn web_connection<G: Gpio>(mut stream: TcpStream, server: &Mutex<Server<G, Files>>) {
    let _ = stream.set_nonblocking(false);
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
    // Answered between two cycles: the scan loop holds the lock while it runs one.
    let answer = server.lock().unwrap().web_request(&buf[..len]);
    let _ = stream.write_all(&answer);
}

// ---- OPC UA server (TPO_OPCUA) --------------------------------------------------

/// Time between two exchanges of values with the OPC UA server.
const OPCUA_PERIOD: Duration = Duration::from_millis(50);

/// Runs the OPC UA server of the program's TPO_OPCUA, restarted for each new
/// program: every 50 ms it puts the values clients wrote into the PLC and
/// publishes the PLC's values. Certificates are kept in `pki`.
fn opcua_server<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>, bind: String, pki: PathBuf) {
    // The program the server runs for (image checksum), and the bridge.
    let mut running: Option<(u32, plc_opcua::Bridge)> = None;
    // A program whose server could not start, and when to try again.
    let mut failed: Option<(u32, Instant)> = None;
    let mut next_net = Instant::now();
    loop {
        std::thread::sleep(OPCUA_PERIOD);
        let writes = running.as_ref().map(|(_, b)| b.take_writes()).unwrap_or_default();
        let (x, wanted) = {
            let mut s = server.lock().unwrap();
            let x = s.opcua_exchange(&writes);
            let id = s.opcua().map(|(id, _, _)| id);
            let wanted = if id != running.as_ref().map(|r| r.0) {
                s.opcua().map(|(id, name, cfg)| (id, name.to_string(), cfg.clone()))
            } else {
                None
            };
            // Not a new program, nor none: keep the server.
            (x, if id == running.as_ref().map(|r| r.0) { Err(()) } else { Ok(wanted) })
        };
        if let Ok(wanted) = wanted {
            if let Some((id, b)) = running.take() {
                drop(b);
                log(&format!("OPC UA server stopped (program {id:08X} replaced)"));
            }
            if let Some((id, name, cfg)) = wanted
                && failed.is_none_or(|(fid, at)| fid != id || at.elapsed() > Duration::from_secs(10))
            {
                let opts = plc_opcua::Options { host: bind.clone(), port: None, pki_dir: pki.clone(), plc_name: name };
                match plc_opcua::Bridge::start(&cfg, &opts) {
                    Ok(b) => {
                        log(&format!("OPC UA server listening at {} ({} tags)", b.url, cfg.tags.len()));
                        failed = None;
                        running = Some((id, b));
                    }
                    Err(e) => {
                        if failed.is_none_or(|(fid, _)| fid != id) {
                            log(&format!("OPC UA server: {e}"));
                        }
                        failed = Some((id, Instant::now()));
                    }
                }
            }
        }
        if let (Some((_, b)), Some((_, x))) = (&running, &x) {
            b.publish(&x.values, x.accepting);
        }
        if Instant::now() >= next_net {
            next_net = Instant::now() + Duration::from_secs(2);
            let up = match &running {
                Some((_, b)) => match b.status() {
                    Ok(()) => true,
                    Err(e) => {
                        log(&format!("OPC UA server stopped: {e}"));
                        running = None;
                        false
                    }
                },
                None => false,
            };
            let ip = local_ipv4();
            server.lock().unwrap().set_opcua_network(up && ip.is_some(), ip.map_or(0, u32::from));
        }
    }
}

// ---- Modbus TCP (TPO_ModbusServer, TPO_ModbusClient) -----------------------------

/// Runs the Profinet IO controller of the loaded program, restarted for each new
/// program, and exchanges the devices' data with the process images between cycles.
fn profinet_controller<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>) {
    let mut bridge: Option<profinet::Bridge> = None;
    // The program the controller could not start for, and when it last tried.
    let mut failed: Option<(u32, Instant)> = None;
    // When the IDE's view of the devices was last brought up to date.
    let mut reported = Instant::now();
    loop {
        let id = server.lock().unwrap().profinet().map(|(id, _)| id);
        if bridge.as_ref().is_some_and(|b| Some(b.id) != id) {
            bridge.take().unwrap().stop();
            log("Profinet controller stopped");
        }
        if bridge.is_none()
            && let Some(id) = id
            && failed.is_none_or(|(f, at)| f != id || at.elapsed() >= Duration::from_secs(10))
        {
            let cfg = server.lock().unwrap().profinet().map(|(_, c)| c.clone());
            if let Some(cfg) = cfg {
                match profinet::open_network(&cfg).and_then(|net| profinet::Bridge::start(id, &cfg, net)) {
                    Ok(b) => {
                        log(&format!("Profinet controller on {} ({} devices)", cfg.interface, cfg.devices.len()));
                        failed = None;
                        bridge = Some(b);
                    }
                    Err(e) => {
                        if failed.is_none_or(|(f, _)| f != id) {
                            log(&format!("Profinet controller: {e} (trying again every 10 s)"));
                        }
                        server.lock().unwrap().set_profinet_status(id, profinet::all_offline(&cfg, &format!("controller not started: {e}")));
                        failed = Some((id, Instant::now()));
                    }
                }
            }
        }
        match &mut bridge {
            Some(b) => {
                // Taken between two cycles: the scan loop holds the lock while it runs one.
                server.lock().unwrap().profinet_exchange(b.id, |mem, running| b.exchange(mem, running));
                b.supervise(|m| log(&m));
                if reported.elapsed() >= Duration::from_millis(250) {
                    reported = Instant::now();
                    let list = b.status();
                    server.lock().unwrap().set_profinet_status(b.id, list);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            None => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// The PLC as the Modbus and EtherNet/IP threads reach it: the memory of one program, between cycles.
struct PiPlc<G: Gpio> {
    server: Arc<Mutex<Server<G, Files>>>,
    /// The program's image checksum: once it is replaced, requests get no PLC.
    id: u32,
}

impl<G: Gpio> Clone for PiPlc<G> {
    fn clone(&self) -> Self {
        PiPlc { server: self.server.clone(), id: self.id }
    }
}

impl<G: Gpio + Send + 'static> plc_modbus::Plc for PiPlc<G> {
    fn with<R: Send + 'static>(&self, f: impl FnOnce(&mut [u8], bool) -> R + Send + 'static) -> Option<R> {
        // Taken between two cycles: the scan loop holds the lock while it runs one.
        self.server.lock().ok()?.with_memory(self.id, f)
    }
}

/// Runs the Modbus server and clients of the loaded program, restarted for each new
/// program, and tells the server block whether it listens.
fn modbus<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>, bind: String) {
    use plc_vm::modbus::ModbusServer;
    // The program the objects run for (image checksum).
    let mut current: Option<u32> = None;
    let mut wanted: Option<ModbusServer> = None;
    let mut listening: Option<plc_modbus::Server> = None;
    let mut failed: Option<Instant> = None;
    let mut clients: Vec<plc_modbus::Client> = Vec::new();
    let mut next_net = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let (id, srv, cls) = match server.lock().unwrap().modbus() {
            Some((id, s, c)) => (Some(id), s.cloned(), c.to_vec()),
            None => (None, None, Vec::new()),
        };
        if id != current {
            if listening.take().is_some() {
                log("Modbus server stopped (program replaced)");
            }
            if !clients.is_empty() {
                clients.clear();
                log("Modbus clients stopped (program replaced)");
            }
            current = id;
            wanted = srv;
            failed = None;
            if let Some(id) = id {
                for (i, c) in cls.into_iter().enumerate() {
                    let what = format!("Modbus client {} ({}, {} jobs)", i + 1, c.host, c.jobs.len());
                    log(&format!("{what} started"));
                    let line: plc_modbus::Log = Arc::new(move |m: &str| log(&format!("{what}: {m}")));
                    clients.push(plc_modbus::Client::start(c, PiPlc { server: server.clone(), id }, line));
                }
            }
        }
        let (Some(id), Some(cfg)) = (current, &wanted) else { continue };
        if listening.is_none() && failed.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            match plc_modbus::Server::start(&bind, cfg.port, cfg.clone(), PiPlc { server: server.clone(), id }) {
                Ok(s) => {
                    log(&format!("Modbus server listening on {bind}:{} ({} holding registers)", cfg.port, cfg.holding_registers()));
                    listening = Some(s);
                    failed = None;
                    next_net = Instant::now();
                }
                Err(e) => {
                    if failed.is_none() {
                        let hint = if cfg.port < 1024 && !is_root() { " (ports below 1024 need root)" } else { "" };
                        log(&format!("Modbus server: {e}{hint}"));
                    }
                    failed = Some(Instant::now());
                }
            }
        }
        if Instant::now() >= next_net {
            next_net = Instant::now() + Duration::from_secs(1);
            let ip = local_ipv4();
            let up = listening.is_some() && ip.is_some();
            let cfg = cfg.clone();
            server.lock().unwrap().with_memory(id, |mem, _| plc_vm::modbus::server_network(mem, &cfg, up, ip.map_or(0, u32::from)));
        }
    }
}

/// Runs the Modbus RTU masters and slaves of the loaded program, restarted for each new
/// program. Each has its own thread and serial port.
fn modbus_rtu<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>) {
    use plc_modbus::rtu::Worker;
    let mut current: Option<u32> = None;
    let mut workers: Vec<Worker> = Vec::new();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let (id, masters, slaves) = match server.lock().unwrap().rtu() {
            Some((id, ..)) if Some(id) == current => continue,
            Some((id, m, s)) => (Some(id), m.to_vec(), s.to_vec()),
            None => (None, Vec::new(), Vec::new()),
        };
        // Not under the lock: the threads need it to finish.
        if !workers.is_empty() {
            workers.clear();
            log("Modbus RTU stopped (program replaced)");
        }
        current = id;
        let Some(id) = id else { continue };
        let plc = PiPlc { server: server.clone(), id };
        for m in masters {
            let what = format!("Modbus RTU master ({} jobs)", m.jobs.len());
            workers.push(Worker::master(m, plc.clone(), Arc::new(move |l: &str| log(&format!("{what}: {l}")))));
        }
        for s in slaves {
            workers.push(Worker::slave(s, plc.clone(), Arc::new(|l: &str| log(&format!("Modbus RTU slave: {l}")))));
        }
    }
}

/// Runs the EtherNet/IP clients of the loaded program, restarted for each new program.
fn logix<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>) {
    let mut current: Option<u32> = None;
    let mut clients: Vec<plc_logix::Client> = Vec::new();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let (id, wanted) = match server.lock().unwrap().logix() {
            Some((id, _)) if Some(id) == current => continue,
            Some((id, c)) => (Some(id), c.to_vec()),
            None => (None, Vec::new()),
        };
        // Not under the lock: the threads need it to finish.
        if !clients.is_empty() {
            clients.clear();
            log("EtherNet/IP clients stopped (program replaced)");
        }
        current = id;
        let Some(id) = id else { continue };
        for (i, c) in wanted.into_iter().enumerate() {
            let what = format!("EtherNet/IP client {} ({}, {} jobs)", i + 1, c.host, c.jobs.len());
            log(&format!("{what} started"));
            let line: plc_modbus::Log = Arc::new(move |m: &str| log(&format!("{what}: {m}")));
            clients.push(plc_logix::Client::start(c, PiPlc { server: server.clone(), id }, line));
        }
    }
}

/// Runs the EtherNet/IP adapter of the loaded program, restarted for each new program.
fn enip_adapter<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>, bind: String) {
    use plc_logix::adapter::{cip::Identity, Server as Adapter, PORTS};
    let host = bind.parse().unwrap_or(std::net::Ipv4Addr::UNSPECIFIED);
    let version = |i: usize| env!("CARGO_PKG_VERSION").split('.').nth(i).and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
    // Major revision 1 for good: a controller's keying compares it.
    let identity = Identity { serial: device_serial(), name: "RhubarbPi Studio PLC".into(), revision: (1, version(1).max(1)) };
    let mut current: Option<u32> = None;
    let mut wanted = None;
    let mut running: Option<Adapter> = None;
    let mut failed: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let (id, cfg) = match server.lock().unwrap().enip() {
            Some((id, a)) => (Some(id), a.cloned()),
            None => (None, None),
        };
        if id != current {
            // Not under the lock: the threads need it to finish.
            if running.take().is_some() {
                log("EtherNet/IP adapter stopped (program replaced)");
            }
            (current, wanted, failed) = (id, cfg, None);
        }
        let (Some(id), Some(cfg)) = (current, &wanted) else { continue };
        if running.is_some() || failed.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
            continue;
        }
        let line: plc_modbus::Log = Arc::new(|m: &str| log(&format!("EtherNet/IP adapter: {m}")));
        match Adapter::start(host, PORTS, cfg.clone(), identity.clone(), PiPlc { server: server.clone(), id }, line) {
            Ok(a) => {
                log(&format!("EtherNet/IP adapter listening on {host}:{} ({} bytes to the controller, {} from it)", PORTS.tcp, cfg.send.1, cfg.recv.1));
                running = Some(a);
            }
            Err(e) => {
                if failed.is_none() {
                    log(&format!("EtherNet/IP adapter: {e}"));
                }
                failed = Some(Instant::now());
            }
        }
    }
}

/// Runs the PLC as a PROFINET device, if the loaded program has a TPO_Profinet, and moves
/// its data between two cycles.
fn profinet_device<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>) {
    use plc_vm::pndev::{self, error, Net, Received};
    let version = |i: usize| env!("CARGO_PKG_VERSION").split('.').nth(i).and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
    let version = (version(0), version(1), version(2));
    let mut current: Option<u32> = None;
    let mut cfg: Option<pndev::Device> = None;
    let mut running: Option<profinet::PnDevice> = None;
    // Why it doesn't run.
    let mut problem = error::NONE;
    let mut next_try = Instant::now();
    let mut checked = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(if running.is_some() { 2 } else { 200 }));
        let id = server.lock().unwrap().pn_device().map(|(id, _)| id);
        if id != current {
            if running.take().is_some() {
                log("PROFINET device stopped (program replaced)");
            }
            cfg = server.lock().unwrap().pn_device().filter(|(i, _)| Some(*i) == id).and_then(|(_, d)| d.cloned());
            (current, problem, next_try) = (id, error::NONE, Instant::now());
            if cfg.as_ref().is_some_and(|c| !c.has_ids()) {
                log("PROFINET device: not started, its vendor ID and device ID are not set in the project");
                problem = error::NO_IDS;
            }
        }
        let (Some(id), Some(c)) = (current, &cfg) else { continue };
        if running.as_ref().is_some_and(|_| checked.elapsed() >= Duration::from_secs(5)) {
            checked = Instant::now();
            if !running.as_ref().is_some_and(|d| d.still_there()) {
                running = None;
                problem = error::NETWORK;
                log(&format!("PROFINET device: the address of {} has changed; starting again", c.interface));
            }
        }
        if running.is_none() && c.has_ids() && Instant::now() >= next_try {
            match profinet::open_device(c, device_serial().to_string(), version) {
                Ok(d) => {
                    log(&format!("PROFINET device '{}' on {} ({}), {} bytes to the controller, {} from it", c.station_name, c.interface, d.ip(), c.send.len, c.recv.len));
                    problem = error::NONE;
                    checked = Instant::now();
                    running = Some(d);
                }
                Err(e) => {
                    if problem != error::NETWORK {
                        log(&format!("PROFINET device: {e} (trying again every 10 s)"));
                    }
                    problem = error::NETWORK;
                    next_try = Instant::now() + Duration::from_secs(10);
                }
            }
        }
        let (net, received) = running.as_ref().map_or((Net { error: problem, ..Net::default() }, Received::Nothing), |d| d.received());
        // Taken between two cycles: the scan loop holds the lock while it runs one.
        let want = server.lock().unwrap().with_memory(id, |mem, run| pndev::exchange(mem, c, run, net, received));
        if let Some(d) = &running {
            if let Some(w) = want {
                d.want(w);
            }
            for l in d.log() {
                log(&format!("PROFINET device: {l}"));
            }
        }
    }
}

/// A number that stays the same on this device and differs on others.
fn device_serial() -> u32 {
    let id = ["/proc/device-tree/serial-number", "/etc/machine-id"].iter().find_map(|f| std::fs::read(f).ok().filter(|b| !b.is_empty()));
    plc_vm::image::crc32(&id.unwrap_or_default())
}

/// Carries out the file requests of the program's CSV objects, one after the other. The
/// PLC runs on meanwhile: it is only held to fetch the requests and to give the results.
fn csv_files<G: Gpio + Send + 'static>(server: Arc<Mutex<Server<G, Files>>>, dir: PathBuf) {
    let store = plc_csv::Store::new(dir);
    let mut current: Option<u32> = None;
    let mut objects = Vec::new();
    // The last error of each object, logged once.
    let mut errors: Vec<Option<String>> = Vec::new();
    loop {
        let id = {
            let s = server.lock().unwrap();
            let id = s.csv().map(|(id, _)| id);
            if id != current {
                current = id;
                objects = s.csv().map(|(_, o)| o.to_vec()).unwrap_or_default();
                errors = vec![None; objects.len()];
            }
            id
        };
        let Some(id) = id.filter(|_| !objects.is_empty()) else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };
        let taken = server.lock().unwrap().csv_take(id);
        for (run, job) in taken.into_iter().flat_map(|(run, jobs)| jobs.into_iter().map(move |j| (run, j))) {
            let o = &objects[job.object];
            let r = store.run(o, &job);
            server.lock().unwrap().csv_finish(id, run, job.object, job.request, &r);
            let error = (r.status != 0).then(|| {
                let name = plc_csv::file_name(o, &job).unwrap_or_else(|_| "?".into());
                format!("CSV file {name}: {} (16#{:X})", plc_vm::csv::status_text(r.status), r.status)
            });
            if error != errors[job.object] {
                if let Some(e) = &error {
                    log(e);
                }
                errors[job.object] = error;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The Pi's IPv4 address on the network (the one of the default route), if it has one.
fn local_ipv4() -> Option<std::net::Ipv4Addr> {
    // Connecting a UDP socket sends nothing; it only picks the route and the local address.
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(a) if !a.is_unspecified() => Some(a),
        _ => None,
    }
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
    let done = match args.action {
        Action::Run => None,
        Action::Install if !is_root() => Some(Err("--install needs root: run it with sudo".to_string())),
        Action::Install if !args.panel => Some(Err("--install sets up the panel; leave out --no-panel".to_string())),
        Action::Install => {
            let options: Vec<String> = std::env::args().skip(1).filter(|a| a != "--install").collect();
            Some(panel::install(&options, &args.panel_bind, args.panel_port))
        }
        Action::ShowPanel => Some(panel::show(&args.panel_bind, args.panel_port)),
    };
    if let Some(r) = done {
        if let Err(e) = r {
            eprintln!("plc-runtime: {e}");
            std::process::exit(1);
        }
        return;
    }
    let r = if args.no_gpio {
        serve(NoGpio { serial: SerialPort { path: args.serial.clone(), uart: None }, ..Default::default() }, &args)
    } else {
        serve(PiGpio::open(args.serial.clone()), &args)
    };
    if let Err(e) = r {
        eprintln!("plc-runtime: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ws2812_bits_on_spi() {
        let out = super::ws2812_spi(&[0x80, 0x01]);
        // Leading low byte, 3 bytes per LED byte, then the latch.
        assert_eq!(out.len(), 1 + 6 + 90);
        // 1 then seven 0s: 110 100 100 100 100 100 100 100
        assert_eq!(&out[1..4], &[0b1101_0010, 0b0100_1001, 0b0010_0100]);
        // seven 0s then 1: 100 100 100 100 100 100 100 110
        assert_eq!(&out[4..7], &[0b1001_0010, 0b0100_1001, 0b0010_0110]);
        assert!(out[7..].iter().all(|b| *b == 0));
    }
}
