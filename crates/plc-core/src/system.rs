//! Built-in system tags: always-on and always-off bits and clock pulses, like the
//! system and clock memory bytes of a TIA Portal CPU. They need no tag table entry
//! and are read-only.

/// A system tag: its name, data type and what it does.
pub struct SystemTag {
    pub name: &'static str,
    pub data_type: &'static str,
    pub help: &'static str,
    /// For the date and time tags: byte offset in the clock area
    /// (see `plc_vm::stdfb::CLOCK_TOD`…). `None` for the bits of the system area.
    pub clock: Option<u32>,
}

const fn bit(name: &'static str, help: &'static str) -> SystemTag {
    SystemTag { name, data_type: "Bool", help, clock: None }
}

/// The bits first, in the order of their bytes in the system area (see
/// `plc_vm::stdfb::SYSTEM_CLOCKS_MS`), then the date and time tags.
pub const SYSTEM_TAGS: [SystemTag; 10] = [
    bit("_Always_On", "Always TRUE."),
    bit("_Always_Off", "Always FALSE."),
    bit("_Clock_30ms", "Clock: TRUE for 15 ms, FALSE for 15 ms (needs a cycle well under 15 ms)."),
    bit("_Clock_100ms", "Clock: TRUE for 50 ms, FALSE for 50 ms (10 Hz)."),
    bit("_Clock_1s", "Clock: TRUE for 0.5 s, FALSE for 0.5 s (1 Hz)."),
    bit("_Clock_2s", "Clock: TRUE for 1 s, FALSE for 1 s (0.5 Hz)."),
    SystemTag {
        name: "_TOD",
        data_type: "Time_Of_Day",
        help: "Local time of day, from the device's clock (time zone in Project properties).",
        clock: Some(0),
    },
    SystemTag { name: "_Date", data_type: "Date", help: "Local date, from the device's clock.", clock: Some(4) },
    SystemTag { name: "_Weekday", data_type: "Int", help: "Day of the week: 1 = Sunday, 2 = Monday … 7 = Saturday.", clock: Some(6) },
    SystemTag {
        name: "_Time_Valid",
        data_type: "Bool",
        help: "TRUE once the device knows the date and time: network time (NTP on a Pico W, the NTP-synchronised system clock on a Raspberry Pi), else the time set by SET_CLOCK in the program or by the IDE on connecting. Until then _TOD and _Date are 0.",
        clock: Some(8),
    },
];

/// The index of the system tag called `name` (any case), if it is one.
pub fn system_tag(name: &str) -> Option<usize> {
    SYSTEM_TAGS.iter().position(|t| t.name.eq_ignore_ascii_case(name.trim()))
}

/// Whether the program code mentions one of the system bits (always on/off, clock
/// pulses). Only then does the compiler keep them up to date (older firmware can run
/// programs that don't).
pub fn used_in(p: &crate::Project) -> bool {
    mentioned(p, |t| t.clock.is_none())
}

/// Whether the program code mentions one of the date and time tags. Only then does the
/// compiler keep them up to date; it needs firmware 0.4 or later.
pub fn clock_used_in(p: &crate::Project) -> bool {
    mentioned(p, |t| t.clock.is_some()) || set_clock_used_in(p)
}

/// Whether the program calls SET_CLOCK (it needs the clock area for the time zone,
/// and runtime 0.7 or later).
pub fn set_clock_used_in(p: &crate::Project) -> bool {
    use crate::ladder::{BoxKind, LadElem};
    use crate::project::Body;
    p.blocks.iter().filter_map(|b| b.code()).any(|c| match &c.body {
        Body::St(src) => has_word(&src.to_ascii_lowercase(), "set_clock"),
        Body::Lad(networks) => networks.iter().any(|n| {
            let mut found = false;
            n.walk(&mut |_, e| found |= matches!(e, LadElem::Box(b) if b.kind == BoxKind::SetClock));
            found
        }),
    })
}

/// Whether `s` contains `name` (lower case) as a whole word.
fn has_word(s: &str, name: &str) -> bool {
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    s.match_indices(name).any(|(i, _)| {
        let b = s.as_bytes();
        let before = i.checked_sub(1).map(|j| b[j]);
        let after = b.get(i + name.len()).copied();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

fn mentioned(p: &crate::Project, which: impl Fn(&SystemTag) -> bool) -> bool {
    use crate::ladder::LadElem;
    use crate::project::Body;
    let mentions = |s: &str| {
        let s = s.to_ascii_lowercase();
        SYSTEM_TAGS.iter().filter(|t| which(t)).any(|t| has_word(&s, &t.name.to_ascii_lowercase()))
    };
    p.blocks.iter().filter_map(|b| b.code()).any(|c| match &c.body {
        Body::St(src) => mentions(src),
        Body::Lad(networks) => networks.iter().any(|n| {
            let mut found = false;
            n.walk(&mut |_, e| {
                found |= match e {
                    LadElem::Contact { operand, .. } | LadElem::Coil { operand, .. } => mentions(operand),
                    LadElem::Box(b) => b.pins.iter().any(|p| mentions(&p.operand)),
                    LadElem::Parallel(_) => false,
                }
            });
            found
        }),
    })
}
