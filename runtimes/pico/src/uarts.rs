//! Serial ports for TPO_Serial: the two UARTs, with interrupt-driven buffers so no
//! byte is lost between scans.

use embassy_rp::uart::{BufferedUart, Config, DataBits, Parity, StopBits};
use embedded_io_async::ReadReady;
use plc_vm::image::{IoKind, IoPoint};

const BUF: usize = 1024;
static mut TX: [[u8; BUF]; 2] = [[0; BUF]; 2];
static mut RX: [[u8; BUF]; 2] = [[0; BUF]; 2];

struct Port {
    /// TX pin; RX is the next one.
    gpio: u8,
    uart: BufferedUart,
    /// When the bytes queued so far will have gone out (µs), and how long one takes.
    drain_at: u64,
    byte_us: u64,
}

#[derive(Default)]
pub struct Uarts {
    ports: [Option<Port>; 2],
}

/// Which UART has its TX on `gpio`.
fn uart_of(gpio: u8) -> Option<usize> {
    match gpio {
        0 | 12 | 16 => Some(0),
        4 | 8 | 20 => Some(1),
        _ => None,
    }
}

fn open(gpio: u8, cfg: Config) -> Option<BufferedUart> {
    use embassy_rp::peripherals::*;
    let n = uart_of(gpio)?;
    // SAFETY: the old port using these buffers was dropped before (see configure).
    let (tx, rx) = unsafe { (&mut (*core::ptr::addr_of_mut!(TX))[n], &mut (*core::ptr::addr_of_mut!(RX))[n]) };
    let irqs = crate::Irqs;
    // SAFETY: the pins and UARTs are owned by this port alone while it is open.
    unsafe {
        Some(match gpio {
            0 => BufferedUart::new(UART0::steal(), PIN_0::steal(), PIN_1::steal(), irqs, tx, rx, cfg),
            12 => BufferedUart::new(UART0::steal(), PIN_12::steal(), PIN_13::steal(), irqs, tx, rx, cfg),
            16 => BufferedUart::new(UART0::steal(), PIN_16::steal(), PIN_17::steal(), irqs, tx, rx, cfg),
            4 => BufferedUart::new(UART1::steal(), PIN_4::steal(), PIN_5::steal(), irqs, tx, rx, cfg),
            8 => BufferedUart::new(UART1::steal(), PIN_8::steal(), PIN_9::steal(), irqs, tx, rx, cfg),
            20 => BufferedUart::new(UART1::steal(), PIN_20::steal(), PIN_21::steal(), irqs, tx, rx, cfg),
            _ => return None,
        })
    }
}

/// Lets go of a pin: no function, so it floats like an unused GPIO.
fn release(gpio: u8) {
    embassy_rp::pac::IO_BANK0.gpio(gpio as usize).ctrl().write(|w| w.set_funcsel(31));
}

impl Uarts {
    pub fn configure(&mut self, io: &[IoPoint]) {
        for slot in &mut self.ports {
            if let Some(p) = slot.take() {
                drop(p.uart);
                release(p.gpio);
                release(p.gpio + 1);
            }
        }
        for p in io {
            let IoKind::Serial { line, .. } = p.kind else { continue };
            let Some(n) = uart_of(p.gpio) else { continue };
            if self.ports[n].is_some() {
                continue;
            }
            let mut cfg = Config::default();
            cfg.baudrate = line.baud;
            cfg.data_bits = if line.data_bits == 7 { DataBits::DataBits7 } else { DataBits::DataBits8 };
            cfg.parity = match line.parity {
                1 => Parity::ParityOdd,
                2 => Parity::ParityEven,
                _ => Parity::ParityNone,
            };
            cfg.stop_bits = if line.stop_bits == 2 { StopBits::STOP2 } else { StopBits::STOP1 };
            if let Some(uart) = open(p.gpio, cfg) {
                let byte_us = (line.char_bits() as u64 * 1_000_000).div_ceil(line.baud.max(1) as u64);
                self.ports[n] = Some(Port { gpio: p.gpio, uart, drain_at: 0, byte_us });
            }
        }
    }

    fn port(&mut self, gpio: u8) -> Option<&mut Port> {
        self.ports.iter_mut().flatten().find(|p| p.gpio == gpio)
    }

    pub fn read(&mut self, gpio: u8, buf: &mut [u8]) -> Option<usize> {
        let Some(p) = self.port(gpio) else { return Some(0) };
        match p.uart.read_ready() {
            Ok(true) => p.uart.blocking_read(buf).ok(),
            Ok(false) => Some(0),
            Err(_) => None,
        }
    }

    pub fn write(&mut self, gpio: u8, bytes: &[u8], now_us: u64) -> bool {
        let Some(p) = self.port(gpio) else { return true };
        // Bytes still in the buffer, by the time they take to go out.
        let queued = p.drain_at.saturating_sub(now_us).div_ceil(p.byte_us.max(1)) as usize;
        if queued + bytes.len() > BUF - 16 {
            return false;
        }
        let mut rest = bytes;
        while !rest.is_empty() {
            match p.uart.blocking_write(rest) {
                Ok(n) => rest = &rest[n..],
                Err(_) => break,
            }
        }
        p.drain_at = p.drain_at.max(now_us) + bytes.len() as u64 * p.byte_us;
        true
    }
}
