//! IEC standard function blocks (timers, counters, edge detectors) and the technology
//! objects (TPOs): ramp function generator, RC servo, stepper motor, encoders,
//! NeoPixel LED strings and serial telegrams.
//!
//! Each has a fixed instance layout. The compiler uses [`fields`] to reach parameters
//! such as `#tmr.Q`; the VM uses the same offsets.

use crate::ops::{StdFb, Ty};

/// What a field of a standard FB instance is to programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    /// Set by the call.
    In,
    /// Set by the FB.
    Out,
    /// Configuration: not a call parameter, but readable and writable as a member.
    Config,
}

/// A named field of a standard FB instance: (name, type, byte offset, kind).
pub type Field = (&'static str, Ty, u32, Param);

const TIMER: &[Field] = &[
    ("IN", Ty::Bool, 0, Param::In),
    ("PT", Ty::I32, 4, Param::In),
    ("Q", Ty::Bool, 8, Param::Out),
    ("ET", Ty::I32, 12, Param::Out),
];
// Internal timer state: start time (i64) at 16, previous IN at 24, running at 25.
const T_START: u32 = 16;
const T_PREV: u32 = 24;
const T_RUN: u32 = 25;

const COUNTER: &[Field] = &[
    ("CU", Ty::Bool, 0, Param::In),
    ("CD", Ty::Bool, 1, Param::In),
    ("R", Ty::Bool, 2, Param::In),
    ("LD", Ty::Bool, 3, Param::In),
    ("PV", Ty::I16, 4, Param::In),
    ("QU", Ty::Bool, 6, Param::Out),
    ("QD", Ty::Bool, 7, Param::Out),
    ("CV", Ty::I16, 8, Param::Out),
];
const CTU: &[Field] = &[
    ("CU", Ty::Bool, 0, Param::In),
    ("R", Ty::Bool, 2, Param::In),
    ("PV", Ty::I16, 4, Param::In),
    ("Q", Ty::Bool, 6, Param::Out),
    ("CV", Ty::I16, 8, Param::Out),
];
const CTD: &[Field] = &[
    ("CD", Ty::Bool, 1, Param::In),
    ("LD", Ty::Bool, 3, Param::In),
    ("PV", Ty::I16, 4, Param::In),
    ("Q", Ty::Bool, 7, Param::Out),
    ("CV", Ty::I16, 8, Param::Out),
];
const C_PREV_CU: u32 = 10;
const C_PREV_CD: u32 = 11;

const TRIG: &[Field] = &[("CLK", Ty::Bool, 0, Param::In), ("Q", Ty::Bool, 1, Param::Out)];
const TRIG_MEM: u32 = 2;

const RFG: &[Field] = &[
    ("SP", Ty::F32, 0, Param::In),
    ("Run", Ty::Bool, 4, Param::In),
    ("Disable", Ty::Bool, 5, Param::In),
    ("SP_Out", Ty::F32, 8, Param::Out),
    ("At_SP", Ty::Bool, 12, Param::Out),
    ("AccRate", Ty::F32, 16, Param::Config),
    ("DecRate", Ty::F32, 20, Param::Config),
    ("MaxValue", Ty::F32, 24, Param::Config),
    ("MinValue", Ty::F32, 28, Param::Config),
];
// Internal: time of the last call (i64) and whether there was one.
const RFG_LAST: u32 = 32;
const RFG_INIT: u32 = 40;

const SERVO: &[Field] = &[
    ("Move", Ty::Bool, 0, Param::In),
    ("Position", Ty::F32, 4, Param::In),
    ("Pulse", Ty::I16, 8, Param::Out),
    ("InPos", Ty::Bool, 10, Param::Out),
    ("ActPos", Ty::F32, 12, Param::Out),
    ("AccRate", Ty::F32, 16, Param::Config),
    ("DecRate", Ty::F32, 20, Param::Config),
    ("Range", Ty::F32, 24, Param::Config),
    ("Unit", Ty::I16, 28, Param::Config),
    ("MinPulse", Ty::I16, 30, Param::Config),
    ("MaxPulse", Ty::I16, 32, Param::Config),
];
const SERVO_LAST: u32 = 40;
const SERVO_INIT: u32 = 48;

const STEPPER: &[Field] = &[
    ("Move", Ty::Bool, 0, Param::In),
    ("Jog_Fwd", Ty::Bool, 1, Param::In),
    ("Jog_Bwd", Ty::Bool, 2, Param::In),
    ("Home", Ty::Bool, 3, Param::In),
    ("Position", Ty::F32, 4, Param::In),
    ("ActSteps", Ty::I32, 8, Param::In),
    ("Target", Ty::I32, 12, Param::Out),
    ("Speed", Ty::I32, 16, Param::Out),
    ("ActPos", Ty::F32, 20, Param::Out),
    ("InPos", Ty::Bool, 24, Param::Out),
    ("Busy", Ty::Bool, 25, Param::Out),
    ("StepsPerUnit", Ty::F32, 28, Param::Config),
    ("MaxSpeed", Ty::F32, 32, Param::Config),
    ("Acc", Ty::F32, 36, Param::Config),
    ("Dec", Ty::F32, 40, Param::Config),
    ("JogSpeed", Ty::F32, 44, Param::Config),
    ("HomePos", Ty::F32, 48, Param::Config),
];
// Internal: speed in steps/s (signed), step count at position 0, previous Home.
const STEP_V: u32 = 52;
const STEP_OFFSET: u32 = 56;
const STEP_PREV_HOME: u32 = 60;
const STEP_LAST: u32 = 64;
const STEP_INIT: u32 = 72;

const ENC_DIAL: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Set", Ty::Bool, 1, Param::In),
    ("Count", Ty::I32, 4, Param::In),
    ("SetValue", Ty::F32, 8, Param::In),
    ("Value", Ty::F32, 12, Param::Out),
    ("Changed", Ty::Bool, 16, Param::Out),
    ("CountsPerDetent", Ty::I16, 20, Param::Config),
    ("AtLimit", Ty::I16, 22, Param::Config),
    ("Step", Ty::F32, 24, Param::Config),
    ("MinValue", Ty::F32, 28, Param::Config),
    ("MaxValue", Ty::F32, 32, Param::Config),
    ("Initial", Ty::F32, 36, Param::Config),
];
// Internal: count at the previous call, counts not yet making a detent, called before.
const DIAL_LAST: u32 = 40;
const DIAL_ACC: u32 = 44;
const DIAL_INIT: u32 = 48;

