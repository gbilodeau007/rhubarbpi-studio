//! NeoPixel (WS2812) strings: one PIO0 state machine per string generates the 800 kHz
//! signal, and a DMA channel feeds it, so a long string never holds up the PLC scan.

use alloc::vec::Vec;
use embassy_rp::pac;
use embassy_rp::peripherals::PIO0;
use embassy_rp::pio::program::{Assembler, JmpCondition, OutDestination, SetDestination, SideSet};
use embassy_rp::pio::{Common, Config, FifoJoin, LoadedProgram, Pin, ShiftConfig, ShiftDirection, StateMachine};
use embassy_rp::pio_programs::clock_divider::calculate_pio_clock_divider;
use embassy_time::Instant;
use plc_vm::stdfb::NEO_MAX;

pub const STRINGS: usize = 4;
/// DMA channels 8..11; nothing else in the firmware uses DMA.
const DMA_FIRST: usize = 8;
/// Bit timing in PIO cycles: start, data, stop (as in the WS2812 datasheet's 1.25 µs bit).
const T1: u8 = 2;
const T2: u8 = 5;
const T3: u8 = 3;
/// Low time that latches the colours; WS2812B-V5 needs 280 µs.
const LATCH_US: u64 = 300;

static mut WORDS: [[u32; NEO_MAX]; STRINGS] = [[0; NEO_MAX]; STRINGS];

struct Strip {
    gpio: u8,
    /// What the LEDs show (wire order, 3 bytes per LED).
    sent: Vec<u8>,
    /// When the last frame is out and latched.
    ready_at: u64,
}

pub struct Leds {
    common: Common<'static, PIO0>,
    sm0: StateMachine<'static, PIO0, 0>,
    sm1: StateMachine<'static, PIO0, 1>,
    sm2: StateMachine<'static, PIO0, 2>,
    sm3: StateMachine<'static, PIO0, 3>,
    prog: LoadedProgram<'static, PIO0>,
    strips: [Option<Strip>; STRINGS],
}

fn setup<const S: usize>(sm: &mut StateMachine<'static, PIO0, S>, prog: &LoadedProgram<'static, PIO0>, pin: &Pin<'static, PIO0>) {
    sm.set_enable(false);
    let mut cfg = Config::default();
    cfg.set_out_pins(&[pin]);
    cfg.set_set_pins(&[pin]);
    cfg.use_program(prog, &[pin]);
    cfg.clock_divider = calculate_pio_clock_divider(800_000 * (T1 + T2 + T3) as u32);
    cfg.fifo_join = FifoJoin::TxOnly;
    cfg.shift_out = ShiftConfig { auto_fill: true, threshold: 24, direction: ShiftDirection::Left };
    sm.set_config(&cfg);
    sm.clear_fifos();
    sm.restart();
    sm.set_enable(true);
}

macro_rules! pio_pin {
    ($common:expr, $g:expr; $($n:literal => $p:ident),*) => {
        match $g {
            // SAFETY: the pin was released by every other user before configure().
            $( $n => Some($common.make_pio_pin(unsafe { embassy_rp::peripherals::$p::steal() })), )*
            _ => None,
        }
    };
}

fn now_us() -> u64 {
    Instant::now().as_micros()
}

impl Leds {
    pub fn new(
        mut common: Common<'static, PIO0>,
        sm0: StateMachine<'static, PIO0, 0>,
        sm1: StateMachine<'static, PIO0, 1>,
        sm2: StateMachine<'static, PIO0, 2>,
        sm3: StateMachine<'static, PIO0, 3>,
    ) -> Self {
        // The WS2812 program (same as embassy's): each bit is a high start, then high
        // for a 1 or low for a 0, then a low stop.
        let mut a: Assembler<32> = Assembler::new_with_side_set(SideSet::new(false, 1, false));
        let mut wrap_target = a.label();
        let mut wrap_source = a.label();
        let mut do_zero = a.label();
        a.set_with_side_set(SetDestination::PINDIRS, 1, 0);
        a.bind(&mut wrap_target);
        a.out_with_delay_and_side_set(OutDestination::X, 1, T3 - 1, 0);
        a.jmp_with_delay_and_side_set(JmpCondition::XIsZero, &mut do_zero, T1 - 1, 1);
        a.jmp_with_delay_and_side_set(JmpCondition::Always, &mut wrap_target, T2 - 1, 1);
        a.bind(&mut do_zero);
        a.nop_with_delay_and_side_set(T2 - 1, 0);
        a.bind(&mut wrap_source);
        let prog = common.load_program(&a.assemble_with_wrap(wrap_source, wrap_target));
        Self { common, sm0, sm1, sm2, sm3, prog, strips: [const { None }; STRINGS] }
    }

