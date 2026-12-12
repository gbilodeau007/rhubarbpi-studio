//! IEC standard function blocks: timers, counters and edge detectors.
//!
//! Each has a fixed instance layout. The compiler uses [`fields`] to reach parameters
//! such as `#tmr.Q`; the VM uses the same offsets.

use crate::ops::{StdFb, Ty};

/// A named field of a standard FB instance: (name, type, byte offset, is_input).
pub type Field = (&'static str, Ty, u32, bool);

const TIMER: &[Field] = &[
    ("IN", Ty::Bool, 0, true),
    ("PT", Ty::I32, 4, true),
    ("Q", Ty::Bool, 8, false),
    ("ET", Ty::I32, 12, false),
];
// Internal timer state: start time (i64) at 16, previous IN at 24, running at 25.
const T_START: u32 = 16;
const T_PREV: u32 = 24;
const T_RUN: u32 = 25;

const COUNTER: &[Field] = &[
    ("CU", Ty::Bool, 0, true),
    ("CD", Ty::Bool, 1, true),
    ("R", Ty::Bool, 2, true),
    ("LD", Ty::Bool, 3, true),
    ("PV", Ty::I16, 4, true),
    ("QU", Ty::Bool, 6, false),
    ("QD", Ty::Bool, 7, false),
    ("CV", Ty::I16, 8, false),
];
const CTU: &[Field] = &[
    ("CU", Ty::Bool, 0, true),
    ("R", Ty::Bool, 2, true),
    ("PV", Ty::I16, 4, true),
    ("Q", Ty::Bool, 6, false),
    ("CV", Ty::I16, 8, false),
];
const CTD: &[Field] = &[
    ("CD", Ty::Bool, 1, true),
    ("LD", Ty::Bool, 3, true),
    ("PV", Ty::I16, 4, true),
    ("Q", Ty::Bool, 7, false),
    ("CV", Ty::I16, 8, false),
];
const C_PREV_CU: u32 = 10;
const C_PREV_CD: u32 = 11;

const TRIG: &[Field] = &[("CLK", Ty::Bool, 0, true), ("Q", Ty::Bool, 1, false)];
const TRIG_MEM: u32 = 2;

impl StdFb {
    pub const ALL: [StdFb; 8] =
        [StdFb::Ton, StdFb::Tof, StdFb::Tp, StdFb::Ctu, StdFb::Ctd, StdFb::Ctud, StdFb::RTrig, StdFb::FTrig];

    pub fn name(self) -> &'static str {
        match self {
            StdFb::Ton => "TON",
            StdFb::Tof => "TOF",
            StdFb::Tp => "TP",
            StdFb::Ctu => "CTU",
            StdFb::Ctd => "CTD",
            StdFb::Ctud => "CTUD",
            StdFb::RTrig => "R_TRIG",
            StdFb::FTrig => "F_TRIG",
        }
    }

    pub fn from_name(s: &str) -> Option<StdFb> {
        StdFb::ALL.into_iter().find(|f| f.name().eq_ignore_ascii_case(s))
    }

    /// Instance size in bytes (a multiple of 8).
    pub fn size(self) -> u32 {
        match self {
            StdFb::Ton | StdFb::Tof | StdFb::Tp => 32,
            StdFb::Ctu | StdFb::Ctd | StdFb::Ctud => 16,
            StdFb::RTrig | StdFb::FTrig => 8,
        }
    }

    /// The parameters visible to programs.
    pub fn fields(self) -> &'static [Field] {
        match self {
            StdFb::Ton | StdFb::Tof | StdFb::Tp => TIMER,
            StdFb::Ctu => CTU,
            StdFb::Ctd => CTD,
            StdFb::Ctud => COUNTER,
            StdFb::RTrig | StdFb::FTrig => TRIG,
        }
    }

    pub fn field(self, name: &str) -> Option<Field> {
        self.fields().iter().copied().find(|f| f.0.eq_ignore_ascii_case(name))
    }

    /// The input driven by ladder power flow (IN, CU, CD, CLK).
    pub fn power_input(self) -> &'static str {
        match self {
            StdFb::Ton | StdFb::Tof | StdFb::Tp => "IN",
            StdFb::Ctu | StdFb::Ctud => "CU",
            StdFb::Ctd => "CD",
            StdFb::RTrig | StdFb::FTrig => "CLK",
        }
    }

    /// The output that continues ladder power flow.
    pub fn power_output(self) -> &'static str {
        match self {
            StdFb::Ctud => "QU",
            _ => "Q",
        }
    }
}