const ENC_POS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Home", Ty::Bool, 1, Param::In),
    ("Count", Ty::I32, 4, Param::In),
    ("Position", Ty::F32, 8, Param::Out),
    ("Velocity", Ty::F32, 12, Param::Out),
    ("Homed", Ty::Bool, 16, Param::Out),
    ("CountsPerUnit", Ty::F32, 20, Param::Config),
    ("HomePos", Ty::F32, 24, Param::Config),
    ("Direction", Ty::I16, 28, Param::Config),
    ("VelFilter", Ty::F32, 32, Param::Config),
];
// Internal: count at HomePos, count at the previous call, previous Home, homed.
const POS_OFFSET: u32 = 36;
const POS_LAST_COUNT: u32 = 40;
const POS_PREV_HOME: u32 = 44;
const POS_HOMED: u32 = 45;
const POS_LAST: u32 = 48;
const POS_INIT: u32 = 56;

/// Most LEDs in a NeoPixel string.
pub const NEO_MAX: usize = 300;
const NEO: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Set", Ty::Bool, 1, Param::In),
    ("Index", Ty::I16, 2, Param::In),
    ("Mode", Ty::I16, 4, Param::In),
    ("Color", Ty::U32, 8, Param::In),
    ("Color2", Ty::U32, 12, Param::In),
    ("Value", Ty::F32, 16, Param::In),
    ("Active", Ty::Bool, 20, Param::Out),
    ("Count", Ty::I16, 22, Param::Config),
    ("Brightness", Ty::F32, 24, Param::Config),
    ("Speed", Ty::F32, 28, Param::Config),
    ("ColorOrder", Ty::I16, 32, Param::Config),
    ("Pin", Ty::I16, 34, Param::Config),
];
// Internal: animation phase, time of the last call, called before.
const NEO_PHASE: u32 = 36;
const NEO_LAST: u32 = 40;
const NEO_INIT: u32 = 48;
/// What the runtime sends: the LED count (u16) here, then 3 bytes per LED in wire
/// order with the brightness applied, from [`NEO_HEADER`] + 4.
pub const NEO_HEADER: u32 = 56;
const NEO_WIRE: u32 = NEO_HEADER + 4;
/// The colours set in manual mode (RGB, 3 bytes per LED), kept between calls.
const NEO_RAW: u32 = NEO_WIRE + 3 * NEO_MAX as u32;

