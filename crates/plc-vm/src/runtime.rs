//! What a device runtime does around the scan cycle: map GPIOs to the process image,
//! run cycles, and keep outputs safe when the PLC stops. Shared by the Raspberry Pi
//! runtime and the Pico firmware.

use crate::image::{Image, IoKind, IoPoint};
use crate::ops::Ty;
use crate::plc::{Mode, Plc, PlcFault};
use crate::vm::Program;

/// Full scale of an analog value, as on an S7 PLC.
pub const ANALOG_FULL_SCALE: i64 = 27648;

/// Servo outputs run at 50 Hz: a 20 ms period.
pub const SERVO_FREQ_HZ: u32 = 50;
const SERVO_PERIOD_US: i64 = 1_000_000 / SERVO_FREQ_HZ as i64;

/// The PWM duty (0..27648) for a servo pulse of `us` microseconds.
pub fn servo_duty(us: i64) -> u16 {
    (us.clamp(0, SERVO_PERIOD_US) * ANALOG_FULL_SCALE / SERVO_PERIOD_US) as u16
}

/// Access to the board's pins. Pins are configured by [`Gpio::configure`] first.
pub trait Gpio {
    fn configure(&mut self, io: &[IoPoint]);
    fn read(&mut self, gpio: u8) -> bool;
    /// 12-bit ADC reading, 0..=4095.
    fn read_analog(&mut self, gpio: u8) -> u16;
    fn write(&mut self, gpio: u8, on: bool);
    /// Duty cycle 0..=27648.
    fn write_pwm(&mut self, gpio: u8, duty: u16);
    /// An encoder's count, or the steps a stepper has made, by its first pin.
    fn read_count(&mut self, _gpio: u8) -> i32 {
        0
    }
    /// Where a stepper should go (steps) and how fast (steps/s; 0 stops it).
    fn write_stepper(&mut self, _gpio: u8, _target: i32, _speed: u32) {}
    /// LED colours for a NeoPixel string, 3 bytes per LED in wire order. Called every
    /// cycle: implementations send only when it changed. Empty: switch the LEDs off.
    fn write_pixels(&mut self, _gpio: u8, _bytes: &[u8]) {}
    /// Bytes received on the serial port whose TX is `gpio`: how many were put in
    /// `buf` (0 when none are waiting), or None after a parity or framing error.
    fn serial_read(&mut self, _gpio: u8, _buf: &mut [u8]) -> Option<usize> {
        Some(0)
    }
    /// Queues a telegram. False when there is no room for all of it yet: it is offered
    /// again next cycle.
    fn serial_write(&mut self, _gpio: u8, _bytes: &[u8]) -> bool {
        true
    }
}

/// Passes what a serial port received to its TPO_Serial.
pub fn serial_inputs(plc: &mut Plc, p: &IoPoint, hw: &mut impl Gpio, now: i64) {
    let mut buf = [0u8; 64];
    // Bounded, in case a port keeps reporting errors.
    for _ in 0..64 {
        match hw.serial_read(p.gpio, &mut buf) {
            Some(0) => break,
            Some(n) => crate::serial::receive(&mut plc.vm, p, &buf[..n.min(buf.len())], false, now),
            None => crate::serial::receive(&mut plc.vm, p, &[], true, now),
        }
    }
    // Also with nothing new, so a telegram cut off in the middle is noticed.
    crate::serial::receive(&mut plc.vm, p, &[], false, now);
}

/// Sends the telegram a TPO_Serial asked for, if any.
pub fn serial_outputs(plc: &mut Plc, p: &IoPoint, hw: &mut impl Gpio) {
    if let Some(t) = crate::serial::telegram(&plc.vm, p)
        && hw.serial_write(p.gpio, &t)
    {
        crate::serial::sent(&mut plc.vm, p);
    }
}

