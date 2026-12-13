//! Built-in system tags: always-on and always-off bits and clock pulses, like the
//! system and clock memory bytes of a TIA Portal CPU. They need no tag table entry
//! and are read-only.

/// A system tag: its name and what it does.
pub struct SystemTag {
    pub name: &'static str,
    pub help: &'static str,
}

/// In the order of their bytes in the system area (see `plc_vm::stdfb::SYSTEM_CLOCKS_MS`).
pub const SYSTEM_TAGS: [SystemTag; 6] = [
    SystemTag { name: "_Always_On", help: "Always TRUE." },
    SystemTag { name: "_Always_Off", help: "Always FALSE." },
    SystemTag { name: "_Clock_30ms", help: "Clock: TRUE for 15 ms, FALSE for 15 ms (needs a cycle well under 15 ms)." },
    SystemTag { name: "_Clock_100ms", help: "Clock: TRUE for 50 ms, FALSE for 50 ms (10 Hz)." },
    SystemTag { name: "_Clock_1s", help: "Clock: TRUE for 0.5 s, FALSE for 0.5 s (1 Hz)." },
    SystemTag { name: "_Clock_2s", help: "Clock: TRUE for 1 s, FALSE for 1 s (0.5 Hz)." },
];

/// The index of the system tag called `name` (any case), if it is one.
pub fn system_tag(name: &str) -> Option<usize> {
    SYSTEM_TAGS.iter().position(|t| t.name.eq_ignore_ascii_case(name.trim()))
}

/// Whether the program code mentions a system tag. Only then does the compiler
/// keep them up to date (older firmware can run programs that don't).
pub fn used_in(p: &crate::Project) -> bool {
    use crate::ladder::LadElem;
    use crate::project::Body;
    let mentions = |s: &str| {
        let s = s.to_ascii_lowercase();
        SYSTEM_TAGS.iter().any(|t| s.contains(&t.name.to_ascii_lowercase()))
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