impl StdFb {
    /// In image encoding order: new kinds go at the end.
    pub const ALL: [StdFb; 27] = [
        StdFb::Ton,
        StdFb::Tof,
        StdFb::Tp,
        StdFb::Ctu,
        StdFb::Ctd,
        StdFb::Ctud,
        StdFb::RTrig,
        StdFb::FTrig,
        StdFb::Rfg,
        StdFb::RcServo,
        StdFb::Stepper,
        StdFb::EncDial,
        StdFb::EncPos,
        StdFb::NeoPixel,
        StdFb::System,
        StdFb::Serial,
        StdFb::WebServer,
        StdFb::Clock,
        StdFb::OpcUa,
        StdFb::ModbusServer,
        StdFb::ModbusClient,
        StdFb::LogixClient,
        StdFb::Csv,
        StdFb::RtuMaster,
        StdFb::RtuSlave,
        StdFb::EtherNetIp,
        StdFb::Profinet,
    ];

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
            StdFb::Rfg => "TPO_RFG",
            StdFb::RcServo => "TPO_RCServo",
            StdFb::Stepper => "TPO_Stepper",
            StdFb::EncDial => "TPO_EncDial",
            StdFb::EncPos => "TPO_EncPos",
            StdFb::NeoPixel => "TPO_NeoPixel",
            // Not an identifier, so no program can name it.
            StdFb::System => "SYS$TAGS",
            StdFb::Serial => "TPO_Serial",
            StdFb::WebServer => "TPO_WebServer",
            StdFb::Clock => "SYS$CLOCK",
            StdFb::OpcUa => "TPO_OPCUA",
            StdFb::ModbusServer => "TPO_ModbusServer",
            StdFb::ModbusClient => "TPO_ModbusClient",
            StdFb::LogixClient => "TPO_LogixClient",
            StdFb::Csv => "TPO_CSV",
            StdFb::RtuMaster => "TPO_ModbusRTUMaster",
            StdFb::RtuSlave => "TPO_ModbusRTUSlave",
            StdFb::EtherNetIp => "TPO_EtherNetIP",
            StdFb::Profinet => "TPO_Profinet",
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
            StdFb::Rfg => 48,
            StdFb::RcServo => 56,
            StdFb::Stepper => 80,
            StdFb::EncDial => 56,
            StdFb::EncPos => 64,
            StdFb::NeoPixel => (NEO_RAW + 3 * NEO_MAX as u32).next_multiple_of(8),
            StdFb::System => 8,
            StdFb::Serial => crate::serial::SIZE.next_multiple_of(8),
            StdFb::WebServer => crate::web::SIZE,
            StdFb::Clock => 16,
            StdFb::OpcUa => crate::opcua::SIZE,
            StdFb::ModbusServer => crate::modbus::SERVER_SIZE,
            StdFb::ModbusClient => crate::modbus::CLIENT_SIZE,
            StdFb::LogixClient => crate::logix::SIZE,
            StdFb::Csv => crate::csv::SIZE,
            StdFb::RtuMaster => crate::rtu::MASTER_SIZE,
            StdFb::RtuSlave => crate::rtu::SLAVE_SIZE,
            StdFb::EtherNetIp => crate::enip::SIZE,
            StdFb::Profinet => crate::pndev::SIZE,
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
            StdFb::Rfg => RFG,
            StdFb::RcServo => SERVO,
            StdFb::Stepper => STEPPER,
            StdFb::EncDial => ENC_DIAL,
            StdFb::EncPos => ENC_POS,
            StdFb::NeoPixel => NEO,
            StdFb::System | StdFb::Clock => &[],
            StdFb::Serial => crate::serial::FIELDS,
            StdFb::WebServer => crate::web::FIELDS,
            StdFb::OpcUa => crate::opcua::FIELDS,
            StdFb::ModbusServer => crate::modbus::SERVER_FIELDS,
            StdFb::ModbusClient => crate::modbus::CLIENT_FIELDS,
            StdFb::LogixClient => crate::logix::FIELDS,
            StdFb::Csv => crate::csv::FIELDS,
            StdFb::RtuMaster => crate::rtu::MASTER_FIELDS,
            StdFb::RtuSlave => crate::rtu::SLAVE_FIELDS,
            StdFb::EtherNetIp => crate::enip::FIELDS,
            StdFb::Profinet => crate::pndev::FIELDS,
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
            StdFb::Rfg => "Run",
            StdFb::RcServo | StdFb::Stepper => "Move",
            StdFb::EncDial | StdFb::EncPos | StdFb::NeoPixel | StdFb::Serial | StdFb::WebServer | StdFb::OpcUa | StdFb::ModbusServer | StdFb::ModbusClient | StdFb::LogixClient | StdFb::RtuMaster | StdFb::RtuSlave | StdFb::EtherNetIp | StdFb::Profinet => "Enable",
            StdFb::Csv => "Req",
            StdFb::System | StdFb::Clock => "",
        }
    }

    /// The output that continues ladder power flow.
    pub fn power_output(self) -> &'static str {
        match self {
            StdFb::Ctud => "QU",
            StdFb::Rfg => "At_SP",
            StdFb::RcServo | StdFb::Stepper => "InPos",
            StdFb::EncDial => "Changed",
            StdFb::EncPos => "Homed",
            StdFb::NeoPixel => "Active",
            StdFb::Serial => "Valid",
            StdFb::WebServer | StdFb::OpcUa | StdFb::ModbusServer | StdFb::RtuSlave => "Active",
            StdFb::ModbusClient | StdFb::LogixClient | StdFb::EtherNetIp | StdFb::Profinet => "Connected",
            StdFb::Csv => "Done",
            StdFb::RtuMaster => "PortOpen",
            _ => "Q",
        }
    }
}