/// The bytes of a NeoPixel buffer at bit address `addr` in VM memory.
pub fn pixel_bytes(mem: &[u8], addr: u32) -> &[u8] {
    let at = (addr / 8) as usize;
    let Some(h) = mem.get(at..at + 2) else { return &[] };
    let n = (u16::from_le_bytes([h[0], h[1]]) as usize).min(crate::stdfb::NEO_MAX);
    mem.get(at + 4..at + 4 + 3 * n).unwrap_or(&[])
}

/// A Gpio that does nothing: for running a runtime without hardware.
pub struct NoGpio;

impl Gpio for NoGpio {
    fn configure(&mut self, _: &[IoPoint]) {}
    fn read(&mut self, _: u8) -> bool {
        false
    }
    fn read_analog(&mut self, _: u8) -> u16 {
        0
    }
    fn write(&mut self, _: u8, _: bool) {}
    fn write_pwm(&mut self, _: u8, _: u16) {}
}

/// Copies the inputs into the process image.
pub fn read_inputs(plc: &mut Plc, io: &[IoPoint], hw: &mut impl Gpio, now: i64) {
    for p in io {
        match p.kind {
            IoKind::DigitalIn { inverted, .. } => {
                let v = hw.read(p.gpio) != inverted;
                let _ = plc.vm.write(Ty::Bool, p.addr, v as u64);
            }
            IoKind::AnalogIn => {
                let raw = hw.read_analog(p.gpio).min(4095) as i64;
                let v = raw * ANALOG_FULL_SCALE / 4095;
                let _ = plc.vm.write(Ty::I16, p.addr, v as u64);
            }
            IoKind::Encoder { .. } => {
                let _ = plc.vm.write(Ty::I32, p.addr, hw.read_count(p.gpio) as u32 as u64);
            }
            IoKind::Stepper { pos, .. } => {
                let _ = plc.vm.write(Ty::I32, pos, hw.read_count(p.gpio) as u32 as u64);
            }
            IoKind::Serial { .. } => serial_inputs(plc, p, hw, now),
            _ => {}
        }
    }
}

/// Copies the process image outputs to the pins.
pub fn write_outputs(plc: &mut Plc, io: &[IoPoint], hw: &mut impl Gpio) {
    for p in io {
        match p.kind {
            IoKind::DigitalOut => hw.write(p.gpio, plc.vm.read(Ty::Bool, p.addr).unwrap_or(0) != 0),
            IoKind::PwmOut { .. } => {
                let v = plc.vm.read(Ty::I16, p.addr).unwrap_or(0) as i64;
                hw.write_pwm(p.gpio, v.clamp(0, ANALOG_FULL_SCALE) as u16);
            }
            IoKind::ServoOut => {
                let us = plc.vm.read(Ty::I16, p.addr).unwrap_or(0) as i16 as i64;
                hw.write_pwm(p.gpio, servo_duty(us));
            }
            IoKind::Stepper { .. } => {
                let target = plc.vm.read(Ty::I32, p.addr).unwrap_or(0) as i32;
                let speed = plc.vm.read(Ty::I32, p.addr + 32).unwrap_or(0) as i32;
                hw.write_stepper(p.gpio, target, speed.max(0) as u32);
            }
            IoKind::NeoPixel => hw.write_pixels(p.gpio, pixel_bytes(&plc.vm.mem, p.addr)),
            IoKind::Serial { .. } => serial_outputs(plc, p, hw),
            _ => {}
        }
    }
}

/// Switches every output off (on STOP, fault, or before loading a new program).
pub fn outputs_off(io: &[IoPoint], hw: &mut impl Gpio) {
    for p in io {
        match p.kind {
            IoKind::DigitalOut => hw.write(p.gpio, false),
            IoKind::PwmOut { .. } | IoKind::ServoOut => hw.write_pwm(p.gpio, 0),
            IoKind::Stepper { .. } => hw.write_stepper(p.gpio, 0, 0),
            IoKind::NeoPixel => hw.write_pixels(p.gpio, &[]),
            _ => {}
        }
    }
}

