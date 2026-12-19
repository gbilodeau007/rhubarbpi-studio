//! RhubarbPi Studio firmware for the Raspberry Pi Pico (RP2040) and Pico 2 (RP2350).
//!
//! Appears on the computer as a USB serial port; the IDE downloads programs through
//! it. The program is kept in the last part of the flash and restarts after power-on
//! in the state it was left (RUN or STOP).

#![no_std]
#![no_main]

extern crate alloc;

mod crash;
mod leds;
mod uarts;
#[cfg(feature = "wifi")]
mod wifi;

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use embassy_executor::Spawner;
#[cfg(not(feature = "wifi"))]
use embassy_futures::join::join3;
use embassy_rp::adc::{self, Adc, Channel as AdcChannel};
use embassy_rp::bind_interrupts;
use embassy_rp::flash::{Blocking, Flash, ERASE_SIZE};
use embassy_rp::gpio::{AnyPin, Flex, Level, Pull as GpioPull};
use embassy_rp::multicore::{spawn_core1, Stack};
use embassy_rp::peripherals::{FLASH, PIO0, USB};
use embassy_rp::pio::{self, Pio};
use embassy_rp::usb::{Driver, InterruptHandler};
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embedded_alloc::LlffHeap as Heap;
use plc_link::frame::{encode, Decoder};
use plc_link::server::{Config, Server, Storage};
use plc_vm::image::{Family, IoKind, IoPoint, Pull};
use plc_vm::runtime::{Gpio, ANALOG_FULL_SCALE};

bind_interrupts!(struct Irqs {
    USBCTRL_IRQ => InterruptHandler<USB>;
    ADC_IRQ_FIFO => adc::InterruptHandler;
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
    UART0_IRQ => embassy_rp::uart::BufferedInterruptHandler<embassy_rp::peripherals::UART0>;
    UART1_IRQ => embassy_rp::uart::BufferedInterruptHandler<embassy_rp::peripherals::UART1>;
});

#[cfg(not(feature = "rp2350"))]
mod chip {
    #[cfg(not(feature = "wifi"))]
    pub const NAME: &str = "Raspberry Pi Pico (RP2040)";
    #[cfg(feature = "wifi")]
    pub const NAME: &str = "Raspberry Pi Pico W (RP2040)";
    pub const FLASH_SIZE: usize = 2 * 1024 * 1024;
    // Wi-Fi's buffers and state take their share of the 256 KiB.
    #[cfg(not(feature = "wifi"))]
    pub const HEAP: usize = 192 * 1024;
    #[cfg(feature = "wifi")]
    pub const HEAP: usize = 160 * 1024;
    pub const MAX_IMAGE: u32 = 48 * 1024;
    pub const MAX_MEM: u32 = 48 * 1024;
}
#[cfg(feature = "rp2350")]
mod chip {
    #[cfg(not(feature = "wifi"))]
    pub const NAME: &str = "Raspberry Pi Pico 2 (RP2350)";
    #[cfg(feature = "wifi")]
    pub const NAME: &str = "Raspberry Pi Pico 2 W (RP2350)";
    pub const FLASH_SIZE: usize = 4 * 1024 * 1024;
    pub const HEAP: usize = 400 * 1024;
    pub const MAX_IMAGE: u32 = 128 * 1024;
    pub const MAX_MEM: u32 = 128 * 1024;
}
use chip::*;

#[global_allocator]
static HEAP_ALLOC: Heap = Heap::empty();

fn clock() -> u64 {
    Instant::now().as_micros()
}

// ---- Flash storage ----------------------------------------------------------------
//
// The last 4 KiB sector holds a header; the program image sits right below it.

const HEADER: u32 = (FLASH_SIZE - ERASE_SIZE) as u32;
const IMAGE_AREA: u32 = (MAX_IMAGE as usize).div_ceil(ERASE_SIZE) as u32 * ERASE_SIZE as u32;
const IMAGE_START: u32 = HEADER - IMAGE_AREA;
const HEADER_MAGIC: u32 = 0x504C_4353; // "PLCS"

struct FlashStore {
    flash: Flash<'static, FLASH, Blocking, FLASH_SIZE>,
}

#[derive(Clone, Copy)]
struct Header {
    len: u32,
    run: bool,
}