/// Byte-level access to an instance, implemented by the VM.
pub trait InstanceMem {
    /// Unix time (UTC, ms) minus the PLC clock, when the device knows the date and time.
    fn wall_offset(&self) -> Option<i64> {
        None
    }
    fn get_bool(&self, byte: u32) -> bool;
    fn set_bool(&mut self, byte: u32, v: bool);
    fn get_i32(&self, byte: u32) -> i32;
    fn set_i32(&mut self, byte: u32, v: i32);
    fn get_i16(&self, byte: u32) -> i16;
    fn set_i16(&mut self, byte: u32, v: i16);
    fn get_i64(&self, byte: u32) -> i64;
    fn set_i64(&mut self, byte: u32, v: i64);
    fn get_u8(&self, byte: u32) -> u8 {
        self.get_i16(byte) as u16 as u8
    }
    fn set_u8(&mut self, byte: u32, v: u8) {
        let hi = self.get_i16(byte) as u16 & 0xFF00;
        self.set_i16(byte, (hi | v as u16) as i16);
    }
    fn get_f32(&self, byte: u32) -> f32 {
        f32::from_bits(self.get_i32(byte) as u32)
    }
    fn set_f32(&mut self, byte: u32, v: f32) {
        self.set_i32(byte, v.to_bits() as i32);
    }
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
        StdFb::Rfg => rfg(m, at, now),
        StdFb::RcServo => servo(m, at, now),
        StdFb::Stepper => stepper(m, at, now),
        StdFb::EncDial => enc_dial(m, at),
        StdFb::EncPos => enc_pos(m, at, now),
        StdFb::NeoPixel => neopixel(m, at, now),
        StdFb::System => system(m, at, now),
        StdFb::Serial => crate::serial::execute(m, at, now),
        StdFb::WebServer => crate::web::execute(m, at, now),
        StdFb::Clock => clock(m, at, now),
        StdFb::OpcUa => crate::opcua::execute(m, at, now),
        StdFb::ModbusServer => crate::modbus::server_execute(m, at, now),
        StdFb::ModbusClient => crate::modbus::client_execute(m, at, now),
        StdFb::LogixClient => crate::logix::execute(m, at, now),
        StdFb::Csv => crate::csv::execute(m, at, now),
        StdFb::RtuMaster => crate::rtu::master_execute(m, at, now),
        StdFb::RtuSlave => crate::rtu::slave_execute(m, at, now),
        StdFb::EtherNetIp => crate::enip::execute(m, at, now),
        StdFb::Profinet => crate::pndev::execute(m, at, now),
    }
}

/// Seconds since the previous call of the instance (0 on the first one).
fn elapsed_s(m: &mut impl InstanceMem, last_at: u32, init_at: u32, now: i64) -> f32 {
    let dt = if m.get_bool(init_at) { (now - m.get_i64(last_at)).max(0) } else { 0 };
    m.set_i64(last_at, now);
    m.set_bool(init_at, true);
    dt as f32 / 1000.0
}