/// What [`Runtime::opcua_exchange`] gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpcUaExchange {
    /// Each tag's value as a stack slot (None: unreadable).
    pub values: alloc::vec::Vec<Option<u64>>,
    /// Whether client writes are taken now.
    pub accepting: bool,
    pub results: alloc::vec::Vec<Result<(), crate::opcua::WriteError>>,
}

/// A loaded program and its PLC.
pub struct Runtime {
    pub plc: Plc,
    pub io: alloc::vec::Vec<IoPoint>,
    pub name: alloc::string::String,
    /// Checksum of the loaded image.
    pub id: u32,
    /// Time between cycles, in ms.
    pub period_ms: i64,
    next_cycle: i64,
    /// The program's web server, if it has one.
    pub web: Option<crate::web::WebServer>,
    /// The program's OPC UA server, if it has one.
    pub opcua: Option<crate::opcua::OpcUaServer>,
    /// The program's Modbus server and clients, if it has them.
    pub modbus_server: Option<crate::modbus::ModbusServer>,
    pub modbus_clients: alloc::vec::Vec<crate::modbus::ModbusClient>,
    /// The program's EtherNet/IP clients for Logix tags.
    pub logix_clients: alloc::vec::Vec<crate::logix::LogixClient>,
    /// The program's CSV file objects, and the requests they made, for the device to
    /// carry out outside the scan: see [`Runtime::csv_finish`].
    pub csv: alloc::vec::Vec<crate::csv::CsvObject>,
    csv_jobs: alloc::vec::Vec<crate::csv::Job>,
    /// Counts the starts of the program: a request from before the last one is over.
    csv_run: u32,
    /// The program's Modbus RTU masters and slaves.
    pub rtu_masters: alloc::vec::Vec<crate::rtu::RtuMaster>,
    pub rtu_slaves: alloc::vec::Vec<crate::rtu::RtuSlave>,
    /// The program's EtherNet/IP adapter, if it has one.
    pub enip: Option<crate::enip::Adapter>,
    pub pndev: Option<crate::pndev::Device>,
    /// The Profinet IO devices the program's Pi connects, if it has any.
    pub profinet: Option<crate::profinet::Profinet>,
    /// Whether the OPC UA server listens, and the IPv4 address, as last reported.
    opcua_net: (bool, u32),
    /// Whether the device is on the network, and its IPv4 address (0 = unknown), as
    /// the runtime last reported with [`Runtime::set_network`].
    net: (bool, u32),
}