    /// Stops every string and takes the given GPIOs.
    pub fn configure(&mut self, gpios: impl Iterator<Item = u8>) {
        for (i, strip) in self.strips.iter_mut().enumerate() {
            pac::DMA.chan_abort().write(|w| w.set_chan_abort(1 << (DMA_FIRST + i)));
            while pac::DMA.ch(DMA_FIRST + i).ctrl_trig().read().busy() {}
            if let Some(s) = strip.take() {
                pac::IO_BANK0.gpio(s.gpio as usize).ctrl().write(|w| w.set_funcsel(31));
            }
        }
        self.sm0.set_enable(false);
        self.sm1.set_enable(false);
        self.sm2.set_enable(false);
        self.sm3.set_enable(false);
        for (i, g) in gpios.take(STRINGS).enumerate() {
            let pin = pio_pin!(self.common, g;
                0 => PIN_0, 1 => PIN_1, 2 => PIN_2, 3 => PIN_3, 4 => PIN_4, 5 => PIN_5, 6 => PIN_6, 7 => PIN_7,
                8 => PIN_8, 9 => PIN_9, 10 => PIN_10, 11 => PIN_11, 12 => PIN_12, 13 => PIN_13, 14 => PIN_14,
                15 => PIN_15, 16 => PIN_16, 17 => PIN_17, 18 => PIN_18, 19 => PIN_19, 20 => PIN_20, 21 => PIN_21,
                22 => PIN_22, 26 => PIN_26, 27 => PIN_27, 28 => PIN_28);
            let Some(pin) = pin else { continue };
            match i {
                0 => setup(&mut self.sm0, &self.prog, &pin),
                1 => setup(&mut self.sm1, &self.prog, &pin),
                2 => setup(&mut self.sm2, &self.prog, &pin),
                _ => setup(&mut self.sm3, &self.prog, &pin),
            }
            self.strips[i] = Some(Strip { gpio: g, sent: Vec::new(), ready_at: 0 });
        }
    }

    /// Sends the colours if they changed and the string is free. Empty: all off, waiting
    /// for the string if needed (this comes once, at STOP).
    pub fn write(&mut self, gpio: u8, bytes: &[u8]) {
        let Some(i) = self.strips.iter().position(|s| s.as_ref().is_some_and(|s| s.gpio == gpio)) else { return };
        let s = self.strips[i].as_mut().unwrap();
        let off = bytes.is_empty();
        let same = if off { s.sent.iter().all(|b| *b == 0) } else { s.sent == bytes };
        if same {
            return;
        }
        let ch = pac::DMA.ch(DMA_FIRST + i);
        if off {
            while now_us() < s.ready_at || ch.ctrl_trig().read().busy() {}
        } else if now_us() < s.ready_at || ch.ctrl_trig().read().busy() {
            // Still sending the last frame; the scan calls again next cycle.
            return;
        }
        let n = if off { s.sent.len() / 3 } else { bytes.len() / 3 }.min(NEO_MAX);
        // SAFETY: the DMA channel that reads this row is idle.
        let words = unsafe { &mut (*core::ptr::addr_of_mut!(WORDS))[i] };
        for (k, w) in words.iter_mut().take(n).enumerate() {
            *w = if off { 0 } else { (bytes[3 * k] as u32) << 24 | (bytes[3 * k + 1] as u32) << 16 | (bytes[3 * k + 2] as u32) << 8 };
        }
        s.sent.clear();
        if off {
            s.sent.resize(3 * n, 0);
        } else {
            s.sent.extend_from_slice(&bytes[..3 * n]);
        }
        s.ready_at = now_us() + 30 * n as u64 + LATCH_US;
        if n == 0 {
            return;
        }
        ch.read_addr().write_value(words.as_ptr() as u32);
        ch.write_addr().write_value(pac::PIO0.txf(i).as_ptr() as u32);
        #[cfg(not(feature = "rp2350"))]
        ch.trans_count().write(|w| *w = n as u32);
        #[cfg(feature = "rp2350")]
        ch.trans_count().write(|w| {
            w.set_mode(0.into());
            w.set_count(n as u32);
        });
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        ch.ctrl_trig().write(|w| {
            // DREQ of PIO0 TX FIFO i.
            w.set_treq_sel(pac::dma::vals::TreqSel::from(i as u8));
            w.set_data_size(pac::dma::vals::DataSize::SIZE_WORD);
            w.set_incr_read(true);
            w.set_incr_write(false);
            w.set_chain_to((DMA_FIRST + i) as u8);
            w.set_en(true);
        });
    }
}