fn limit(v: f32, lo: f32, hi: f32) -> f32 {
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    if !v.is_finite() {
        lo.max(0.0).min(hi)
    } else if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// One step of a ramp from `cur` towards `target`: at `acc` per second while moving
/// away from 0, at `dec` while moving towards 0. A rate of 0 or less jumps at once.
/// A ramp that crosses 0 stops there for this step and continues at `acc`.
pub fn ramp(cur: f32, target: f32, acc: f32, dec: f32, dt_s: f32) -> f32 {
    if !cur.is_finite() {
        return target;
    }
    if cur == target {
        return cur;
    }
    let away = (target > cur && cur >= 0.0) || (target < cur && cur <= 0.0);
    let rate = if away { acc } else { dec };
    if rate <= 0.0 || !rate.is_finite() {
        return target;
    }
    let step = rate * dt_s;
    let next = if target > cur { (cur + step).min(target) } else { (cur - step).max(target) };
    if !away && ((cur > 0.0 && next < 0.0) || (cur < 0.0 && next > 0.0)) { 0.0 } else { next }
}

fn rfg(m: &mut impl InstanceMem, at: u32, now: i64) {
    let dt = elapsed_s(m, at + RFG_LAST, at + RFG_INIT, now);
    let run = m.get_bool(at + 4);
    let sp = limit(m.get_f32(at), m.get_f32(at + 28), m.get_f32(at + 24));
    let target = if run { sp } else { 0.0 };
    let out = if m.get_bool(at + 5) {
        target
    } else {
        ramp(m.get_f32(at + 8), target, m.get_f32(at + 16), m.get_f32(at + 20), dt)
    };
    m.set_f32(at + 8, out);
    m.set_bool(at + 12, run && out == sp);
}

fn servo(m: &mut impl InstanceMem, at: u32, now: i64) {
    let first = !m.get_bool(at + SERVO_INIT);
    let dt = elapsed_s(m, at + SERVO_LAST, at + SERVO_INIT, now);
    let span = if m.get_i16(at + 28) == 1 { 100.0 } else { m.get_f32(at + 24).max(0.0) };
    let pos = limit(m.get_f32(at + 4), 0.0, span);
    // No feedback: on the first call the servo is taken to be at the setpoint already.
    let mut act = if first { pos } else { limit(m.get_f32(at + 12), 0.0, span) };
    if m.get_bool(at) {
        act = ramp(act, pos, m.get_f32(at + 16), m.get_f32(at + 20), dt);
    }
    let (lo, hi) = (m.get_i16(at + 30) as f32, m.get_i16(at + 32) as f32);
    let frac = if span > 0.0 { act / span } else { 0.0 };
    let pulse = libm::roundf(lo + frac * (hi - lo)).clamp(0.0, i16::MAX as f32);
    m.set_f32(at + 12, act);
    m.set_i16(at + 8, pulse as i16);
    m.set_bool(at + 10, act == pos);
}

/// Far enough that the step generator never gets there: for jogging and stopping.
const FAR: i64 = 1 << 30;

fn stepper(m: &mut impl InstanceMem, at: u32, now: i64) {
    let first = !m.get_bool(at + STEP_INIT);
    let dt = elapsed_s(m, at + STEP_LAST, at + STEP_INIT, now);
    let spu = m.get_f32(at + 28);
    let spu = if spu.is_finite() && spu != 0.0 { spu } else { 1.0 };
    let act = m.get_i32(at + 8) as i64;
    let to_steps = |units: f32| -> i64 { libm::roundf((units * spu).clamp(-1.0e9, 1.0e9)) as i64 };
    let rate = |v: f32| -> f32 { if v.is_finite() { (v * spu).abs() } else { 0.0 } };
    // Homing sets the current position to HomePos; it doesn't move the motor.
    let home = m.get_bool(at + 3);
    if first || (home && !m.get_bool(at + STEP_PREV_HOME)) {
        m.set_i32(at + STEP_OFFSET, (act - to_steps(m.get_f32(at + 48))) as i32);
        m.set_f32(at + STEP_V, 0.0);
    }
    m.set_bool(at + STEP_PREV_HOME, home);
    let offset = m.get_i32(at + STEP_OFFSET) as i64;
    let vmax = rate(m.get_f32(at + 32));
    let (acc, dec) = (rate(m.get_f32(at + 36)), rate(m.get_f32(at + 40)));
    let mut v = m.get_f32(at + STEP_V);
    if !v.is_finite() {
        v = 0.0;
    }
    let mv = m.get_bool(at);
    let (fwd, bwd) = (m.get_bool(at + 1), m.get_bool(at + 2));
    let goal = to_steps(m.get_f32(at + 4)) + offset;
    // Where to head for, and the speed wanted now (signed, steps/s).
    let (target, want) = if mv {
        let rem = (goal - act) as f32;
        // The fastest speed that still stops at the goal (at once if Dec is 0).
        let stop = if dec > 0.0 { libm::sqrtf(2.0 * dec * rem.abs()) } else { f32::INFINITY };
        (goal, rem.signum() * vmax.min(stop) * (rem != 0.0) as i32 as f32)
    } else if fwd != bwd {
        let jog = rate(m.get_f32(at + 44)).min(if vmax > 0.0 { vmax } else { f32::INFINITY });
        let dir = if fwd { 1.0 } else { -1.0 };
        (act + dir as i64 * FAR, dir * jog)
    } else {
        (act + v.signum() as i64 * FAR, 0.0)
    };
    v = ramp(v, want, acc, dec, dt);
    // Still moving the other way: keep going that way while slowing down.
    let reversing = v != 0.0 && (target - act).signum() != v.signum() as i64;
    let target = if reversing { act + v.signum() as i64 * FAR } else { target };
    let mut speed = v.abs();
    if mv && !reversing && act != goal {
        // Creep in at the speed that stops within one step, rather than never arriving.
        let creep = if dec > 0.0 { libm::sqrtf(2.0 * dec) } else { vmax };
        speed = speed.max(creep.min(vmax));
    }
    let speed = libm::roundf(speed).clamp(0.0, 1.0e6) as i32;
    m.set_f32(at + STEP_V, v);
    m.set_i32(at + 12, target.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
    m.set_i32(at + 16, speed);
    m.set_f32(at + 20, (act - offset) as f32 / spu);
    m.set_bool(at + 24, mv && act == goal);
    m.set_bool(at + 25, speed > 0 && act != target);
}

fn enc_dial(m: &mut impl InstanceMem, at: u32) {
    let count = m.get_i32(at + 4);
    let (lo, hi) = {
        let (a, b) = (m.get_f32(at + 28), m.get_f32(at + 32));
        if a <= b { (a, b) } else { (b, a) }
    };
    let step = m.get_f32(at + 24);
    let wrap = m.get_i16(at + 22) == 1;
    let fit = |v: f32| -> f32 {
        if wrap && step > 0.0 && v.is_finite() {
            let span = hi - lo + step;
            lo + libm::fmodf(libm::fmodf(v - lo, span) + span, span)
        } else {
            limit(v, lo, hi)
        }
    };
    let prev = m.get_f32(at + 12);
    if !m.get_bool(at + DIAL_INIT) {
        m.set_bool(at + DIAL_INIT, true);
        m.set_i32(at + DIAL_LAST, count);
        m.set_i32(at + DIAL_ACC, 0);
        m.set_f32(at + 12, limit(m.get_f32(at + 36), lo, hi));
        m.set_bool(at + 16, false);
        return;
    }
    let delta = count.wrapping_sub(m.get_i32(at + DIAL_LAST));
    m.set_i32(at + DIAL_LAST, count);
    let mut value = prev;
    if m.get_bool(at + 1) {
        value = limit(m.get_f32(at + 8), lo, hi);
        m.set_i32(at + DIAL_ACC, 0);
    } else if m.get_bool(at) {
        let per = (m.get_i16(at + 20) as i32).max(1);
        let acc = m.get_i32(at + DIAL_ACC).saturating_add(delta);
        let detents = acc / per;
        m.set_i32(at + DIAL_ACC, acc - detents * per);
        if detents != 0 {
            value = fit(value + detents as f32 * step);
        }
    }
    m.set_f32(at + 12, value);
    m.set_bool(at + 16, value != prev);
}

fn enc_pos(m: &mut impl InstanceMem, at: u32, now: i64) {
    let first = !m.get_bool(at + POS_INIT);
    let dt = elapsed_s(m, at + POS_LAST, at + POS_INIT, now);
    let count = m.get_i32(at + 4);
    let home = m.get_bool(at + 1);
    if first || (home && !m.get_bool(at + POS_PREV_HOME)) {
        m.set_i32(at + POS_OFFSET, count);
        m.set_bool(at + POS_HOMED, !first || home);
        m.set_i32(at + POS_LAST_COUNT, count);
    }
    m.set_bool(at + POS_PREV_HOME, home);
    let cpu = m.get_f32(at + 20);
    let cpu = if cpu.is_finite() && cpu != 0.0 { cpu } else { 1.0 };
    let sign = if m.get_i16(at + 28) == 1 { -1.0 } else { 1.0 };
    let from_home = count.wrapping_sub(m.get_i32(at + POS_OFFSET));
    m.set_f32(at + 8, m.get_f32(at + 24) + sign * from_home as f32 / cpu);
    if dt > 0.0 {
        let moved = count.wrapping_sub(m.get_i32(at + POS_LAST_COUNT));
        let raw = sign * moved as f32 / cpu / dt;
        let tau = m.get_f32(at + 32);
        let k = if tau > 0.0 && tau.is_finite() { (dt / tau).min(1.0) } else { 1.0 };
        let v = m.get_f32(at + 12);
        let v = if v.is_finite() { v } else { 0.0 };
        m.set_f32(at + 12, v + (raw - v) * k);
    }
    m.set_i32(at + POS_LAST_COUNT, count);
    m.set_bool(at + 16, m.get_bool(at) && m.get_bool(at + POS_HOMED));
}

/// The system tags, one byte each in the system area: always on, always off, then
/// square-wave clocks (half the period on, half off) with these periods in ms.
pub const SYSTEM_CLOCKS_MS: [i64; 4] = [30, 100, 1000, 2000];

fn system(m: &mut impl InstanceMem, at: u32, now: i64) {
    m.set_bool(at, true);
    m.set_bool(at + 1, false);
    for (i, p) in SYSTEM_CLOCKS_MS.iter().enumerate() {
        m.set_bool(at + 2 + i as u32, now.rem_euclid(*p) < p / 2);
    }
}

// The clock instance: what the date and time system tags read, and the time zone the
// compiler stores for the device.
pub const CLOCK_TOD: u32 = 0; // Time_Of_Day (u32, ms since midnight, local)
pub const CLOCK_DATE: u32 = 4; // Date (u16, days since 1990-01-01, local)
pub const CLOCK_WEEKDAY: u32 = 6; // Int: 1 = Sunday … 7 = Saturday
pub const CLOCK_VALID: u32 = 8; // Bool: the device knows the date and time
pub const CLOCK_DST: u32 = 10; // u8: summer time rule, see `DstRule`
pub const CLOCK_OFFSET: u32 = 12; // i32: standard time minus UTC, minutes

/// Summer (daylight saving) time rules, by value of the clock's DST byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DstRule {
    None = 0,
    /// Last Sunday of March to last Sunday of October, at 01:00 UTC.
    Europe = 1,
    /// Second Sunday of March to first Sunday of November, at 02:00 local time.
    NorthAmerica = 2,
}

/// Unix days (since 1970-01-01) of the `n`th (1-based) Sunday of a month, or of the
/// last one when `n` is 0.
fn sunday(y: i64, m: i64, n: i64) -> i64 {
    let days = |y: i64, m: i64, d: i64| {
        let y = if m <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
        era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
    };
    // 1970-01-01 was a Thursday; (days + 4) mod 7 = 0 on Sundays.
    if n == 0 {
        let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        let last = days(ny, nm, 1) - 1;
        last - (last + 4).rem_euclid(7)
    } else {
        let first = days(y, m, 1);
        first + (7 - (first + 4).rem_euclid(7)) % 7 + 7 * (n - 1)
    }
}

/// The year of a Unix day.
fn year_of(days: i64) -> i64 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    yoe + era * 400 + if mp >= 10 { 1 } else { 0 }
}