impl Runtime {
    /// Loads an image. `max_mem` limits the VM memory (bytes) the device can provide.
    pub fn load(image: Image, id: u32, max_mem: u32) -> Result<Runtime, &'static str> {
        if image.program.mem_size > max_mem {
            return Err("the program needs more memory than this device has");
        }
        let Image { name, io, program, web, opcua, modbus_server, modbus_clients, profinet, logix_clients, csv, rtu_masters, rtu_slaves, enip, pndev, .. } = image;
        let mut plc = Plc::new(program);
        plc.vm.io_faults = profinet.as_ref().map(crate::profinet::IoFaults::all).unwrap_or_default();
        Ok(Runtime {
            plc,
            io,
            name,
            id,
            period_ms: 10,
            next_cycle: 0,
            web,
            opcua,
            modbus_server,
            modbus_clients,
            logix_clients,
            csv,
            csv_jobs: alloc::vec::Vec::new(),
            csv_run: 0,
            rtu_masters,
            rtu_slaves,
            enip,
            pndev,
            profinet,
            net: (false, 0),
            opcua_net: (false, 0),
        })
    }

    pub fn program(&self) -> &Program {
        &self.plc.program
    }

    pub fn running(&self) -> bool {
        self.plc.mode == Mode::Run
    }

    /// Reports the network to the web server block: whether the device is reachable,
    /// and its IPv4 address (192.168.1.5 = 0xC0A80105; 0 when unknown).
    pub fn set_network(&mut self, up: bool, ip: u32) {
        self.net = (up, ip);
        self.show_network();
    }

    fn show_network(&mut self) {
        if let Some(w) = &self.web {
            crate::web::network(&mut self.plc.vm, w, self.net.0, self.net.1);
        }
        if let Some(o) = &self.opcua {
            crate::opcua::network(&mut self.plc.vm.mem, o, self.opcua_net.0, self.opcua_net.1);
        }
    }

    /// Reports the OPC UA server to its block: whether it listens, and the IPv4 address.
    pub fn set_opcua_network(&mut self, up: bool, ip: u32) {
        self.opcua_net = (up, ip);
        self.show_network();
    }

    /// Between cycles: puts the values OPC UA clients wrote (tag index, stack slot)
    /// into memory, then gives the current value of every tag and whether writes are
    /// taken (RUN and Enable). The results say, by write, whether it was taken.
    pub fn opcua_exchange(&mut self, writes: &[(usize, u64)]) -> Option<OpcUaExchange> {
        let running = self.running();
        let o = self.opcua.as_ref()?;
        let mem = &mut self.plc.vm.mem;
        let results = writes.iter().map(|&(i, v)| crate::opcua::write(mem, o, running, i, v)).collect();
        let values = (0..o.tags.len()).map(|i| crate::opcua::value(mem, o, i)).collect();
        Some(OpcUaExchange { values, accepting: running && crate::opcua::enabled(mem, o), results })
    }

    /// Answers a request to the web server (between cycles). `now` is in ms.
    pub fn web_request(&mut self, req: &[u8], now: i64) -> alloc::vec::Vec<u8> {
        let running = self.running();
        let Some(w) = &self.web else { return alloc::vec::Vec::new() };
        let plc = crate::web::Plc { mem: &mut self.plc.vm.mem, name: &self.name, running, now };
        crate::web::handle(w, plc, req)
    }

    pub fn start(&mut self, now: i64, warm: bool, hw: &mut impl Gpio) -> Result<(), PlcFault> {
        read_inputs(&mut self.plc, &self.io, hw, now);
        self.csv_jobs.clear();
        self.csv_run += 1;
        let r = self.plc.start(now, warm);
        self.next_cycle = now;
        if r.is_err() {
            outputs_off(&self.io, hw);
        } else {
            write_outputs(&mut self.plc, &self.io, hw);
            self.csv_requests();
        }
        r
    }

    /// Notes the requests the CSV objects made in this cycle, with their records.
    fn csv_requests(&mut self) {
        for i in 0..self.csv.len() {
            self.csv_jobs.extend(crate::csv::take(&mut self.plc.vm.mem, &self.csv, i));
        }
    }

    /// Hands over the CSV requests made so far, and the run of the program they are from.
    pub fn csv_take(&mut self) -> (u32, alloc::vec::Vec<crate::csv::Job>) {
        (self.csv_run, core::mem::take(&mut self.csv_jobs))
    }

    /// Between cycles: gives an object the result of its request, unless the program was
    /// stopped or started again since.
    pub fn csv_finish(&mut self, run: u32, object: usize, request: i32, r: &crate::csv::Outcome) {
        if run == self.csv_run && self.running() && let Some(o) = self.csv.get(object) {
            crate::csv::finish(&mut self.plc.vm.mem, o, request, r);
        }
    }

    pub fn stop(&mut self, hw: &mut impl Gpio) {
        self.plc.stop();
        outputs_off(&self.io, hw);
    }

    /// Runs a cycle if one is due. Returns the time of the next one, so the caller can
    /// sleep until then.
    pub fn poll(&mut self, now: i64, hw: &mut impl Gpio) -> i64 {
        if self.plc.mode != Mode::Run {
            return now + self.period_ms;
        }
        if now >= self.next_cycle {
            read_inputs(&mut self.plc, &self.io, hw, now);
            self.show_network();
            match self.plc.cycle(now) {
                Ok(()) => {
                    write_outputs(&mut self.plc, &self.io, hw);
                    self.csv_requests();
                }
                Err(_) => outputs_off(&self.io, hw),
            }
            self.next_cycle += self.period_ms;
            if self.next_cycle <= now {
                self.next_cycle = now + 1;
            }
        }
        self.next_cycle
    }
}