/// Byte-level access to an instance, implemented by the VM.
pub trait InstanceMem {
    fn get_bool(&self, byte: u32) -> bool;
    fn set_bool(&mut self, byte: u32, v: bool);
    fn get_i32(&self, byte: u32) -> i32;
    fn set_i32(&mut self, byte: u32, v: i32);
    fn get_i16(&self, byte: u32) -> i16;
    fn set_i16(&mut self, byte: u32, v: i16);
    fn get_i64(&self, byte: u32) -> i64;
    fn set_i64(&mut self, byte: u32, v: i64);
}

/// Runs one call of a standard FB on the instance at byte address `at`. `now` is
/// the PLC clock in milliseconds.
pub fn execute(fb: StdFb, m: &mut impl InstanceMem, at: u32, now: i64) {
    match fb {
        StdFb::Ton | StdFb::Tof | StdFb::Tp => timer(fb, m, at, now),
        StdFb::Ctu | StdFb::Ctd | StdFb::Ctud => counter(fb, m, at),
        StdFb::RTrig | StdFb::FTrig => {
            let clk = m.get_bool(at);
            let prev = m.get_bool(at + TRIG_MEM);
            let q = if fb == StdFb::RTrig { clk && !prev } else { !clk && prev };
            m.set_bool(at + 1, q);
            m.set_bool(at + TRIG_MEM, clk);
        }
    }
}

fn timer(fb: StdFb, m: &mut impl InstanceMem, at: u32, now: i64) {
    let input = m.get_bool(at);
    let pt = m.get_i32(at + 4).max(0) as i64;
    let prev = m.get_bool(at + T_PREV);
    let running = m.get_bool(at + T_RUN);
    let start = m.get_i64(at + T_START);
    let elapsed = |s: i64| (now - s).clamp(0, pt);
    let (q, et, run, start) = match fb {
        StdFb::Ton => {
            if input {
                let s = if prev { start } else { now };
                let et = elapsed(s);
                (et >= pt, et, true, s)
            } else {
                (false, 0, false, start)
            }
        }
        StdFb::Tof => {
            if input {
                (true, 0, false, start)
            } else if prev || running {
                let s = if prev { now } else { start };
                let et = elapsed(s);
                let done = et >= pt;
                (!done, et, !done, s)
            } else {
                // Off and timed out: ET holds PT until IN comes back.
                let et = if m.get_bool(at + 8) { 0 } else { m.get_i32(at + 12) as i64 };
                (false, et, false, start)
            }
        }
        StdFb::Tp => {
            if running {
                let et = elapsed(start);
                if et >= pt { (false, pt, false, start) } else { (true, et, true, start) }
            } else if input && !prev {
                let et = elapsed(now);
                if pt == 0 { (false, 0, false, now) } else { (true, et, true, now) }
            } else if input {
                // Pulse finished but IN still on: ET stays at PT.
                (false, m.get_i32(at + 12) as i64, false, start)
            } else {
                (false, 0, false, start)
            }
        }
        _ => unreachable!(),
    };
    m.set_bool(at + 8, q);
    m.set_i32(at + 12, et as i32);
    m.set_bool(at + T_PREV, input);
    m.set_bool(at + T_RUN, run);
    m.set_i64(at + T_START, start);
}

fn counter(fb: StdFb, m: &mut impl InstanceMem, at: u32) {
    let cu = m.get_bool(at);
    let cd = m.get_bool(at + 1);
    let r = m.get_bool(at + 2);
    let ld = m.get_bool(at + 3);
    let pv = m.get_i16(at + 4);
    let mut cv = m.get_i16(at + 8);
    let up = cu && !m.get_bool(at + C_PREV_CU) && fb != StdFb::Ctd;
    let down = cd && !m.get_bool(at + C_PREV_CD) && fb != StdFb::Ctu;
    if r && fb != StdFb::Ctd {
        cv = 0;
    } else if ld && fb != StdFb::Ctu {
        cv = pv;
    } else {
        if up && cv < i16::MAX {
            cv += 1;
        }
        if down && cv > i16::MIN {
            cv -= 1;
        }
    }
    m.set_i16(at + 8, cv);
    m.set_bool(at + 6, cv >= pv);
    m.set_bool(at + 7, cv <= 0);
    m.set_bool(at + C_PREV_CU, cu);
    m.set_bool(at + C_PREV_CD, cd);
}