/// Local time (Unix ms) for a UTC time, a standard offset and a summer time rule.
pub fn local_time(utc_ms: i64, offset_min: i32, dst: u8) -> i64 {
    const H: i64 = 3_600_000;
    const DAY: i64 = 86_400_000;
    let std = utc_ms + offset_min as i64 * 60_000;
    let y = year_of(std.div_euclid(DAY));
    let summer = match dst {
        1 => {
            let (a, b) = (sunday(y, 3, 0) * DAY + H, sunday(y, 10, 0) * DAY + H);
            (a..b).contains(&utc_ms)
        }
        2 => {
            // 02:00 standard time in March, 02:00 summer time (01:00 standard) in November.
            let (a, b) = (sunday(y, 3, 2) * DAY + 2 * H, sunday(y, 11, 1) * DAY + H);
            (a..b).contains(&std)
        }
        _ => false,
    };
    if summer { std + H } else { std }
}

/// UTC (Unix ms) for a local time (Unix ms as if local were UTC): the inverse of
/// [`local_time`]. In the hour repeated when summer time ends it picks the first
/// (summer) one; a time skipped when it starts is taken as standard time.
pub fn utc_time(local_ms: i64, offset_min: i32, dst: u8) -> i64 {
    let std = local_ms - offset_min as i64 * 60_000;
    let summer = std - 3_600_000;
    if local_time(summer, offset_min, dst) == local_ms { summer } else { std }
}

