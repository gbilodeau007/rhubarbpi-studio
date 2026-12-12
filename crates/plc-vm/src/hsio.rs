//! Fast I/O: quadrature encoder counting and step/direction pulse generation.
//!
//! These run outside the PLC scan, as fast as the device can loop (on the Pico's
//! second core, or a thread on the Pi), so no count or step is lost while a scan runs.
//! The PLC side and the fast loop share [`Shared`] through atomics: the fast loop
//! publishes counts and step positions, the PLC writes stepper targets and speeds.
//! Only atomic loads and stores are used, which the RP2040's Cortex-M0+ supports.

use core::sync::atomic::{AtomicI32, AtomicU8, AtomicU32, Ordering::Relaxed};

/// Most fast channels a program can have (encoders plus steppers).
pub const MAX_FAST: usize = 15;
/// Fastest step rate, in steps per second.
pub const MAX_STEP_HZ: u32 = 50_000;
/// How long a step pulse stays high, in µs (A4988 needs 1, DRV8825 1.9).
pub const STEP_PULSE_US: u64 = 3;
/// Time between a direction change and the next step pulse, in µs.
pub const DIR_SETUP_US: u64 = 5;

/// Decodes a quadrature signal: 4 counts per cycle, up when A leads B.
#[derive(Debug, Clone, Copy, Default)]
pub struct Quadrature {
    state: u8,
    pub count: i32,
}

/// Count change for (previous state << 2 | state), with state = A << 1 | B.
const QUAD: [i8; 16] = [0, -1, 1, 0, 1, 0, 0, -1, -1, 0, 0, 1, 0, 1, -1, 0];

impl Quadrature {
    pub fn new(a: bool, b: bool) -> Self {
        Quadrature { state: ((a as u8) << 1) | b as u8, count: 0 }
    }

    pub fn update(&mut self, a: bool, b: bool) {
        let s = ((a as u8) << 1) | b as u8;
        self.count = self.count.wrapping_add(QUAD[((self.state << 2) | s) as usize] as i32);
        self.state = s;
    }
}

/// Makes step pulses towards a target position at a given rate, and stops exactly
/// on the target.
#[derive(Debug, Clone, Copy, Default)]
pub struct StepGen {
    /// Steps made so far (the motor's position).
    pub pos: i32,
    target: i32,
    speed: u32,
    /// When the next step may start.
    next_us: u64,
    /// When the current pulse went high, if it is high.
    high_since: Option<u64>,
    dir: bool,
}

impl StepGen {
    pub fn new(pos: i32) -> Self {
        StepGen { pos, ..Default::default() }
    }

    /// Where to go and how fast (steps per second; 0 stops).
    pub fn set(&mut self, target: i32, speed: u32) {
        self.target = target;
        self.speed = speed.min(MAX_STEP_HZ);
    }

    /// Advances to `now_us` and returns the step and direction pin levels.
    pub fn poll(&mut self, now_us: u64) -> (bool, bool) {
        if let Some(t) = self.high_since {
            if now_us.wrapping_sub(t) >= STEP_PULSE_US {
                self.high_since = None;
            }
            return (self.high_since.is_some(), self.dir);
        }
        if self.pos == self.target || self.speed == 0 {
            return (false, self.dir);
        }
        let forward = self.target > self.pos;
        if forward != self.dir {
            self.dir = forward;
            self.next_us = self.next_us.max(now_us + DIR_SETUP_US);
            return (false, self.dir);
        }
        if now_us < self.next_us {
            return (false, self.dir);
        }
        let period = 1_000_000 / self.speed as u64;
        // After a pause, start from now rather than catching up with a burst.
        self.next_us = if now_us - self.next_us > period { now_us + period } else { self.next_us + period };
        self.pos = self.pos.wrapping_add(if forward { 1 } else { -1 });
        self.high_since = Some(now_us);
        (true, self.dir)
    }
}