impl FlashStore {
    fn header(&mut self) -> Option<Header> {
        let mut b = [0u8; 12];
        self.flash.blocking_read(HEADER, &mut b).ok()?;
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        (word(0) == HEADER_MAGIC && word(4) <= IMAGE_AREA).then(|| Header { len: word(4), run: word(8) == 1 })
    }

    fn write_header(&mut self, h: Option<Header>) -> Result<(), embassy_rp::flash::Error> {
        self.flash.blocking_erase(HEADER, HEADER + ERASE_SIZE as u32)?;
        if let Some(h) = h {
            // Flash is written in 256-byte pages.
            let mut page = [0xFFu8; 256];
            page[0..4].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
            page[4..8].copy_from_slice(&h.len.to_le_bytes());
            page[8..12].copy_from_slice(&(h.run as u32).to_le_bytes());
            self.flash.blocking_write(HEADER, &page)?;
        }
        Ok(())
    }
}

impl Storage for FlashStore {
    fn load(&mut self) -> Option<Vec<u8>> {
        let h = self.header()?;
        let mut v = alloc::vec![0u8; h.len as usize];
        self.flash.blocking_read(IMAGE_START, &mut v).ok()?;
        Some(v)
    }

    fn save(&mut self, image: &[u8]) -> Result<(), String> {
        let err = |e: embassy_rp::flash::Error| alloc::format!("flash: {e:?}");
        if image.len() > IMAGE_AREA as usize {
            return Err("program too large".into());
        }
        // Invalidate first, so a power cut mid-write leaves no half program.
        self.write_header(None).map_err(err)?;
        let padded = image.len().div_ceil(ERASE_SIZE) * ERASE_SIZE;
        self.flash.blocking_erase(IMAGE_START, IMAGE_START + padded as u32).map_err(err)?;
        let mut buf = alloc::vec![0xFFu8; image.len().div_ceil(256) * 256];
        buf[..image.len()].copy_from_slice(image);
        self.flash.blocking_write(IMAGE_START, &buf).map_err(err)?;
        self.write_header(Some(Header { len: image.len() as u32, run: false })).map_err(err)
    }

    fn erase(&mut self) {
        let _ = self.write_header(None);
    }

    fn run_on_boot(&mut self) -> bool {
        self.header().is_some_and(|h| h.run)
    }

    fn set_run_on_boot(&mut self, run: bool) {
        if let Some(h) = self.header()
            && h.run != run
        {
            let _ = self.write_header(Some(Header { run, ..h }));
        }
    }
}

// ---- Fast I/O (core 1) -------------------------------------------------------------
//
// Encoders are counted and step pulses made on the second core, in a tight loop, so
// the PLC scan and USB on core 0 never make them miss a count or a step.

static FAST: plc_vm::hsio::Shared = plc_vm::hsio::Shared::new();
static mut CORE1_STACK: Stack<4096> = Stack::new();

/// The 64-bit µs timer, read without locks (safe from either core).
fn micros() -> u64 {
    #[cfg(not(feature = "rp2350"))]
    let t = embassy_rp::pac::TIMER;
    #[cfg(feature = "rp2350")]
    let t = embassy_rp::pac::TIMER0;
    loop {
        let hi = t.timerawh().read();
        let lo = t.timerawl().read();
        if t.timerawh().read() == hi {
            return ((hi as u64) << 32) | lo as u64;
        }
    }
}

fn fast_loop() -> ! {
    use embassy_rp::pac::SIO;
    let mut fl = plc_vm::hsio::FastLoop::new();
    loop {
        fl.poll(
            &FAST,
            micros(),
            |g| SIO.gpio_in(0).read() & (1 << g) != 0,
            |g, on| {
                let out = SIO.gpio_out(0);
                if on { out.value_set().write_value(1 << g) } else { out.value_clr().write_value(1 << g) }
            },
        );
    }
}

// ---- Pins -------------------------------------------------------------------------

const PINS: usize = 30;