/// SET_CLOCK results.
pub const SET_CLOCK_DONE: i16 = 0;
/// The device has network time, which wins: the clock was not changed.
pub const SET_CLOCK_NETWORK: i16 = 1;
/// The date is before 2024 or the time of day is not below 24:00: not changed.
pub const SET_CLOCK_INVALID: i16 = 2;

/// Earliest wall clock taken as set (2024-01-01): before that the device has
/// most likely not been told the time yet.
pub const CLOCK_SET_AFTER_MS: i64 = 1_704_067_200_000;

fn clock(m: &mut impl InstanceMem, at: u32, now: i64) {
    let Some(off) = m.wall_offset().filter(|o| now + o >= CLOCK_SET_AFTER_MS) else {
        m.set_bool(at + CLOCK_VALID, false);
        return;
    };
    let local = local_time(now + off, m.get_i32(at + CLOCK_OFFSET), m.get_u8(at + CLOCK_DST));
    let days = local.div_euclid(86_400_000);
    m.set_i32(at + CLOCK_TOD, local.rem_euclid(86_400_000) as i32);
    m.set_i16(at + CLOCK_DATE, (days - 7305).clamp(0, 65_378) as u16 as i16);
    m.set_i16(at + CLOCK_WEEKDAY, ((days + 4).rem_euclid(7) + 1) as i16);
    m.set_bool(at + CLOCK_VALID, true);
}

/// NeoPixel modes, by value of the Mode input.
pub const NEO_MODES: &[&str] = &["off", "solid", "blink", "bar graph", "chase", "rainbow", "manual"];