pub const KIND_NONE: u8 = 0;
pub const KIND_ENCODER: u8 = 1;
pub const KIND_STEPPER: u8 = 2;

/// One fast channel as both sides see it.
pub struct Slot {
    pub kind: AtomicU8,
    /// Encoder A, or stepper STEP.
    pub a: AtomicU8,
    /// Encoder B, or stepper DIR.
    pub b: AtomicU8,
    /// Encoder count, or stepper position: written by the fast loop.
    pub count: AtomicI32,
    /// Stepper target and speed: written by the PLC.
    pub target: AtomicI32,
    pub speed: AtomicU32,
}

impl Slot {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Slot {
            kind: AtomicU8::new(KIND_NONE),
            a: AtomicU8::new(0),
            b: AtomicU8::new(0),
            count: AtomicI32::new(0),
            target: AtomicI32::new(0),
            speed: AtomicU32::new(0),
        }
    }
}

/// The fast channels, shared by the PLC side and the fast loop.
pub struct Shared {
    pub slots: [Slot; MAX_FAST],
    /// Bumped by [`Shared::configure`]; the fast loop reloads when it changes.
    pub generation: AtomicU32,
}

impl Shared {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Shared { slots: [const { Slot::new() }; MAX_FAST], generation: AtomicU32::new(0) }
    }

    /// Sets the channels: (kind, first pin, second pin). Counts start at 0.
    pub fn configure(&self, chans: impl Iterator<Item = (u8, u8, u8)>) {
        let mut n = 0;
        for (kind, a, b) in chans.take(MAX_FAST) {
            let s = &self.slots[n];
            s.speed.store(0, Relaxed);
            s.target.store(0, Relaxed);
            s.count.store(0, Relaxed);
            s.a.store(a, Relaxed);
            s.b.store(b, Relaxed);
            s.kind.store(kind, Relaxed);
            n += 1;
        }
        for s in &self.slots[n..] {
            s.kind.store(KIND_NONE, Relaxed);
        }
        self.generation.store(self.generation.load(Relaxed).wrapping_add(1), Relaxed);
    }

    /// The slot whose first pin is `gpio`.
    pub fn slot(&self, gpio: u8) -> Option<&Slot> {
        self.slots.iter().find(|s| s.kind.load(Relaxed) != KIND_NONE && s.a.load(Relaxed) == gpio)
    }

    pub fn count(&self, gpio: u8) -> i32 {
        self.slot(gpio).map_or(0, |s| s.count.load(Relaxed))
    }

    pub fn set_stepper(&self, gpio: u8, target: i32, speed: u32) {
        if let Some(s) = self.slot(gpio) {
            s.target.store(target, Relaxed);
            s.speed.store(speed, Relaxed);
        }
    }
}

#[derive(Clone, Copy)]
enum Chan {
    None,
    Encoder { a: u8, b: u8, q: Quadrature },
    Stepper { step: u8, dir: u8, g: StepGen, out: (bool, bool) },
}

/// The fast loop's state. Call [`FastLoop::poll`] as often as possible.
pub struct FastLoop {
    generation: u32,
    chans: [Chan; MAX_FAST],
}

impl Default for FastLoop {
    fn default() -> Self {
        Self::new()
    }
}

impl FastLoop {
    pub const fn new() -> Self {
        FastLoop { generation: u32::MAX, chans: [Chan::None; MAX_FAST] }
    }

    /// Whether any channel is configured (when not, the caller may sleep).
    pub fn idle(&self) -> bool {
        self.chans.iter().all(|c| matches!(c, Chan::None))
    }