enum PinUse {
    Free,
    Digital(Flex<'static>),
    Analog(AdcChannel<'static>),
    Pwm,
}

struct PicoGpio {
    pins: [PinUse; PINS],
    adc: Adc<'static, adc::Async>,
    leds: leds::Leds,
    uarts: uarts::Uarts,
}

/// Divider (in 1/16) and TOP for a PWM frequency.
fn pwm_timing(freq_hz: u32) -> (u32, u32) {
    let clk = embassy_rp::clocks::clk_sys_freq() as u64;
    let f = freq_hz.max(1) as u64;
    let div16 = (clk * 16).div_ceil(f * 65536).clamp(16, 0xFFF);
    let top = (clk * 16 / (f * div16)).saturating_sub(1).clamp(1, 65535);
    (div16 as u32, top as u32)
}

impl PicoGpio {
    fn release(&mut self, gpio: usize) {
        if matches!(self.pins[gpio], PinUse::Pwm) {
            embassy_rp::pac::IO_BANK0.gpio(gpio).ctrl().write(|w| w.set_funcsel(31));
        }
        self.pins[gpio] = PinUse::Free;
    }

    fn setup_pwm(&mut self, gpio: usize, freq_hz: u32) {
        use embassy_rp::pac;
        let slice = (gpio / 2) % 8;
        let (div16, top) = pwm_timing(freq_hz);
        let ch = pac::PWM.ch(slice);
        ch.csr().modify(|w| w.set_en(false));
        ch.div().write_value(pac::pwm::regs::ChDiv(div16));
        ch.top().write(|w| w.set_top(top as u16));
        ch.cc().modify(|w| if gpio.is_multiple_of(2) { w.set_a(0) } else { w.set_b(0) });
        ch.csr().modify(|w| w.set_en(true));
        pac::IO_BANK0.gpio(gpio).ctrl().write(|w| w.set_funcsel(4));
        #[cfg(feature = "rp2350")]
        pac::PADS_BANK0.gpio(gpio).modify(|w| {
            w.set_iso(false);
            w.set_od(false);
        });
        self.pins[gpio] = PinUse::Pwm;
    }
}

impl Gpio for PicoGpio {
    fn configure(&mut self, io: &[IoPoint]) {
        // Core 1 lets go of the pins first.
        FAST.configure(core::iter::empty());
        for g in 0..PINS {
            self.release(g);
        }
        self.leds.configure(io.iter().filter(|p| p.kind == IoKind::NeoPixel).map(|p| p.gpio));
        self.uarts.configure(io);
        let mut fast = Vec::new();
        for p in io {
            let g = p.gpio as usize;
            if g >= PINS {
                continue;
            }
            match p.kind {
                IoKind::DigitalIn { pull, .. } => {
                    // SAFETY: each pin is owned by at most one PinUse at a time.
                    let mut f = Flex::new(unsafe { AnyPin::steal(p.gpio) });
                    f.set_pull(match pull {
                        Pull::None => GpioPull::None,
                        Pull::Up => GpioPull::Up,
                        Pull::Down => GpioPull::Down,
                    });
                    f.set_as_input();
                    self.pins[g] = PinUse::Digital(f);
                }
                IoKind::DigitalOut => {
                    let mut f = Flex::new(unsafe { AnyPin::steal(p.gpio) });
                    f.set_level(Level::Low);
                    f.set_as_output();
                    self.pins[g] = PinUse::Digital(f);
                }
                IoKind::AnalogIn => {
                    use embassy_rp::peripherals::*;
                    let ch = unsafe {
                        match g {
                            26 => Some(AdcChannel::new_pin(PIN_26::steal(), GpioPull::None)),
                            27 => Some(AdcChannel::new_pin(PIN_27::steal(), GpioPull::None)),
                            28 => Some(AdcChannel::new_pin(PIN_28::steal(), GpioPull::None)),
                            _ => None,
                        }
                    };
                    if let Some(ch) = ch {
                        self.pins[g] = PinUse::Analog(ch);
                    }
                }
                IoKind::PwmOut { freq_hz } => self.setup_pwm(g, freq_hz),
                IoKind::ServoOut => self.setup_pwm(g, plc_vm::runtime::SERVO_FREQ_HZ),
                IoKind::Encoder { b } => {
                    for n in [p.gpio, b] {
                        if (n as usize) < PINS {
                            let mut f = Flex::new(unsafe { AnyPin::steal(n) });
                            f.set_pull(GpioPull::Up);
                            f.set_as_input();
                            self.pins[n as usize] = PinUse::Digital(f);
                        }
                    }
                    fast.push((plc_vm::hsio::KIND_ENCODER, p.gpio, b));
                }
                IoKind::Stepper { dir, .. } => {
                    for n in [p.gpio, dir] {
                        if (n as usize) < PINS {
                            let mut f = Flex::new(unsafe { AnyPin::steal(n) });
                            f.set_level(Level::Low);
                            f.set_as_output();
                            self.pins[n as usize] = PinUse::Digital(f);
                        }
                    }
                    fast.push((plc_vm::hsio::KIND_STEPPER, p.gpio, dir));
                }
                // Taken by the PIO and the UARTs above.
                IoKind::NeoPixel | IoKind::Serial { .. } => {}
            }
        }
        FAST.configure(fast.into_iter());
    }

    fn read_count(&mut self, gpio: u8) -> i32 {
        FAST.count(gpio)
    }

    fn write_stepper(&mut self, gpio: u8, target: i32, speed: u32) {
        FAST.set_stepper(gpio, target, speed);
    }

    fn write_pixels(&mut self, gpio: u8, bytes: &[u8]) {
        self.leds.write(gpio, bytes);
    }

    fn serial_read(&mut self, gpio: u8, buf: &mut [u8]) -> Option<usize> {
        self.uarts.read(gpio, buf)
    }

    fn serial_write(&mut self, gpio: u8, bytes: &[u8]) -> bool {
        self.uarts.write(gpio, bytes, micros())
    }

    fn read(&mut self, gpio: u8) -> bool {
        match self.pins.get(gpio as usize) {
            Some(PinUse::Digital(f)) => f.is_high(),
            _ => false,
        }
    }

    fn read_analog(&mut self, gpio: u8) -> u16 {
        match self.pins.get_mut(gpio as usize) {
            Some(PinUse::Analog(ch)) => self.adc.blocking_read(ch).unwrap_or(0),
            _ => 0,
        }
    }

    fn write(&mut self, gpio: u8, on: bool) {
        if let Some(PinUse::Digital(f)) = self.pins.get_mut(gpio as usize) {
            f.set_level(if on { Level::High } else { Level::Low });
        }
    }

    fn write_pwm(&mut self, gpio: u8, duty: u16) {
        let g = gpio as usize;
        if !matches!(self.pins.get(g), Some(PinUse::Pwm)) {
            return;
        }
        let ch = embassy_rp::pac::PWM.ch((g / 2) % 8);
        let top = ch.top().read().top() as u32;
        let cc = (((duty as u32).min(ANALOG_FULL_SCALE as u32) * (top + 1)) / ANALOG_FULL_SCALE as u32).min(65535) as u16;
        ch.cc().modify(|w| if g.is_multiple_of(2) { w.set_a(cc) } else { w.set_b(cc) });
    }
}

// ---- Main -------------------------------------------------------------------------

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    {
        use core::mem::MaybeUninit;
        static mut MEM: [MaybeUninit<u8>; HEAP] = [MaybeUninit::uninit(); HEAP];
        // SAFETY: called once, before any allocation.
        unsafe { HEAP_ALLOC.init(&raw mut MEM as usize, HEAP) }
    }
    let p = embassy_rp::init(Default::default());
    // A hang restarts the chip; the start after a crash or hang is in safe mode.
    let mut watchdog = embassy_rp::watchdog::Watchdog::new(p.WATCHDOG);
    let crashed = crash::take(watchdog.reset_reason() == Some(embassy_rp::watchdog::ResetReason::TimedOut));
    // At most 8.3 s on an RP2040.
    const WATCHDOG: Duration = Duration::from_secs(8);
    watchdog.start(WATCHDOG);
    crash::armed();
    // SAFETY: the stack is only handed to core 1, once.
    spawn_core1(p.CORE1, unsafe { &mut *core::ptr::addr_of_mut!(CORE1_STACK) }, fast_loop);

    #[cfg(feature = "wifi")]
    let wifi_pins = wifi::Pins { pio: p.PIO1, dma: p.DMA_CH0, pwr: p.PIN_23, dio: p.PIN_24, cs: p.PIN_25, clk: p.PIN_29 };
    let Pio { common, sm0, sm1, sm2, sm3, .. } = Pio::new(p.PIO0, Irqs);
    let hw = PicoGpio {
        pins: core::array::from_fn(|_| PinUse::Free),
        adc: Adc::new(p.ADC, Irqs, adc::Config::default()),
        leds: leds::Leds::new(common, sm0, sm1, sm2, sm3),
        uarts: uarts::Uarts::default(),
    };
    let store = FlashStore { flash: Flash::new_blocking(p.FLASH) };
    let cfg = Config {
        family: Family::Pico,
        runtime: match &crashed {
            None => alloc::format!("RhubarbPi Studio runtime {} for {NAME}", env!("CARGO_PKG_VERSION")),
            Some(why) => alloc::format!(
                "RhubarbPi Studio runtime {} for {NAME}, in safe mode after a restart ({why}): PLC stopped{}",
                env!("CARGO_PKG_VERSION"),
                if cfg!(feature = "wifi") { ", Wi-Fi off" } else { "" }
            ),
        },
        max_image: MAX_IMAGE,
        max_mem: MAX_MEM,
        clock,
        // About half a second: long enough for any real program, short enough for USB.
        budget: 1_000_000,
        sample_capacity: if MAX_MEM > 64 * 1024 { 1000 } else { 250 },
        firmware: plc_link::server::FirmwareUpdate::Bootloader,
    };
    let server = RefCell::new(Server::new(hw, store, cfg));
    if crashed.is_some() {
        server.borrow_mut().request(plc_link::Request::Stop);
    }
    crash::stage(crash::Stage::Running);

    // USB serial port.
    let driver = Driver::new(p.USB, Irqs);
    let mut config = embassy_usb::Config::new(0x2E8A, 0x000A);
    config.manufacturer = Some("RhubarbPi Studio");
    config.product = Some("PLC runtime");
    config.serial_number = Some(env!("CARGO_PKG_VERSION"));
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    let mut config_desc = [0u8; 256];
    let mut bos_desc = [0u8; 256];
    let mut control_buf = [0u8; 64];
    let mut state = State::new();
    let mut builder = embassy_usb::Builder::new(driver, config, &mut config_desc, &mut bos_desc, &mut [], &mut control_buf);
    let mut class = CdcAcmClass::new(&mut builder, &mut state, 64);
    let mut usb = builder.build();

    // The PLC scan.
    let plc = async {
        loop {
            let next = {
                let mut s = server.borrow_mut();
                let next = s.poll();
                s.events.clear();
                next
            };
            let now = Instant::now().as_millis() as i64;
            let wait = (next - now).clamp(0, 20) as u64;
            watchdog.feed(WATCHDOG);
            Timer::after(Duration::from_millis(wait)).await;
        }
    };

    // Requests from the IDE.
    let link = async {
        loop {
            class.wait_connection().await;
            let mut dec = Decoder::new();
            let mut buf = [0u8; 64];
            'conn: loop {
                let Ok(n) = class.read_packet(&mut buf).await else { break };
                for &b in &buf[..n] {
                    if let Some(payload) = dec.push(b) {
                        let answer = encode(&server.borrow_mut().handle(&payload));
                        for chunk in answer.chunks(64) {
                            if class.write_packet(chunk).await.is_err() {
                                break 'conn;
                            }
                        }
                        // A full last packet needs a zero-length one to end the transfer.
                        if answer.len().is_multiple_of(64) && class.write_packet(&[]).await.is_err() {
                            break 'conn;
                        }
                        if server.borrow_mut().take_after_reply() == Some(plc_link::server::AfterReply::Bootloader) {
                            // Let the answer reach the IDE, then become the RPI-RP2 drive.
                            Timer::after_millis(250).await;
                            crash::disarm();
                            #[allow(unused_unsafe)]
                            unsafe {
                                embassy_rp::rom_data::reset_to_usb_boot(0, 0)
                            };
                        }
                    }
                }
            }
        }
    };

    #[cfg(not(feature = "wifi"))]
    join3(usb.run(), plc, link).await;
    #[cfg(feature = "wifi")]
    {
        let wifi = async {
            if crashed.is_none() {
                wifi::run(&server, wifi_pins).await
            }
        };
        embassy_futures::join::join4(usb.run(), plc, link, wifi).await;
    }
}