fn rgb(c: u32) -> [f32; 3] {
    [((c >> 16) & 0xFF) as f32, ((c >> 8) & 0xFF) as f32, (c & 0xFF) as f32]
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Fully saturated colour for a hue of 0..1.
fn hue(h: f32) -> [f32; 3] {
    let h = (h - libm::floorf(h)) * 6.0;
    let x = 255.0 * (1.0 - libm::fabsf(libm::fmodf(h, 2.0) - 1.0));
    match h as u32 {
        0 => [255.0, x, 0.0],
        1 => [x, 255.0, 0.0],
        2 => [0.0, 255.0, x],
        3 => [0.0, x, 255.0],
        4 => [x, 0.0, 255.0],
        _ => [255.0, 0.0, x],
    }
}

fn neopixel(m: &mut impl InstanceMem, at: u32, now: i64) {
    let dt = elapsed_s(m, at + NEO_LAST, at + NEO_INIT, now);
    let count = (m.get_i16(at + 22).max(0) as usize).min(NEO_MAX);
    let enable = m.get_bool(at);
    let mode = m.get_i16(at + 4);
    let (c1, c2) = (m.get_i32(at + 8) as u32, m.get_i32(at + 12) as u32);
    let speed = m.get_f32(at + 28);
    let speed = if speed.is_finite() { speed } else { 0.0 };
    let mut phase = m.get_f32(at + NEO_PHASE) + speed * dt;
    if !phase.is_finite() || phase.abs() > 1.0e6 {
        phase = 0.0;
    }
    m.set_f32(at + NEO_PHASE, phase);
    // Manual mode: Set stores Color at Index (or in every LED for Index -1).
    if mode == 6 && m.get_bool(at + 1) {
        let idx = m.get_i16(at + 2);
        let c = c1.to_be_bytes();
        let range = if idx < 0 { 0..count } else { (idx as usize).min(NEO_MAX)..(idx as usize + 1).min(NEO_MAX) };
        for i in range {
            for k in 0..3 {
                m.set_u8(at + NEO_RAW + 3 * i as u32 + k, c[1 + k as usize]);
            }
        }
    }
    let frac = |x: f32| x - libm::floorf(x);
    let value = limit(m.get_f32(at + 16), 0.0, 100.0) / 100.0 * count as f32;
    let wrap = |x: f32, n: f32| x - n * libm::floorf(x / n);
    let head = if count > 0 { wrap(libm::floorf(phase), count as f32) } else { 0.0 };
    let bright = limit(m.get_f32(at + 24), 0.0, 100.0) / 100.0;
    let grb = m.get_i16(at + 32) != 1;
    m.set_i16(at + NEO_HEADER, count as i16);
    m.set_bool(at + 20, enable);
    for i in 0..count {
        let fi = i as f32;
        let color = if !enable {
            [0.0; 3]
        } else {
            match mode {
                1 => rgb(c1),
                2 => {
                    if frac(phase) < 0.5 { rgb(c1) } else { rgb(c2) }
                }
                // The LED at the edge of the bar is partly lit.
                3 => mix(rgb(c2), rgb(c1), limit(value - fi, 0.0, 1.0)),
                // A head with a fading tail of two.
                4 => {
                    let back = wrap(head - fi, count as f32);
                    let t = match back as u32 {
                        0 => 1.0,
                        1 => 0.4,
                        2 => 0.15,
                        _ => 0.0,
                    };
                    mix(rgb(c2), rgb(c1), t)
                }
                5 => hue(phase + fi / count as f32),
                6 => {
                    let b = at + NEO_RAW + 3 * i as u32;
                    [m.get_u8(b) as f32, m.get_u8(b + 1) as f32, m.get_u8(b + 2) as f32]
                }
                _ => [0.0; 3],
            }
        };
        let [r, g, b] = color.map(|v| libm::roundf((v * bright).clamp(0.0, 255.0)) as u8);
        let wire = if grb { [g, r, b] } else { [r, g, b] };
        for (k, v) in wire.iter().enumerate() {
            m.set_u8(at + NEO_WIRE + 3 * i as u32 + k as u32, *v);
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

#[cfg(test)]
mod clock_tests {
    use super::*;

    fn utc(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        // Days from civil, the formula of `sunday`'s helper.
        let yy = if mo <= 2 { y - 1 } else { y };
        let era = yy.div_euclid(400);
        let yoe = yy - era * 400;
        let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
        let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
        days * 86_400_000 + h * 3_600_000 + mi * 60_000
    }

    #[test]
    fn sundays() {
        // 2025: last Sunday of March is the 30th, of October the 26th; second Sunday
        // of March the 9th, first of November the 2nd.
        assert_eq!(sunday(2025, 3, 0) * 86_400_000, utc(2025, 3, 30, 0, 0));
        assert_eq!(sunday(2025, 10, 0) * 86_400_000, utc(2025, 10, 26, 0, 0));
        assert_eq!(sunday(2025, 3, 2) * 86_400_000, utc(2025, 3, 9, 0, 0));
        assert_eq!(sunday(2025, 11, 1) * 86_400_000, utc(2025, 11, 2, 0, 0));
        assert_eq!(year_of(utc(2024, 12, 31, 23, 0) / 86_400_000), 2024);
        assert_eq!(year_of(utc(2025, 1, 1, 0, 0) / 86_400_000), 2025);
    }

    #[test]
    fn local_times() {
        const H: i64 = 3_600_000;
        // Eastern time (UTC-5, North American rule).
        let et = |t| local_time(t, -300, DstRule::NorthAmerica as u8);
        assert_eq!(et(utc(2025, 1, 15, 17, 0)), utc(2025, 1, 15, 12, 0));
        assert_eq!(et(utc(2025, 7, 1, 16, 0)), utc(2025, 7, 1, 12, 0));
        // 2025-03-09 01:59 EST → 03:00 EDT.
        assert_eq!(et(utc(2025, 3, 9, 6, 59)), utc(2025, 3, 9, 1, 59));
        assert_eq!(et(utc(2025, 3, 9, 7, 0)), utc(2025, 3, 9, 3, 0));
        // 2025-11-02 01:59 EDT → 01:00 EST.
        assert_eq!(et(utc(2025, 11, 2, 5, 59)), utc(2025, 11, 2, 1, 59));
        assert_eq!(et(utc(2025, 11, 2, 6, 0)), utc(2025, 11, 2, 1, 0));
        // Central Europe (UTC+1, EU rule): switch at 01:00 UTC.
        let cet = |t| local_time(t, 60, DstRule::Europe as u8);
        assert_eq!(cet(utc(2025, 3, 30, 0, 59)), utc(2025, 3, 30, 1, 59));
        assert_eq!(cet(utc(2025, 3, 30, 1, 0)), utc(2025, 3, 30, 3, 0));
        assert_eq!(cet(utc(2025, 10, 26, 0, 59)), utc(2025, 10, 26, 2, 59));
        assert_eq!(cet(utc(2025, 10, 26, 1, 0)), utc(2025, 10, 26, 2, 0));
        assert_eq!(local_time(5 * H, 330, 0), 5 * H + 330 * 60_000);
    }

    #[test]
    fn utc_from_local() {
        let back = |t| utc_time(local_time(t, -300, 2), -300, 2);
        for t in [utc(2025, 1, 15, 17, 0), utc(2025, 7, 1, 16, 0), utc(2025, 3, 9, 7, 0), utc(2025, 11, 2, 5, 30)] {
            assert_eq!(back(t), t);
        }
        // 02:30 on 2025-03-09 doesn't exist in New York: taken as EST (07:30 UTC).
        assert_eq!(utc_time(utc(2025, 3, 9, 2, 30), -300, 2), utc(2025, 3, 9, 7, 30));
        // 01:30 on 2025-11-02 happens twice: the first (EDT, 05:30 UTC).
        assert_eq!(utc_time(utc(2025, 11, 2, 1, 30), -300, 2), utc(2025, 11, 2, 5, 30));
        assert_eq!(utc_time(utc(2025, 6, 1, 12, 0), 60, 0), utc(2025, 6, 1, 11, 0));
    }
}