    /// One pass: reads encoder pins with `read`, and sets step/direction pins with
    /// `write` when they change.
    pub fn poll(&mut self, shared: &Shared, now_us: u64, read: impl Fn(u8) -> bool, mut write: impl FnMut(u8, bool)) {
        let generation = shared.generation.load(Relaxed);
        if generation != self.generation {
            self.generation = generation;
            for (c, s) in self.chans.iter_mut().zip(&shared.slots) {
                let (a, b) = (s.a.load(Relaxed), s.b.load(Relaxed));
                *c = match s.kind.load(Relaxed) {
                    KIND_ENCODER => Chan::Encoder { a, b, q: Quadrature::new(read(a), read(b)) },
                    KIND_STEPPER => {
                        write(a, false);
                        write(b, false);
                        Chan::Stepper { step: a, dir: b, g: StepGen::new(0), out: (false, false) }
                    }
                    _ => Chan::None,
                };
            }
        }
        for (c, s) in self.chans.iter_mut().zip(&shared.slots) {
            match c {
                Chan::None => {}
                Chan::Encoder { a, b, q } => {
                    let before = q.count;
                    q.update(read(*a), read(*b));
                    if q.count != before {
                        s.count.store(q.count, Relaxed);
                    }
                }
                Chan::Stepper { step, dir, g, out } => {
                    g.set(s.target.load(Relaxed), s.speed.load(Relaxed));
                    let before = g.pos;
                    let (st, d) = g.poll(now_us);
                    if d != out.1 {
                        write(*dir, d);
                    }
                    if st != out.0 {
                        write(*step, st);
                    }
                    *out = (st, d);
                    if g.pos != before {
                        s.count.store(g.pos, Relaxed);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadrature_counts_both_ways() {
        let mut q = Quadrature::new(false, false);
        // A leads B: 00 10 11 01 00, twice.
        for _ in 0..2 {
            for (a, b) in [(true, false), (true, true), (false, true), (false, false)] {
                q.update(a, b);
            }
        }
        assert_eq!(q.count, 8);
        for (a, b) in [(false, true), (true, true), (true, false), (false, false)] {
            q.update(a, b);
        }
        assert_eq!(q.count, 4);
        // No change, no count.
        q.update(false, false);
        assert_eq!(q.count, 4);
    }

    #[test]
    fn steps_stop_exactly_on_target() {
        let mut g = StepGen::new(0);
        g.set(10, 1000);
        let mut pulses = 0;
        let mut was = false;
        for t in 0..20_000u64 {
            let (s, d) = g.poll(t);
            assert!(d, "forward");
            if s && !was {
                pulses += 1;
            }
            was = s;
        }
        assert_eq!((pulses, g.pos), (10, 10));
        // 1000 steps/s: 10 steps take about 10 ms.
        let mut g = StepGen::new(0);
        g.set(1_000_000, 1000);
        for t in 0..10_000u64 {
            g.poll(t);
        }
        assert!((9..=11).contains(&g.pos), "{}", g.pos);
    }

    #[test]
    fn fast_loop_drives_pins_and_publishes_counts() {
        let shared = Shared::new();
        shared.configure([(KIND_ENCODER, 2, 3), (KIND_STEPPER, 10, 11)].into_iter());
        let mut fl = FastLoop::new();
        let pins = core::cell::Cell::new(0u64);
        let read = |g: u8| pins.get() & (1 << g) != 0;
        let mut levels = [false; 32];
        shared.set_stepper(10, -5, 2000);
        let mut rises = 0;
        for t in 0..20_000u64 {
            // Turn the encoder one cycle forward (A leads B) during the run.
            let (a, b) = match t {
                100..=199 => (1, 0),
                200..=299 => (1, 1),
                300..=399 => (0, 1),
                _ => (0, 0),
            };
            pins.set((pins.get() & !0b1100) | (a << 2) | (b << 3));
            fl.poll(&shared, t, read, |g, v| {
                if g == 10 && v && !levels[10] {
                    rises += 1;
                }
                levels[g as usize] = v;
            });
        }
        assert_eq!(shared.count(2), 4);
        assert_eq!(shared.count(10), -5);
        assert_eq!(rises, 5);
        assert!(!levels[11], "DIR low for reverse");
    }
}
