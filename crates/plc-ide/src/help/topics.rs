//! The help topics.
//!
//! What the code already defines is taken from there: box pins, the fields of the
//! standard function blocks, function parameters, technology objects, data types, system
//! tags and limits. Only the explanations are written here. The tests in `help/mod.rs`
//! check that nothing is missing and that every example compiles.

use plc_compiler::ctypes::{int_range, std_field_type};
use plc_compiler::functions::{std_function, StdFunction, STD_FUNCTIONS};
use plc_core::io::{IoMode, Pull, MAX_FAST, MAX_LED_STRINGS, MAX_SERIAL_WORDS};
use plc_core::ladder::*;
use plc_core::system::SYSTEM_TAGS;
use plc_core::tpo::TpoType;
use plc_core::types::{DataType, Elementary};
use plc_core::validate::{MAX_CSV_OBJECTS, MAX_LOGIX_CLIENTS, MAX_LOGIX_JOBS, MAX_MODBUS_CLIENTS, MAX_MODBUS_JOBS, MAX_OPCUA_TAGS, MAX_RTU_PORTS, MAX_WEB_TAGS};
use plc_core::*;
use plc_vm::stdfb::Param;
use plc_vm::StdFb;
use std::sync::LazyLock;

/// The chapters, in the order of the contents page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Ide,
    Contacts,
    Timers,
    Compare,
    Math,
    Bits,
    Clock,
    Tpo,
    St,
    Data,
    Project,
}

impl Group {
    pub const ALL: [Group; 11] = [
        Group::Ide,
        Group::Contacts,
        Group::Timers,
        Group::Compare,
        Group::Math,
        Group::Bits,
        Group::Clock,
        Group::Tpo,
        Group::St,
        Group::Data,
        Group::Project,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Ide => "Using the IDE",
            Group::Contacts => "Contacts and coils",
            Group::Timers => "Timers, counters and edges",
            Group::Compare => "Compare, move and convert",
            Group::Math => "Math",
            Group::Bits => "Shift, rotate and swap",
            Group::Clock => "Clock and communication",
            Group::Tpo => "Technology objects",
            Group::St => "Structured text",
            Group::Data => "Blocks, data types and addresses",
            Group::Project => "Blocks of this project",
        }
    }
}

pub struct Row {
    pub name: String,
    pub ty: String,
    pub text: String,
}

pub struct Table {
    pub heading: String,
    pub rows: Vec<Row>,
}

pub struct Topic {
    /// What [`find`] looks for: upper case, a name such as `TON` where there is one.
    pub id: String,
    pub title: String,
    pub group: Group,
    /// Paragraphs. Text between backquotes is shown as code.
    pub text: Vec<String>,
    pub tables: Vec<Table>,
    pub notes: Vec<String>,
    /// A ladder drawing and its caption.
    pub lad: Option<(String, Network)>,
    pub st: Option<String>,
    /// Ids of related topics.
    pub see: Vec<String>,
    /// Everything above in lower case, for the search.
    pub search: String,
}

impl Topic {
    fn new(id: &str, title: &str, group: Group) -> Topic {
        Topic {
            id: id.to_string(),
            title: title.to_string(),
            group,
            text: Vec::new(),
            tables: Vec::new(),
            notes: Vec::new(),
            lad: None,
            st: None,
            see: Vec::new(),
            search: String::new(),
        }
    }

    fn text(mut self, t: impl Into<String>) -> Self {
        self.text.push(t.into());
        self
    }

    fn table(mut self, heading: &str, rows: Vec<Row>) -> Self {
        if !rows.is_empty() {
            self.tables.push(Table { heading: heading.into(), rows });
        }
        self
    }

    fn note(mut self, t: impl Into<String>) -> Self {
        self.notes.push(t.into());
        self
    }

    fn lad(mut self, elements: Vec<LadElem>) -> Self {
        self.lad = Some(("Ladder example".into(), Network { elements, ..Default::default() }));
        self
    }

    fn st(mut self, t: &str) -> Self {
        self.st = Some(t.to_string());
        self
    }

    fn see(mut self, ids: &[&str]) -> Self {
        self.see.extend(ids.iter().map(|s| s.to_string()));
        self
    }

    fn done(mut self) -> Self {
        let mut s = format!("{}\n{}\n", self.id, self.title);
        for t in self.text.iter().chain(&self.notes).chain(&self.st) {
            s.push_str(t);
            s.push('\n');
        }
        for r in self.tables.iter().flat_map(|t| &t.rows) {
            s.push_str(&format!("{} {} {}\n", r.name, r.ty, r.text));
        }
        self.search = s.replace('`', "").to_lowercase();
        self
    }
}

fn row(name: impl Into<String>, ty: impl Into<String>, text: impl Into<String>) -> Row {
    Row { name: name.into(), ty: ty.into(), text: text.into() }
}

// ---- Ids ---------------------------------------------------------------------------

pub const CONTENTS: &str = "CONTENTS";
pub const LADDER: &str = "LADDER EDITOR";
pub const ST_EDITOR: &str = "ST EDITOR";
pub const ST: &str = "ST LANGUAGE";
pub const BRANCH: &str = "PARALLEL BRANCH";
pub const COMPARE: &str = "CMP";
pub const OPERATORS: &str = "OPERATORS";
pub const LITERALS: &str = "LITERALS";
pub const CONVERSIONS: &str = "CONVERSIONS";
pub const TYPES: &str = "DATA TYPES";
pub const ADDRESSES: &str = "ADDRESSES";
pub const SYSTEM: &str = "SYSTEM TAGS";
pub const BLOCKS: &str = "BLOCKS";
pub const DATA_BLOCKS: &str = "DATA BLOCKS";
pub const UDTS: &str = "PLC DATA TYPES";
pub const TAGS: &str = "PLC TAGS";
pub const IO: &str = "DEVICE CONFIGURATION";
pub const PROFINET: &str = "PROFINET IO";
pub const SETTINGS: &str = "PROJECT PROPERTIES";
pub const WATCH: &str = "WATCH TABLES";
pub const TREND: &str = "TRENDS";
pub const SIMULATOR: &str = "SIMULATOR";
pub const DEVICE: &str = "DEVICE PANEL";
pub const LIBRARIES: &str = "LIBRARIES";
pub const TPOS: &str = "TECHNOLOGY OBJECTS";
pub const SHORTCUT_KEYS: &str = "KEYBOARD SHORTCUTS";

pub fn contact_id(k: ContactKind) -> &'static str {
    match k {
        ContactKind::No => "CONTACT NO",
        ContactKind::Nc => "CONTACT NC",
        ContactKind::Pos => "CONTACT P",
        ContactKind::Neg => "CONTACT N",
    }
}

pub fn coil_id(k: CoilKind) -> &'static str {
    match k {
        CoilKind::Normal => "COIL",
        CoilKind::Negated => "COIL NEGATED",
        CoilKind::Set => "COIL SET",
        CoilKind::Reset => "COIL RESET",
    }
}

pub fn block_id(name: &str) -> String {
    format!("BLOCK:{}", name.to_uppercase())
}

pub fn box_id(k: &BoxKind) -> String {
    match k {
        BoxKind::Cmp(_) => COMPARE.into(),
        BoxKind::Call(name) => block_id(name),
        k => k.title().to_uppercase(),
    }
}

/// The topic about an ST keyword.
pub fn keyword_id(kw: &str) -> Option<&'static str> {
    Some(match kw.to_ascii_uppercase().as_str() {
        "IF" | "THEN" | "ELSIF" | "ELSE" | "END_IF" => "IF",
        "CASE" | "OF" | "END_CASE" => "CASE",
        "FOR" | "TO" | "BY" | "DO" | "END_FOR" => "FOR",
        "WHILE" | "END_WHILE" => "WHILE",
        "REPEAT" | "UNTIL" | "END_REPEAT" => "REPEAT",
        "EXIT" | "CONTINUE" => "EXIT",
        "RETURN" => "RETURN",
        "REGION" | "END_REGION" => "REGION",
        "AND" | "OR" | "XOR" | "NOT" | "MOD" => OPERATORS,
        "TRUE" | "FALSE" => LITERALS,
        _ => return None,
    })
}

/// The keyboard shortcuts, for the help and for the dialog in the Help menu.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("F1", "Help on what is selected"),
    ("Ctrl+N / Ctrl+O / Ctrl+S", "New / open / save project"),
    ("Ctrl+Shift+S", "Save project as"),
    ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
    ("Ctrl+B", "Compile the program"),
    ("F5", "Start or stop the simulation"),
    ("Shift+F2", "LAD: normally open contact"),
    ("Shift+F3", "LAD: normally closed contact"),
    ("Shift+F7", "LAD: coil"),
    ("Shift+F8", "LAD: open a parallel branch"),
    ("Enter / F2", "LAD: edit operand of the selection"),
    ("Tab", "LAD: while editing an operand, take the first suggestion"),
    ("Delete", "LAD: delete the selection"),
    ("← →", "LAD: select previous / next element"),
];

// ---- Looking topics up ---------------------------------------------------------------

/// The topics that don't depend on the project, in the order of the contents page.
pub fn all() -> &'static [Topic] {
    static TOPICS: LazyLock<Vec<Topic>> = LazyLock::new(|| {
        let mut v = ide_topics();
        v.extend(ContactKind::ALL.map(contact));
        v.extend(CoilKind::ALL.map(coil));
        v.push(branch());
        for k in BoxKind::builtins() {
            let id = box_id(&k);
            if !matches!(k, BoxKind::Tpo(_)) && !v.iter().any(|t| t.id == id) {
                v.extend(instruction(&id, Some(&k)));
            }
        }
        for fb in StdFb::ALL {
            let id = fb.name().to_uppercase();
            if TpoType::from_fb(fb.name()).is_none() && !v.iter().any(|t| t.id == id) {
                v.extend(instruction(&id, None));
            }
        }
        for f in STD_FUNCTIONS.iter().filter(|f| f.supported) {
            if !v.iter().any(|t| t.id == f.name) {
                v.extend(instruction(f.name, None));
            }
        }
        v.extend(TpoType::ALL.map(tpo));
        v.extend(st_topics());
        v.extend(STD_FUNCTIONS.iter().filter(|f| !f.supported).map(reserved));
        v.extend(data_topics());
        let mut v: Vec<Topic> = v.into_iter().map(Topic::done).collect();
        v.sort_by_key(|t| t.group);
        v
    });
    &TOPICS
}

/// The topic with this id (any case).
pub fn find(id: &str) -> Option<&'static Topic> {
    all().iter().find(|t| t.id.eq_ignore_ascii_case(id))
}

/// The topics on the project's own FCs and FBs.
pub fn of_project(p: &Project) -> Vec<Topic> {
    let mut v: Vec<Topic> = p.blocks.iter().filter_map(|b| user_block(p, b)).collect();
    v.sort_by_key(|t| t.title.to_lowercase());
    v
}

// ---- Ladder examples -------------------------------------------------------------------

fn contact_of(kind: ContactKind, operand: &str) -> LadElem {
    LadElem::contact(kind, operand)
}

fn no(operand: &str) -> LadElem {
    contact_of(ContactKind::No, operand)
}

/// A P contact, for boxes that should work once.
fn edge(operand: &str, mem: &str) -> LadElem {
    LadElem::Contact { kind: ContactKind::Pos, operand: operand.into(), edge_mem: mem.into() }
}

fn coil_of(kind: CoilKind, operand: &str) -> LadElem {
    LadElem::coil(kind, operand)
}

fn bx(kind: BoxKind, instance: &str, pins: &[(&str, &str)]) -> LadElem {
    let mut b = FuncBox::new(kind);
    b.instance = instance.into();
    for (name, op) in pins {
        let pin = b.pins.iter_mut().find(|p| p.name == *name);
        debug_assert!(pin.is_some(), "{} has no pin {name}", b.kind.title());
        if let Some(pin) = pin {
            pin.operand = op.to_string();
        }
    }
    LadElem::Box(b)
}

// ---- Contacts and coils ----------------------------------------------------------------

const BIT: &str = "A PLC tag, DB member, `#variable`, address such as `%I0.0`, or system tag.";

fn contact(k: ContactKind) -> Topic {
    let (title, text) = match k {
        ContactKind::No => ("Normally open contact –| |–", "Passes power on when its operand is TRUE."),
        ContactKind::Nc => ("Normally closed contact –|/|–", "Passes power on when its operand is FALSE."),
        ContactKind::Pos => ("Positive edge contact –|P|–", "Passes power on for one cycle when its operand changes from FALSE to TRUE."),
        ContactKind::Neg => ("Negative edge contact –|N|–", "Passes power on for one cycle when its operand changes from TRUE to FALSE."),
    };
    let t = Topic::new(contact_id(k), title, Group::Contacts).text(text);
    let mut rows = vec![row("Operand", "Bool", BIT)];
    let is_edge = matches!(k, ContactKind::Pos | ContactKind::Neg);
    if is_edge {
        rows.push(row("Edge memory", "Bool", "Below the contact: a bit that remembers the operand's state from the last cycle."));
    }
    let t = t.table("Operands", rows).note("Contacts in series are an AND; contacts in parallel branches are an OR.");
    match k {
        ContactKind::No => t
            .note("Insert it with Shift+F2.")
            .lad(vec![no("\"Start\""), no("\"Guard_Closed\""), coil_of(CoilKind::Normal, "\"Motor\"")])
            .st("\"Motor\" := \"Start\" AND \"Guard_Closed\";")
            .see(&["CONTACT NC", "CONTACT P", BRANCH, "COIL"]),
        ContactKind::Nc => t
            .note("Insert it with Shift+F3.")
            .note("A stop button wired normally closed gives TRUE while it is not pressed: use a normally open contact for it.")
            .lad(vec![no("\"Start\""), contact_of(ContactKind::Nc, "\"Fault\""), coil_of(CoilKind::Normal, "\"Motor\"")])
            .st("\"Motor\" := \"Start\" AND NOT \"Fault\";")
            .see(&["CONTACT NO", "COIL NEGATED"]),
        ContactKind::Pos | ContactKind::Neg => {
            let kind = if k == ContactKind::Pos { ContactKind::Pos } else { ContactKind::Neg };
            let e = LadElem::Contact { kind, operand: "\"Start\"".into(), edge_mem: "\"Start_Mem\"".into() };
            t.note("Give every edge contact an edge memory bit of its own that nothing else writes: a memory bit, a DB member or an FB's Static variable. A Temp variable doesn't work, it is not kept until the next cycle.")
                .lad(vec![e, coil_of(CoilKind::Set, "\"Motor\"")])
                .see(&[if k == ContactKind::Pos { "R_TRIG" } else { "F_TRIG" }, if k == ContactKind::Pos { "CONTACT N" } else { "CONTACT P" }, "COIL SET"])
        }
    }
}

fn coil(k: CoilKind) -> Topic {
    let (title, text) = match k {
        CoilKind::Normal => ("Coil ( )", "Writes the state of the rung to its operand: TRUE with power, FALSE without."),
        CoilKind::Negated => ("Negated coil (/)", "Writes the opposite of the rung's state to its operand: FALSE with power, TRUE without."),
        CoilKind::Set => ("Set coil (S)", "Sets its operand to TRUE when the rung has power. Without power the operand keeps its value."),
        CoilKind::Reset => ("Reset coil (R)", "Sets its operand to FALSE when the rung has power. Without power the operand keeps its value."),
    };
    let t = Topic::new(coil_id(k), title, Group::Contacts)
        .text(text)
        .table("Operands", vec![row("Operand", "Bool", "A PLC tag, DB member, `#variable`, or address such as `%Q0.0` that can be written.")])
        .note("Power goes on past a coil unchanged, so several coils can follow each other.");
    match k {
        CoilKind::Normal | CoilKind::Negated => {
            let t = t.note("It is written every cycle: use one coil per operand. With two, the last one in the program wins.");
            if k == CoilKind::Normal {
                t.note("Insert it with Shift+F7.")
                    .lad(vec![no("\"Start\""), coil_of(k, "\"Motor\"")])
                    .st("\"Motor\" := \"Start\";")
                    .see(&["COIL NEGATED", "COIL SET", "COIL RESET"])
            } else {
                t.lad(vec![no("\"Motor\""), coil_of(k, "\"Standstill_Lamp\"")]).st("\"Standstill_Lamp\" := NOT \"Motor\";").see(&["COIL", "CONTACT NC"])
            }
        }
        CoilKind::Set | CoilKind::Reset => {
            let (input, value, other) = if k == CoilKind::Set { ("\"Start\"", "TRUE", "COIL RESET") } else { ("\"Fault\"", "FALSE", "COIL SET") };
            t.note("Use a set and a reset coil on the same operand. When both have power in one cycle, the later one in the program wins.")
                .lad(vec![no(input), coil_of(k, "\"Motor\"")])
                .st(&format!("IF {input} THEN\n    \"Motor\" := {value};\nEND_IF;"))
                .see(&[other, "COIL"])
        }
    }
}

fn branch() -> Topic {
    Topic::new(BRANCH, "Parallel branch", Group::Contacts)
        .text("Branches side by side are an OR: power goes on when any of them passes it. A branch can hold several elements, and branches of its own.")
        .note("Select a contact, coil or box and press Shift+F8 (or the Branch button) to open a branch around it. Then insert elements into the branch.")
        .note("Click one of the vertical lines to select the whole group. Del on an empty branch removes it.")
        .note("Coils side by side in branches are all written with the same rung state.")
        .lad(vec![
            LadElem::Parallel(vec![vec![no("\"Start\"")], vec![no("\"Motor\"")]]),
            no("\"Guard_Closed\""),
            coil_of(CoilKind::Normal, "\"Motor\""),
        ])
        .st("\"Motor\" := (\"Start\" OR \"Motor\") AND \"Guard_Closed\";")
        .see(&["CONTACT NO", "COIL", LADDER])
}

// ---- Boxes and functions ---------------------------------------------------------------

const NUMBER: &str = "Number";
const ANY_NUMBER: &str = "Any integer, Real or LReal";
const BITS: &str = "Integer or bit string";

/// Type and meaning of a box pin or function parameter. The names themselves come from
/// [`BoxKind::default_pins`], [`StdFb::fields`] and [`STD_FUNCTIONS`]; blocks with fields
/// have their types from there too.
fn pin_doc(topic: &str, pin: &str) -> Option<(&'static str, &'static str)> {
    let p = pin.to_ascii_uppercase();
    Some(match (topic, p.as_str()) {
        ("TON", "IN") => ("", "Starts the delay. FALSE resets the timer."),
        ("TON", "PT") => ("", "The delay, e.g. `T#5s`."),
        ("TON", "Q") => ("", "TRUE once IN has been TRUE for PT."),
        ("TON", "ET") => ("", "Time since IN became TRUE, stopping at PT."),
        ("TOF", "IN") => ("", "TRUE turns Q on; when it goes FALSE the delay starts."),
        ("TOF", "PT") => ("", "How long Q stays on after IN, e.g. `T#30s`."),
        ("TOF", "Q") => ("", "TRUE while IN is TRUE and for PT afterwards."),
        ("TOF", "ET") => ("", "Time since IN became FALSE. It stays at PT until IN comes back."),
        ("TP", "IN") => ("", "A rising edge starts the pulse."),
        ("TP", "PT") => ("", "Length of the pulse, e.g. `T#500ms`."),
        ("TP", "Q") => ("", "TRUE for PT, whatever IN does meanwhile."),
        ("TP", "ET") => ("", "Time since the pulse started, stopping at PT."),
        ("CTU" | "CTUD", "CU") => ("", "A rising edge adds 1 to CV."),
        ("CTD" | "CTUD", "CD") => ("", "A rising edge takes 1 from CV."),
        ("CTU", "R") => ("", "TRUE sets CV to 0; nothing is counted meanwhile."),
        ("CTUD", "R") => ("", "TRUE sets CV to 0; nothing is counted meanwhile. R goes before LD."),
        ("CTD" | "CTUD", "LD") => ("", "TRUE loads PV into CV; nothing is counted meanwhile."),
        ("CTU", "PV") => ("", "The count at which Q comes on."),
        ("CTD", "PV") => ("", "The count to start from, loaded with LD."),
        ("CTUD", "PV") => ("", "The count at which QU comes on, and the value loaded with LD."),
        ("CTU", "Q") | ("CTUD", "QU") => ("", "TRUE when CV has reached PV (CV >= PV)."),
        ("CTD", "Q") | ("CTUD", "QD") => ("", "TRUE when CV is 0 or below."),
        ("CTU" | "CTD" | "CTUD", "CV") => ("", "The current count."),
        ("R_TRIG" | "F_TRIG", "CLK") => ("", "The signal to watch."),
        ("R_TRIG", "Q") => ("", "TRUE for one call when CLK changes from FALSE to TRUE."),
        ("F_TRIG", "Q") => ("", "TRUE for one call when CLK changes from TRUE to FALSE."),
        ("CMP", "IN1") => ("Number, Time, Date, TOD or Bool", "Left value."),
        ("CMP", "IN2") => ("As IN1", "Right value."),
        ("MOVE", "IN") => ("Any elementary type", "The value to copy: a variable or a constant."),
        ("MOVE", "OUT1") => ("As IN, or larger", "Where it goes. Only conversions that can't lose anything are made, such as Int to DInt or Real."),
        ("CONV", "IN") => ("Any elementary type", "The value to convert."),
        ("CONV", "OUT") => ("Any elementary type", "The result, in the type of the variable connected here."),
        ("ADD", "IN1") => ("Number or Time", "First value."),
        ("ADD", "IN2") => ("Number or Time", "Second value."),
        ("ADD", "OUT") => ("As the inputs, or larger", "IN1 + IN2."),
        ("SUB", "IN1") => ("Number or Time", "The value to subtract from."),
        ("SUB", "IN2") => ("Number or Time", "The value to subtract."),
        ("SUB", "OUT") => ("As the inputs, or larger", "IN1 - IN2."),
        ("MUL", "IN1") => ("Number or Time", "First factor."),
        ("MUL", "IN2") => (NUMBER, "Second factor."),
        ("MUL", "OUT") => ("As the inputs, or larger", "IN1 * IN2."),
        ("DIV", "IN1") => ("Number or Time", "The value to divide."),
        ("DIV", "IN2") => (NUMBER, "The divisor."),
        ("DIV", "OUT") => ("As the inputs, or larger", "IN1 / IN2."),
        ("LIMIT", "MN") => (NUMBER, "Lowest value of the result."),
        ("LIMIT", "IN") => (NUMBER, "The value to limit."),
        ("LIMIT", "MX") => (NUMBER, "Highest value of the result."),
        ("LIMIT", "OUT") => ("As the inputs, or larger", "IN, but at least MN and at most MX."),
        ("NORM_X", "MIN") => (ANY_NUMBER, "The value that gives 0.0."),
        ("NORM_X", "VALUE") => (ANY_NUMBER, "The value to normalise."),
        ("NORM_X", "MAX") => (ANY_NUMBER, "The value that gives 1.0."),
        ("NORM_X", "OUT") => ("Real or LReal", "(VALUE - MIN) / (MAX - MIN)."),
        ("SCALE_X", "MIN") => (ANY_NUMBER, "The result for VALUE = 0.0."),
        ("SCALE_X", "VALUE") => (ANY_NUMBER, "The value to scale, normally 0.0 to 1.0."),
        ("SCALE_X", "MAX") => (ANY_NUMBER, "The result for VALUE = 1.0."),
        ("SCALE_X", "OUT") => (ANY_NUMBER, "VALUE * (MAX - MIN) + MIN. An integer is rounded, and limited to what its type holds."),
        ("SHL" | "SHR" | "ROL" | "ROR", "IN") => (BITS, "The value to shift: a variable, not a plain constant, since its type sets the number of bits."),
        ("SHL" | "SHR" | "ROL" | "ROR", "N") => ("Integer", "How many bits to move it by."),
        ("SHL" | "SHR", "OUT") => ("As IN, or larger", "The shifted value."),
        ("SWAP", "IN") => ("16 or 32 bits: Word, Int, UInt, DWord, DInt, UDInt", "The value whose bytes to reverse."),
        ("SWAP", "OUT") => ("As IN", "16#1234 gives 16#3412; 16#12345678 gives 16#78563412."),
        ("SET_CLOCK", "DATE") => ("Date", "Local date, e.g. `D#2026-01-31`."),
        ("SET_CLOCK", "TOD") => ("Time_Of_Day", "Local time of day, e.g. `TOD#08:30:00`."),
        ("SET_CLOCK", "RET_VAL") => ("Int", "Optional. 0: the clock was set. 1: the device has network time, which wins; nothing changed. 2: invalid, a date before 2024 or a time of day past 24:00."),
        ("COM_READ", "LADDR") => ("Constant or HW_IO", "The first input byte: `%IB4`, a tag there, or just `4`. In an FC or FB also an input of type HW_IO."),
        ("COM_WRITE", "LADDR") => ("Constant or HW_IO", "The first output byte: `%QB4`, a tag there, or just `4`. In an FC or FB also an input of type HW_IO."),
        ("COM_READ" | "COM_WRITE", "LEN") => ("Constant", "Optional: the number of bytes. Left out, the whole RECORD."),
        ("COM_READ", "RECORD") => ("DB, structure or array", "Where the data goes. In ST it is an output: `RECORD => \"Drive_DB\"`."),
        ("COM_WRITE", "RECORD") => ("DB, structure or array", "The data to send."),
        ("COM_READ", "RET_VAL") => ("Int", "Optional. 0: OK. 16#80A0 (-32608): the inputs of the Profinet device read from are not valid."),
        ("COM_WRITE", "RET_VAL") => ("Int", "Optional. 0: OK. 16#80A1 (-32607): the Profinet device written to is not connected."),
        ("ABS", "IN") => ("Number or Time", "The value."),
        ("SQRT", "IN") => (NUMBER, "The value, 0 or more."),
        ("LN" | "LOG", "IN") => (NUMBER, "The value, above 0."),
        ("EXP", "IN") => (NUMBER, "The exponent."),
        ("EXPT", "IN1") => (NUMBER, "The base."),
        ("EXPT", "IN2") => (NUMBER, "The exponent."),
        ("SIN" | "COS" | "TAN", "IN") => (NUMBER, "The angle in radians."),
        ("ASIN" | "ACOS", "IN") => (NUMBER, "The value, -1.0 to 1.0."),
        ("ATAN", "IN") => (NUMBER, "The value."),
        ("MIN" | "MAX", "IN1") => ("Number or Time", "First value."),
        ("MIN" | "MAX", "IN2") => ("Number or Time", "Second value."),
        ("SEL", "G") => ("Bool", "Which input to take."),
        ("SEL", "IN0") => ("Bool, number or Time", "The result when G is FALSE."),
        ("SEL", "IN1") => ("As IN0", "The result when G is TRUE."),
        ("TRUNC" | "ROUND", "IN") => (NUMBER, "The value, normally a Real."),
        _ => return None,
    })
}

fn pin_row(topic: &str, pin: &str, ty: Option<String>) -> Row {
    let (doc_ty, text) = pin_doc(topic, pin).unwrap_or(("", ""));
    row(pin, ty.unwrap_or_else(|| doc_ty.to_string()), text)
}

/// The result of an ST function, for functions that aren't boxes with an OUT pin.
fn result_doc(name: &str) -> Option<(&'static str, &'static str)> {
    const REAL: &str = "Real or LReal";
    Some(match name {
        "ABS" => ("As IN", "IN without its sign."),
        "SQRT" => (REAL, "The square root of IN."),
        "LN" => (REAL, "The natural logarithm of IN (base e)."),
        "LOG" => (REAL, "The logarithm of IN to base 10."),
        "EXP" => (REAL, "e to the power of IN."),
        "EXPT" => (REAL, "IN1 to the power of IN2."),
        "SIN" => (REAL, "The sine of IN."),
        "COS" => (REAL, "The cosine of IN."),
        "TAN" => (REAL, "The tangent of IN."),
        "ASIN" => (REAL, "The angle in radians, -π/2 to π/2."),
        "ACOS" => (REAL, "The angle in radians, 0 to π."),
        "ATAN" => (REAL, "The angle in radians, -π/2 to π/2."),
        "MIN" => ("As the inputs", "The smaller of the two."),
        "MAX" => ("As the inputs", "The larger of the two."),
        "SEL" => ("As IN0 and IN1", "IN0 or IN1."),
        "TRUNC" => ("DInt", "IN with its decimals cut off."),
        "ROUND" => ("DInt", "The whole number nearest to IN."),
        "ROL" | "ROR" => ("As IN", "The rotated value."),
        _ => return None,
    })
}

/// A topic on a ladder box, standard function block or standard function.
fn instruction(id: &str, k: Option<&BoxKind>) -> Option<Topic> {
    use BoxKind as B;
    let fb = StdFb::from_name(id);
    let func = std_function(id);
    let new = |title: &str, group| Topic::new(id, title, group);
    let g = Group::Timers;
    let t = match id {
        "TON" => new("TON: on-delay timer", g)
            .text("Turns Q on when IN has been TRUE for the time PT without a break. When IN goes FALSE, Q goes off at once and the time starts again from 0.")
            .lad(vec![no("\"Start\""), bx(B::Ton, "\"Start_Delay\"", &[("PT", "T#5s")]), coil_of(CoilKind::Normal, "\"Motor\"")])
            .st("#tmr(IN := \"Start\", PT := T#5s);\n\"Motor\" := #tmr.Q;")
            .see(&["TOF", "TP", LITERALS]),
        "TOF" => new("TOF: off-delay timer", g)
            .text("Turns Q on together with IN, and keeps it on for the time PT after IN has gone FALSE. If IN comes back before that, Q just stays on.")
            .lad(vec![no("\"Motor\""), bx(B::Tof, "\"Fan_Run_On\"", &[("PT", "T#30s")]), coil_of(CoilKind::Normal, "\"Fan\"")])
            .st("#off_tmr(IN := \"Motor\", PT := T#30s);\n\"Fan\" := #off_tmr.Q;")
            .see(&["TON", "TP", LITERALS]),
        "TP" => new("TP: pulse timer", g)
            .text("Makes a pulse of a fixed length: a rising edge of IN turns Q on for the time PT. What IN does during the pulse makes no difference.")
            .lad(vec![no("\"Part_Sensor\""), bx(B::Tp, "\"Eject_Pulse\"", &[("PT", "T#500ms")]), coil_of(CoilKind::Normal, "\"Ejector\"")])
            .st("#pulse(IN := \"Part_Sensor\", PT := T#500ms);\n\"Ejector\" := #pulse.Q;")
            .see(&["TON", "TOF", LITERALS]),
        "CTU" => new("CTU: count up", g)
            .text("Adds 1 to CV at each rising edge of CU. Q is TRUE from the moment the count has reached PV.")
            .note("CV stops at 32767.")
            .lad(vec![no("\"Part_Sensor\""), bx(B::Ctu, "\"Part_Counter\"", &[("R", "\"Reset\""), ("PV", "100"), ("CV", "\"Parts\"")]), coil_of(CoilKind::Normal, "\"Batch_Done\"")])
            .st("#up(CU := \"Part_Sensor\", R := \"Reset\", PV := 100, CV => \"Parts\");\n\"Batch_Done\" := #up.Q;")
            .see(&["CTD", "CTUD"]),
        "CTD" => new("CTD: count down", g)
            .text("Takes 1 from CV at each rising edge of CD. Q is TRUE when the count is 0 or below. LD loads the start value PV.")
            .note("After a cold start CV is 0, so Q is TRUE until LD has loaded PV. CV stops at -32768.")
            .lad(vec![no("\"Part_Sensor\""), bx(B::Ctd, "\"Parts_Left\"", &[("LD", "\"Reset\""), ("PV", "100"), ("CV", "\"Parts\"")]), coil_of(CoilKind::Normal, "\"Batch_Done\"")])
            .st("#down(CD := \"Part_Sensor\", LD := \"Reset\", PV := 100, CV => \"Parts\");\n\"Batch_Done\" := #down.Q;")
            .see(&["CTU", "CTUD"]),
        "CTUD" => new("CTUD: count up and down", g)
            .text("Counts CV up at rising edges of CU and down at rising edges of CD. QU tells that the count has reached PV, QD that it is 0 or below.")
            .note("CV stays within -32768 and 32767.")
            .st("#both(CU := \"Car_In\", CD := \"Car_Out\", R := \"Reset\", LD := FALSE, PV := 50, CV => \"Cars\");\n\"Full\" := #both.QU;")
            .see(&["CTU", "CTD"]),
        "R_TRIG" => new("R_TRIG: rising edge", g)
            .text("Finds the moment a signal comes on: Q is TRUE for one call when CLK changes from FALSE to TRUE.")
            .note("If CLK is already TRUE at the first call after a cold start, that counts as an edge.")
            .st("#edge(CLK := \"Start\");\nIF #edge.Q THEN\n    \"Starts\" := \"Starts\" + 1;\nEND_IF;")
            .see(&["F_TRIG", "CONTACT P"]),
        "F_TRIG" => new("F_TRIG: falling edge", g)
            .text("Finds the moment a signal goes off: Q is TRUE for one call when CLK changes from TRUE to FALSE.")
            .st("#fall(CLK := \"Motor\");\nIF #fall.Q THEN\n    \"Stops\" := \"Stops\" + 1;\nEND_IF;")
            .see(&["R_TRIG", "CONTACT N"]),
        COMPARE => {
            let ops = CmpOp::ALL
                .map(|op| {
                    let (text, st) = match op {
                        CmpOp::Eq => ("IN1 equals IN2.", "="),
                        CmpOp::Ne => ("IN1 differs from IN2.", "<>"),
                        CmpOp::Gt => ("IN1 is greater than IN2.", ">"),
                        CmpOp::Ge => ("IN1 is greater than or equal to IN2.", ">="),
                        CmpOp::Lt => ("IN1 is less than IN2.", "<"),
                        CmpOp::Le => ("IN1 is less than or equal to IN2.", "<="),
                    };
                    row(op.symbol(), format!("ST: {st}"), text)
                })
                .into();
            new("CMP: compare", Group::Compare)
                .text("Compares two values, like a contact: the rung goes on with power when the comparison is true.")
                .table("Comparisons", ops)
                .note("Numbers of different types are compared in a type that holds both. Bool can only be compared with == and <>.")
                .note("Calculated Real values are rarely exactly equal: compare them with >= or <=, or check that the difference is small.")
                .lad(vec![bx(B::Cmp(CmpOp::Gt), "", &[("IN1", "\"Level\""), ("IN2", "90")]), coil_of(CoilKind::Normal, "\"Alarm\"")])
                .st("\"Alarm\" := \"Level\" > 90;")
                .see(&["LIMIT", OPERATORS])
        }
        "MOVE" => new("MOVE: copy a value", Group::Compare)
            .text("Copies IN to OUT1.")
            .note("For a conversion that can lose something, such as Real to Int, use CONV.")
            .note("A whole structure or array can't be moved: move its members. COM_Read and COM_Write copy whole DBs from and to inputs and outputs.")
            .lad(vec![no("\"Start\""), bx(B::Move, "", &[("IN", "1500"), ("OUT1", "\"Speed_SP\"")])])
            .st("IF \"Start\" THEN\n    \"Speed_SP\" := 1500;\nEND_IF;")
            .see(&["CONV", "COM_READ"]),
        "CONV" => new("CONV: convert to another type", Group::Compare)
            .text("Converts IN to the type of the variable at OUT.")
            .note("Real to integer rounds to the nearest whole number. A value outside the range of the type at OUT wraps around: Int 300 to USInt gives 44.")
            .note("In ST, use the X_TO_Y functions.")
            .lad(vec![bx(B::Conv, "", &[("IN", "\"Speed\""), ("OUT", "\"Speed_SP\"")])])
            .st("\"Speed_SP\" := REAL_TO_INT(\"Speed\");")
            .see(&[CONVERSIONS, "MOVE", "ROUND", "TRUNC"]),
        "ADD" | "SUB" | "MUL" | "DIV" => {
            let (title, text, kind, st) = match id {
                "ADD" => ("ADD: addition", "OUT = IN1 + IN2.", B::Add, "+"),
                "SUB" => ("SUB: subtraction", "OUT = IN1 - IN2.", B::Sub, "-"),
                "MUL" => ("MUL: multiplication", "OUT = IN1 * IN2.", B::Mul, "*"),
                _ => ("DIV: division", "OUT = IN1 / IN2.", B::Div, "/"),
            };
            let t = new(title, Group::Math).text(text);
            let t = if id == "DIV" {
                t.note("With integers the decimals are cut off: 7 / 2 = 3. Connect Real values for an exact result. The remainder is `MOD` in ST.")
                    .note("Dividing an integer by 0 stops the PLC with a fault: check the divisor first. With Real values there is no fault; the result is infinite or not a number.")
                    .note("A Time can be divided by an integer.")
            } else {
                t.note("Integers wrap around like on a real PLC: Int 32767 + 1 = -32768. Use DInt or Real variables where the result can get large; the calculation is made in the type of the inputs.")
                    .note(if id == "MUL" { "A Time can be multiplied by an integer." } else { "Two Time values can be combined, too." })
            };
            t.lad(vec![bx(kind, "", &[("IN1", "\"Parts\""), ("IN2", "2"), ("OUT", "\"Speed_SP\"")])])
                .st(&format!("\"Speed_SP\" := \"Parts\" {st} 2;"))
                .see(&[OPERATORS, "LIMIT"])
        }
        "LIMIT" => new("LIMIT: keep a value within limits", Group::Math)
            .text("Gives IN, but never less than MN and never more than MX.")
            .note("If MN is larger than MX by mistake, the result is MX.")
            .lad(vec![bx(B::Limit, "", &[("MN", "0"), ("IN", "\"Level\""), ("MX", "100"), ("OUT", "\"Speed_SP\"")])])
            .st("\"Speed_SP\" := LIMIT(MN := 0, IN := \"Level\", MX := 100);")
            .see(&["MIN", "MAX", "SCALE_X"]),
        "NORM_X" => new("NORM_X: normalise to 0.0 … 1.0", Group::Math)
            .text("Turns a value within MIN..MAX into a number from 0.0 to 1.0. With SCALE_X after it, a raw analog value becomes a value in units.")
            .note("VALUE outside MIN..MAX gives a result below 0.0 or above 1.0. MIN and MAX must differ.")
            .note("The result is a Real, or an LReal if an input is one.")
            .lad(vec![bx(B::NormX, "", &[("MIN", "0"), ("VALUE", "\"Level_Raw\""), ("MAX", "27648"), ("OUT", "\"Level_Norm\"")])])
            .st("\"Level_Norm\" := NORM_X(MIN := 0, VALUE := \"Level_Raw\", MAX := 27648);\n\"Pressure\" := SCALE_X(MIN := 0.0, VALUE := \"Level_Norm\", MAX := 10.0);")
            .see(&["SCALE_X", "LIMIT", IO]),
        "SCALE_X" => new("SCALE_X: scale 0.0 … 1.0 to a range", Group::Math)
            .text("Turns a number from 0.0 to 1.0 into a value within MIN..MAX, normally one made with NORM_X.")
            .note("VALUE outside 0.0..1.0 gives a result outside MIN..MAX.")
            .note("The result takes the type of the variable it is assigned to.")
            .lad(vec![bx(B::ScaleX, "", &[("MIN", "0.0"), ("VALUE", "\"Level_Norm\""), ("MAX", "10.0"), ("OUT", "\"Pressure\"")])])
            .st("\"Pressure\" := SCALE_X(MIN := 0.0, VALUE := \"Level_Norm\", MAX := 10.0);")
            .see(&["NORM_X", "LIMIT"]),
        "SHL" => new("SHL: shift left", Group::Bits)
            .note("Bits shifted out on the left are lost. Each bit to the left doubles a number.")
            .lad(vec![bx(B::Shl, "", &[("IN", "\"Status_Word\""), ("N", "4"), ("OUT", "\"Result_Word\"")])])
            .st("\"Result_Word\" := SHL(IN := \"Status_Word\", N := 4);")
            .see(&["SHR", "ROL", "SWAP"]),
        "SHR" => new("SHR: shift right", Group::Bits)
            .note("Bits shifted out on the right are lost.")
            .lad(vec![bx(B::Shr, "", &[("IN", "\"Status_Word\""), ("N", "8"), ("OUT", "\"Result_Word\"")])])
            .st("\"Result_Word\" := SHR(IN := \"Status_Word\", N := 8);")
            .see(&["SHL", "ROR", "SWAP"]),
        "SWAP" => new("SWAP: reverse the bytes", Group::Bits)
            .lad(vec![bx(B::Swap, "", &[("IN", "\"Status_Word\""), ("OUT", "\"Result_Word\"")])])
            .st("\"Result_Word\" := SWAP(\"Status_Word\");")
            .see(&["SHL", "SHR"]),
        "ROL" => new("ROL: rotate left", Group::Bits)
            .text("Moves the bits of IN to the left by N places. Bits pushed out on the left come back in on the right.")
            .st("\"Result_Word\" := ROL(IN := \"Status_Word\", N := 1);")
            .see(&["ROR", "SHL"]),
        "ROR" => new("ROR: rotate right", Group::Bits)
            .text("Moves the bits of IN to the right by N places. Bits pushed out on the right come back in on the left.")
            .st("\"Result_Word\" := ROR(IN := \"Status_Word\", N := 1);")
            .see(&["ROL", "SHR"]),
        "SET_CLOCK" => new("SET_CLOCK: set the date and time", Group::Clock)
            .text("For devices without network time: a Pico without Wi-Fi, or a Pico W or Raspberry Pi off the network. The program then has the date and time in the system tags `_Date`, `_TOD` and `_Weekday`.")
            .note("Call it once, on an edge. A call in every cycle sets the same time again and again, so the clock stands still.")
            .note("The time zone and summer time are set in Project properties.")
            .note("The clock runs on until a power cycle; there is no battery. The IDE also sends the PC's time when it connects to a device without network time.")
            .note("Needs Pico firmware or a Raspberry Pi runtime v0.7.0 or newer.")
            .lad(vec![edge("\"Set_Button\"", "\"Set_Mem\""), bx(B::SetClock, "", &[("DATE", "\"Set_Date\""), ("TOD", "\"Set_Time\""), ("RET_VAL", "\"Clock_Status\"")])])
            .st("#edge(CLK := \"Set_Button\");\nIF #edge.Q THEN\n    \"Clock_Status\" := SET_CLOCK(DATE := \"Set_Date\", TOD := \"Set_Time\");\nEND_IF;")
            .see(&[SYSTEM, SETTINGS, "CONTACT P"]),
        "COM_READ" | "COM_WRITE" => {
            let read = id == "COM_READ";
            let t = new(if read { "COM_Read: inputs to a DB" } else { "COM_Write: a DB to outputs" }, Group::Clock)
                .text("The bytes are laid out as in a Siemens DB with standard access, so device manuals can be followed as they are: Bools are packed eight to a byte; larger values, structures and arrays start at an even byte. A DB made from a PLC data type fits well.")
                .note("Numbers of Profinet devices are turned around from high byte first. Other IO is read and written the way a tag at the same address is.")
                .note("To use one FC or FB for several devices, give it an Input of type HW_IO and connect that to LADDR. In the call, connect a tag at the device's first byte (say \"Drive1_In\" at %IB4), %IB4 or 4: the block gets the address, not the value there. For the data, use an InOut of a PLC data type.")
                .note("Using RET_VAL needs a runtime v0.10.0 or newer (in ST the call always has it); a ladder box without it runs on older ones too. In the simulator RET_VAL is always 0.");
            if read {
                t.lad(vec![bx(B::ComRead, "", &[("LADDR", "%IB4"), ("LEN", "12"), ("RET_VAL", "\"Com_Status\""), ("RECORD", "\"Drive_DB\"")])])
                    .st("\"Com_Status\" := COM_Read(LADDR := %IB4, LEN := 12, RECORD => \"Drive_DB\");")
                    .see(&["COM_WRITE", PROFINET, DATA_BLOCKS])
            } else {
                t.lad(vec![bx(B::ComWrite, "", &[("LADDR", "%QB4"), ("LEN", "12"), ("RECORD", "\"Drive_DB\""), ("RET_VAL", "\"Com_Status\"")])])
                    .st("\"Com_Status\" := COM_Write(LADDR := %QB4, LEN := 12, RECORD := \"Drive_DB\");")
                    .see(&["COM_READ", PROFINET, DATA_BLOCKS])
            }
        }
        "ABS" => new("ABS: absolute value", Group::Math)
            .text("Makes a negative value positive.")
            .note("The lowest value of an integer type has no positive counterpart: ABS of Int -32768 is -32768.")
            .st("\"Speed\" := ABS(\"Speed\");")
            .see(&["MIN", "MAX"]),
        "SQRT" => new("SQRT: square root", Group::Math)
            .text("The square root of a number.")
            .note("A negative number gives \"not a number\", without a fault.")
            .st("\"Speed\" := SQRT(\"Pressure\");")
            .see(&["EXPT"]),
        "LN" => new("LN: natural logarithm", Group::Math)
            .text("The logarithm to base e, the reverse of EXP.")
            .note("0 gives minus infinity and a negative number \"not a number\", without a fault.")
            .st("\"Speed\" := LN(\"Pressure\");")
            .see(&["LOG", "EXP"]),
        "LOG" => new("LOG: logarithm to base 10", Group::Math)
            .text("The logarithm to base 10: LOG(1000.0) = 3.0.")
            .note("0 gives minus infinity and a negative number \"not a number\", without a fault.")
            .st("\"Speed\" := LOG(\"Pressure\");")
            .see(&["LN", "EXPT"]),
        "EXP" => new("EXP: power of e", Group::Math).text("e (2.718…) to the power of IN, the reverse of LN.").st("\"Speed\" := EXP(\"Pressure\");").see(&["LN", "EXPT"]),
        "EXPT" => new("EXPT: power", Group::Math)
            .text("Raises a number to a power. The operator `**` does the same: `EXPT(2.0, 3.0)` is `2.0 ** 3.0` = 8.0.")
            .st("\"Speed\" := EXPT(IN1 := \"Pressure\", IN2 := 2.0);")
            .see(&["SQRT", OPERATORS]),
        "SIN" | "COS" | "TAN" => {
            let title = match id {
                "SIN" => "SIN: sine",
                "COS" => "COS: cosine",
                _ => "TAN: tangent",
            };
            new(title, Group::Math)
                .text("The angle is in radians. Multiply degrees by π / 180 = 0.01745329 first.")
                .st(&format!("\"Speed\" := {id}(\"Angle\" * 0.01745329);"))
                .see(match id {
                    "SIN" => &["COS", "TAN", "ASIN"],
                    "COS" => &["SIN", "TAN", "ACOS"],
                    _ => &["SIN", "COS", "ATAN"],
                })
        }
        "ASIN" | "ACOS" | "ATAN" => {
            let (title, inverse) = match id {
                "ASIN" => ("ASIN: arc sine", "SIN"),
                "ACOS" => ("ACOS: arc cosine", "COS"),
                _ => ("ATAN: arc tangent", "TAN"),
            };
            let t = new(title, Group::Math).text(format!("Finds the angle, in radians, whose {} is IN. Multiply by 180 / π = 57.29578 for degrees.", inverse.to_lowercase()));
            let t = if id == "ATAN" { t } else { t.note("A value outside -1.0..1.0 gives \"not a number\", without a fault.") };
            t.st(&format!("\"Angle\" := {id}(\"Level_Norm\") * 57.29578;")).see(&[inverse])
        }
        "MIN" => new("MIN: smaller of two values", Group::Math)
            .text("Gives the smaller of two values.")
            .st("\"Speed\" := MIN(\"Speed\", 100.0);")
            .see(&["MAX", "LIMIT"]),
        "MAX" => new("MAX: larger of two values", Group::Math)
            .text("Gives the larger of two values.")
            .st("\"Speed\" := MAX(\"Speed\", 0.0);")
            .see(&["MIN", "LIMIT"]),
        "SEL" => new("SEL: choose between two values", Group::Compare)
            .text("Gives IN0 when G is FALSE and IN1 when G is TRUE.")
            .st("\"Speed_SP\" := SEL(G := \"Start\", IN0 := 0, IN1 := 1500);")
            .see(&["IF", "CASE"]),
        "TRUNC" => new("TRUNC: cut off the decimals", Group::Compare)
            .text("Turns a Real into a whole number by dropping its decimals: 2.9 gives 2, -2.9 gives -2.")
            .st("\"Total\" := TRUNC(\"Speed\");")
            .see(&["ROUND", CONVERSIONS]),
        "ROUND" => new("ROUND: round to a whole number", Group::Compare)
            .text("Turns a Real into the nearest whole number. Halves go away from zero: 2.5 gives 3, -2.5 gives -3.")
            .st("\"Total\" := ROUND(\"Speed\");")
            .see(&["TRUNC", CONVERSIONS]),
        _ => return None,
    };

    let mut t = t;
    // The ladder box's own one-line help, without the parameters: they are in the table.
    if let Some(help) = k.map(|k| k.help()).filter(|h| !h.is_empty()) {
        let first = help.split_once(". ").map_or(help, |(s, _)| s).trim_end_matches('.');
        t.text.insert(0, format!("{first}."));
    }

    // Inputs and outputs, from the code.
    let (mut inputs, mut outputs) = (Vec::new(), Vec::new());
    if let Some(fb) = fb {
        for (name, ty, _, param) in fb.fields() {
            let r = pin_row(id, name, Some(std_field_type(fb, *ty).name(&[])));
            if *param == Param::Out { outputs.push(r) } else { inputs.push(r) }
        }
        if k.is_some() {
            t.notes.insert(0, format!("In ladder, the rung drives {} and {} continues the rung.", fb.power_input(), fb.power_output()));
            t.notes.push("It keeps its values in an instance. Inserting the box creates one: an instance DB, or a Static variable when you are inside an FB.".into());
            t.notes.push(format!("In ST, declare a Static variable of type {} in an FB and call it by name (`#name(…);`), or call an instance DB (`\"Name\"(…);`).", fb.name()));
        } else {
            t.notes.push(format!("Only in ST: there is no ladder box for it. Declare a Static variable of type {} in an FB and call it by name.", fb.name()));
        }
        t.notes.push("Use a separate instance for each, and call it in every cycle.".into());
    } else if let Some(k) = k {
        for p in k.default_pins() {
            let r = pin_row(id, &p.name, None);
            if p.dir == PinDir::Out { outputs.push(r) } else { inputs.push(r) }
        }
        if !matches!(k, B::Cmp(_)) {
            t.notes.insert(0, "In ladder, the box works while the rung has power; without power its outputs keep their values. Power goes on past the box unchanged.".into());
        }
    } else if let Some(f) = func {
        inputs.extend(f.params.iter().map(|p| pin_row(id, p, None)));
        if let Some((ty, text)) = result_doc(id) {
            outputs.push(row("Result", ty, text));
        }
        t.notes.push("Only in ST: there is no ladder box for it.".into());
    }
    if func.is_some_and(|f| f.params.len() > 1) && !matches!(id, "COM_READ" | "COM_WRITE") {
        t.notes.push("In ST, the parameters can also be given in this order without their names.".into());
    }
    Some(t.table("Inputs", inputs).table("Outputs", outputs))
}

fn reserved(f: &StdFunction) -> Topic {
    let (title, text, see): (&str, &str, &[&str]) = match f.name {
        "MUX" => ("MUX: choose one of several values", "Use CASE, or SEL for two values.", &["CASE", "SEL"]),
        "LEN" => ("LEN: length of a string", "Strings are not supported yet.", &[TYPES]),
        "CONCAT" => ("CONCAT: join strings", "Strings are not supported yet.", &[TYPES]),
        "LEFT" => ("LEFT: start of a string", "Strings are not supported yet.", &[TYPES]),
        "RIGHT" => ("RIGHT: end of a string", "Strings are not supported yet.", &[TYPES]),
        "MID" => ("MID: middle of a string", "Strings are not supported yet.", &[TYPES]),
        n => (n, "", &[]),
    };
    Topic::new(f.name, title, Group::St)
        .text(format!("Not available yet: the editor knows the name, but the compiler reports \"{} is not supported yet\". {text}", f.name))
        .see(see)
}

// ---- Technology objects ----------------------------------------------------------------

/// A box drawn with the type of each pin in place of an operand.
fn typed_box(kind: BoxKind, instance: String, pins: Vec<(String, PinDir, String)>) -> (String, Network) {
    let pins = pins.into_iter().map(|(name, dir, operand)| BoxPin { name, dir, operand }).collect();
    let b = LadElem::Box(FuncBox { kind, instance, pins });
    ("In ladder, with the type of each pin".into(), Network { elements: vec![b], ..Default::default() })
}

fn tpo(ty: TpoType) -> Topic {
    let pi_only = "Raspberry Pi only (and the simulator); the Pico can't run it.";
    let id = ty.fb_name().to_uppercase();
    let mut t = Topic::new(&id, &format!("{}: {}", ty.fb_name(), ty.label()), Group::Tpo).text(ty.description());
    let rows = |pins: &[plc_core::tpo::TpoPin]| pins.iter().map(|p| row(p.name, p.data_type, p.help)).collect();
    t = t.table("Inputs", rows(ty.inputs())).table("Outputs", rows(ty.outputs()));
    let config = ty
        .params()
        .iter()
        .map(|p| {
            let mut text = p.help.to_string();
            if !p.options.is_empty() {
                let o: Vec<String> = p.options.iter().enumerate().map(|(i, o)| format!("{i} = {o}")).collect();
                text.push_str(&format!(" {}.", o.join(", ")));
            }
            let unit = if p.unit.is_empty() { String::new() } else { format!(" {}", p.unit) };
            text.push_str(&format!(" Default: {}{unit}.", p.default));
            row(p.name, p.data_type, text)
        })
        .collect();
    t = t.table("Configuration (on the object's page)", config);

    t = t.note(format!("In ladder, the rung drives {} and {} continues the rung. Insert the box from the Technology menu.", ty.power_input(), ty.power_output()));
    if let Some((mode, pins)) = ty.hardware() {
        let how = if pins.is_empty() {
            "Pick the channel on the object's page.".to_string()
        } else {
            let p: Vec<&str> = pins.iter().map(|p| p.0).collect();
            format!("Connect {} to it; inserting the box in ladder does so when the project has just one such channel.", p.join(", "))
        };
        t = t.note(format!("It works with a channel set to \"{}\" in Device configuration. {how}", mode.label()));
    }
    match ty {
        TpoType::Rfg => {}
        TpoType::RcServo => {
            t = t
                .note("There is no feedback from the servo: InPos and ActPos tell what is commanded. At the first call the servo is taken to be at Position already.")
                .note("On a Pico, two pins on the same PWM slice (GPIO 0/1, 2/3, … 14/15, 16/17, …) run at the same frequency, so a servo and a 1 kHz PWM output can't share one.");
        }
        TpoType::Stepper => {
            t = t.note(format!("Up to {MAX_FAST} encoders and steppers in all. The pulses don't depend on the PLC cycle, up to {} kHz.", plc_vm::hsio::MAX_STEP_HZ / 1000));
        }
        TpoType::EncDial | TpoType::EncPos => {
            t = t.note(format!("Up to {MAX_FAST} encoders and steppers in all. An encoder gives 4 counts per line, up when A leads B."));
        }
        TpoType::NeoPixel => {
            t = t
                .note(format!("Up to {} LEDs per string. On a Pico: any pin, up to {MAX_LED_STRINGS} strings. On a Raspberry Pi: one string on GPIO10, with SPI turned on in `sudo raspi-config`.", plc_vm::stdfb::NEO_MAX))
                .note("Mind the 5 V supply: about 60 mA per LED at full white.");
        }
        TpoType::Serial => {
            t = t
                .text(format!("With 8 data bits a telegram is STX (02), the number of words, each word high byte first, the checksum, and ETX (03): up to {MAX_SERIAL_WORDS} words. With 7 data bits the same bytes go as hex text between `:` and CR LF. The checksum covers the number of words and the data; a CRC is sent low byte first."))
                .note("The pins are 3.3 V: put a converter such as a MAX3232 in between for RS232 levels.")
                .note("On a Pico: TX on GPIO0, 12 or 16 (UART0) or GPIO4, 8 or 20 (UART1), up to 2 ports. On a Raspberry Pi: GPIO14/15, with the serial port turned on and its login shell off in `sudo raspi-config`.")
                .note("Needs Pico firmware or a Raspberry Pi runtime v0.3.0 or newer.");
        }
        TpoType::WebServer => {
            t = t
                .note(format!("One web server per program, with up to {MAX_WEB_TAGS} tags."))
                .note("Runs on a Raspberry Pi (runtime v0.3.0 or newer), and on a Pico W or Pico 2 W with the Wi-Fi firmware. The Wi-Fi network is set on the object's page. A Pico without Wi-Fi can't run it.")
                .note("`POST /api/write` with `tag=<name>&value=<v>&pin=<PIN>` changes a value.");
        }
        TpoType::OpcUa => {
            t = t
                .note(format!("One OPC UA server per program, with up to {MAX_OPCUA_TAGS} tags."))
                .note("With a user name and password on the object's page, clients must log in; without them, access is anonymous.")
                .note(format!("{pi_only} Needs a runtime v0.5.0 or newer."));
        }
        TpoType::ModbusServer => {
            t = t
                .note("Function codes 1 to 6, 15 and 16. Any unit identifier is answered. A DInt, Real, DWord or Time takes two registers, an LReal or LInt four.")
                .note("One Modbus server per program.")
                .note(format!("{pi_only} Needs a runtime v0.6.0 or newer."));
        }
        TpoType::ModbusClient => {
            t = t
                .note(format!("Up to {MAX_MODBUS_CLIENTS} clients per program, with up to {MAX_MODBUS_JOBS} jobs each. A lost connection is made again by itself."))
                .note(format!("{pi_only} Needs a runtime v0.6.0 or newer."));
        }
        TpoType::RtuMaster | TpoType::RtuSlave => {
            t = t
                .note("The port is one of the Raspberry Pi: `/dev/ttyUSB0` for a USB adapter, or `/dev/serial0` for GPIO14 and GPIO15 with a transceiver. Baud, Parity and StopBits must be the same in every device on the line; there are always 8 data bits.")
                .note("RS-485: join A to A and B to B (some makers name them the other way round), and put 120 Ω across the line at its two ends. The adapter must switch its direction by itself and not echo what it sends; there is no output for a DE/RE pin.");
            t = if ty == TpoType::RtuMaster {
                t.note(format!("One master serves a whole line, with up to {MAX_MODBUS_JOBS} jobs. A slave that doesn't answer costs one Timeout per round, and the other jobs still run."))
                    .note("After a value was not answered in time, a late answer can be taken for that of the next job when both read as many registers of the same slave. Keep Timeout longer than the slowest slave needs.")
            } else {
                t.note("Function codes 1 to 6, 15 and 16. Requests for other slaves are ignored; a write to slave 0 is for all and gets no answer. The answer goes out after the current cycle, so the master's timeout must be longer than the cycle time.")
            };
            t = t
                .note(format!("Up to {MAX_RTU_PORTS} Modbus RTU objects per program, each with a port of its own."))
                .note(format!("{pi_only} Needs a runtime v0.16.0 or newer. The simulator uses a serial port of this computer, picked in the simulation panel."));
        }
        TpoType::LogixClient => {
            t = t
                .note(format!("Up to {MAX_LOGIX_CLIENTS} clients per program, with up to {MAX_LOGIX_JOBS} jobs each. A lost connection is made again by itself."))
                .note("AB tags are named as in Studio 5000: `Speed`, `Line[2].Motor.Run`, `Program:MainProgram.Count`. BOOL, SINT, INT, DINT and REAL, and arrays of them; not strings, whole structures, or single bits of an integer.")
                .note("One job moves up to 100 DINT or REAL, 200 INT, 400 SINT, or 3169 BOOL. Of a BOOL array only the bits of the job are written.")
                .note("EtherNet/IP has no login: use it on a network you trust.")
                .note(format!("{pi_only} Needs a runtime v0.15.0 or newer."));
        }
        TpoType::EtherNetIp => {
            t = t
                .note("In Studio 5000: a Generic Ethernet Module (ETHERNET-MODULE) with Comm Format `Data - DINT`. The object's page shows its instances and sizes, and the sizes must match, or the controller shows a module fault and LastError says why.")
                .note("SendDB is what the controller reads (its Input), RecvDB what it writes (its Output): up to 496 bytes each, as they lie in the DB. The data of one cycle stays together.")
                .note("In STOP, or with Enable FALSE, the connection ends, so the controller's module faults instead of showing old values. When the controller is lost or leaves Run mode, RecvDB goes to zero, or keeps its values with OnLoss 1.")
                .note("One adapter per program, and one controller that writes; others can listen (Input Only, output instance 198). The RPI is 2 ms to 3.2 s. Ports: TCP 44818 and UDP 2222.")
                .note("EtherNet/IP has no login: any scanner on the network can write RecvDB. It is not for safety functions.")
                .note(format!("{pi_only} Needs a runtime v0.16.0 or newer."));
        }
        TpoType::Profinet => {
            t = t
                .note("It needs a vendor ID and a device ID of your own, which PROFIBUS & PROFINET International gives to manufacturers. They start empty; until both are set on the object's page the device doesn't run (LastError 1) and no GSD file can be exported.")
                .note("Export the GSD file on the object's page and install it in the controller's engineering tool. Slot 1 is SendDB (the controller's inputs), slot 2 is RecvDB (its outputs), up to 512 bytes each. After a change of the variables of either DB, export it again: until then LastError is 3.")
                .note("Numbers go high byte first, as the controller has them. A Bool takes a whole byte.")
                .note("The name of station is the project's and the IP address the Raspberry Pi's: enter the same in the controller's project. LastError 4 or 5: the controller wants others.")
                .note("In STOP the connection stays and the data is marked bad. With Enable FALSE the device leaves the network. When the controller is lost or in STOP, RecvDB goes to zero, or keeps its values with OnLoss 1.")
                .note("One per program, with one controller at a time; update times of 2 to 512 ms (real-time class 1, no IRT). The PLC can control PROFINET devices of its own on the same port.")
                .note("PROFINET has no login: any controller on the network can write RecvDB. It is not for safety functions (PROFIsafe).")
                .note("Raspberry Pi only; the simulator has no PROFINET. Needs a runtime v0.16.0 or newer.");
        }
        TpoType::Csv => {
            t = t
                .note("A record is a row: choose a DB, or a member of one, on the object's page. An array gives a row per element, and each member of the data type is a column. An `Array of Char` is a text.")
                .note("The file name can have parts that change: `{date}`, `{time}`, `{no}` (the FileNo input) and `{name}` (text of the program). `log_{date}.csv` starts a new file every day. A name with a folder in it, or any character but letters, digits, `_` `-` `.` and spaces, is refused with Status 16#8002.")
                .note("Read is all or nothing: if a value doesn't fit its member, no record is changed, and ErrorRow says where. To go through a long file, read Rows records from Row on, until Row is more than FileRows.")
                .note("Req works on its rising edge, and a request takes some cycles. Wait for Done or Error before the next one; Missed counts those that came too early.")
                .note("Excel with a decimal comma (French, German…) needs a semicolon as separator and Decimal comma.")
                .note("A row appended just before a power cut can be lost, since Linux writes it to the card some seconds later. Overwrite is safe: there is always the old file or the new one.")
                .note(format!("Up to {MAX_CSV_OBJECTS} per program, each with up to 10,000 records, 256 KB and 256 columns. Files of up to 10 MB, 100 MB and 1000 files in all; 100 MB of the disk is left free. Two objects can use the same file."))
                .note(format!("{pi_only} Needs a runtime v0.16.0 or newer."));
        }
    }
    let instance = format!("{}_1", ty.short_name());
    let pins = ty
        .inputs()
        .iter()
        .filter(|p| p.name != ty.power_input())
        .map(|p| (p, PinDir::In))
        .chain(ty.outputs().iter().map(|p| (p, PinDir::Out)))
        .map(|(p, dir)| (p.name.to_string(), dir, p.data_type.to_string()))
        .collect();
    t.lad = Some(typed_box(BoxKind::Tpo(ty), format!("\"{instance}\""), pins));
    t.st(&ty.st_example(&instance)).see(match ty {
        TpoType::Rfg => &[TPOS, "LIMIT"],
        TpoType::Stepper => &[TPOS, "TPO_ENCPOS", IO],
        TpoType::EncDial => &[TPOS, "TPO_ENCPOS", IO],
        TpoType::EncPos => &[TPOS, "TPO_ENCDIAL", "TPO_STEPPER", IO],
        TpoType::OpcUa => &[TPOS, "TPO_MODBUSSERVER", "TPO_WEBSERVER"],
        TpoType::ModbusServer => &[TPOS, "TPO_MODBUSCLIENT", "TPO_OPCUA"],
        TpoType::ModbusClient => &[TPOS, "TPO_MODBUSSERVER", "TPO_LOGIXCLIENT", PROFINET],
        TpoType::LogixClient => &[TPOS, "TPO_ETHERNETIP", "TPO_MODBUSCLIENT", "TPO_OPCUA"],
        TpoType::RtuMaster => &[TPOS, "TPO_MODBUSRTUSLAVE", "TPO_MODBUSCLIENT", "TPO_SERIAL"],
        TpoType::RtuSlave => &[TPOS, "TPO_MODBUSRTUMASTER", "TPO_MODBUSSERVER", "TPO_SERIAL"],
        TpoType::EtherNetIp => &[TPOS, "TPO_LOGIXCLIENT", "TPO_MODBUSSERVER", "TPO_PROFINET"],
        TpoType::Profinet => &[TPOS, PROFINET, "TPO_ETHERNETIP", DATA_BLOCKS],
        TpoType::Csv => &[TPOS, TYPES, "TPO_SERIAL"],
        TpoType::WebServer => &[TPOS, "TPO_OPCUA"],
        TpoType::RcServo | TpoType::NeoPixel | TpoType::Serial => &[TPOS, IO],
    })
}

// ---- Structured text -------------------------------------------------------------------

fn st_topics() -> Vec<Topic> {
    let g = Group::St;
    let endless = "A loop runs to its end within one PLC cycle. One that runs too long stops the PLC with a cycle time fault: don't wait for an input in a loop, use IF and let the next cycle look again.";
    let mut conv_rows = vec![
        row("INT_TO_REAL", "Integer to Real", "Any integer becomes a Real or LReal."),
        row("REAL_TO_INT", "Real to integer", "Rounds to the nearest whole number."),
        row("DINT_TO_INT", "Integer to integer", "Keeps the lower bits: a value too large for the new type wraps around."),
        row("WORD_TO_INT", "Bit string to integer", "Same bits, read as another type."),
        row("INT_TO_BOOL", "To Bool", "FALSE for 0, TRUE for anything else."),
        row("BOOL_TO_INT", "From Bool", "1 for TRUE, 0 for FALSE."),
        row("TIME_TO_DINT", "Time to number", "In milliseconds; DINT_TO_TIME goes back."),
    ];
    conv_rows.push(row("TOD_TO_DINT", "Time of day to number", "Milliseconds since midnight."));
    vec![
        Topic::new(ST, "Structured text: the language", g)
            .text("A block in structured text (ST, SCL in TIA Portal) is a list of statements, each ended with a semicolon. Upper and lower case make no difference.")
            .table(
                "Names",
                vec![
                    row("#name", "Local", "A variable of the block's own interface."),
                    row("\"Name\"", "Global", "A PLC tag, DB, FB instance or block."),
                    row("\"DB\".member", "Member", "A member of a DB, structure or FB instance: `#tmr.Q`."),
                    row("#list[#i]", "Array", "One element of an array. An index outside its limits stops the PLC."),
                    row("%IW64", "Address", "An input, output or memory address."),
                ],
            )
            .table(
                "Statements",
                vec![
                    row(":=", "Assignment", "`\"Motor\" := \"Start\" AND NOT \"Stop\";`"),
                    row("(…)", "Call", "Inputs with `:=`, outputs with `=>`: `#tmr(IN := \"Start\", PT := T#2s, ET => #t);`"),
                    row("IF, CASE", "Choice", "Run statements only under a condition."),
                    row("FOR, WHILE, REPEAT", "Loop", "Run statements several times."),
                    row("// …", "Comment", "To the end of the line. `(* … *)` can go over several lines."),
                ],
            )
            .note("A value is converted by itself only where nothing can be lost, such as Int to DInt or Real. For the rest there are the X_TO_Y functions.")
            .note("Strings are not supported yet.")
            .st("// Start the motor 2 s after the button, count the starts\n#tmr(IN := \"Start\", PT := T#2s);\n#edge(CLK := #tmr.Q);\nIF #edge.Q THEN\n    \"Starts\" := \"Starts\" + 1;\nEND_IF;\n\"Motor\" := #tmr.Q;")
            .see(&["IF", "CASE", "FOR", OPERATORS, LITERALS, CONVERSIONS, ST_EDITOR]),
        Topic::new("IF", "IF: do something under a condition", g)
            .text("Runs the statements after THEN when the condition is TRUE. ELSIF tests another condition when the ones before were FALSE; ELSE is for when none was TRUE. Both can be left out.")
            .note("The condition is a Bool.")
            .st("IF \"Level\" > 90 THEN\n    \"Alarm\" := TRUE;\nELSIF \"Level\" < 80 THEN\n    \"Alarm\" := FALSE;\nELSE\n    ; // in between: leave it\nEND_IF;")
            .see(&["CASE", "SEL", OPERATORS]),
        Topic::new("CASE", "CASE: choose by a number", g)
            .text("Runs the statements whose label matches the value of an integer. ELSE is for all other values and can be left out. Good for step sequences.")
            .note("Labels are integer constants: one value, several with commas, or a range such as `4..9`. Only the first matching label runs.")
            .st("CASE #step OF\n    0: // wait\n        IF \"Start\" THEN\n            #step := 1;\n        END_IF;\n    1, 2:\n        \"Motor\" := TRUE;\n    3..9:\n        \"Motor\" := FALSE;\n    ELSE\n        #step := 0;\nEND_CASE;")
            .see(&["IF", "SEL"]),
        Topic::new("FOR", "FOR: loop with a counter", g)
            .text("Runs the statements once for each value of the counter, from the first value to the last one, including it. BY sets the step; without it the step is 1.")
            .note("The counter is a plain integer variable. The step is a constant and can be negative to count down.")
            .note(endless)
            .st("#sum := 0;\nFOR #i := 0 TO 9 DO\n    #sum := #sum + #list[#i];\nEND_FOR;\nFOR #i := 9 TO 0 BY -1 DO\n    #list[#i] := 0;\nEND_FOR;")
            .see(&["WHILE", "REPEAT", "EXIT"]),
        Topic::new("WHILE", "WHILE: loop while a condition is TRUE", g)
            .text("Tests the condition first, and runs the statements again and again as long as it is TRUE. If it is FALSE at the start, they don't run at all.")
            .note(endless)
            .st("#i := 0;\nWHILE #i < 9 AND #list[#i] <> 0 DO\n    #i := #i + 1;\nEND_WHILE;")
            .see(&["REPEAT", "FOR", "EXIT"]),
        Topic::new("REPEAT", "REPEAT: loop until a condition is TRUE", g)
            .text("Runs the statements, then tests the condition after UNTIL, and repeats them until it is TRUE. They run at least once.")
            .note(endless)
            .st("#i := 0;\nREPEAT\n    #list[#i] := 0;\n    #i := #i + 1;\nUNTIL #i > 9\nEND_REPEAT;")
            .see(&["WHILE", "FOR", "EXIT"]),
        Topic::new("EXIT", "EXIT and CONTINUE: leave or go on in a loop", g)
            .text("EXIT ends the loop it is in. CONTINUE skips the rest of the statements and goes on with the next pass.")
            .note("Both work in FOR, WHILE and REPEAT, on the innermost loop.")
            .st("FOR #i := 0 TO 9 DO\n    IF #list[#i] = 0 THEN\n        CONTINUE;\n    END_IF;\n    IF #list[#i] < 0 THEN\n        EXIT;\n    END_IF;\n    #sum := #sum + #list[#i];\nEND_FOR;")
            .see(&["FOR", "WHILE", "REPEAT", "RETURN"]),
        Topic::new("RETURN", "RETURN: end the block", g)
            .text("Ends the block at once; the program goes on after the call. The rest of the block is not run in this cycle.")
            .note("Timers called further down are then not updated, and outputs written there keep their values.")
            .st("IF NOT \"Guard_Closed\" THEN\n    \"Motor\" := FALSE;\n    RETURN;\nEND_IF;\n\"Motor\" := \"Start\";")
            .see(&["EXIT", "IF"]),
        Topic::new("REGION", "REGION: name a part of the code", g)
            .text("Groups statements under a title, to keep long blocks readable. It has no effect on the program.")
            .st("REGION Motor control\n    \"Motor\" := \"Start\";\nEND_REGION")
            .see(&[ST]),
        Topic::new(OPERATORS, "Operators", g)
            .text("From the ones worked out first to the ones worked out last. Use brackets where in doubt.")
            .table(
                "Operators",
                vec![
                    row("**", NUMBER, "Power: `2.0 ** 3.0` = 8.0."),
                    row("-  NOT", "Number; Bool or bits", "Negative; opposite. On a Word or an integer, NOT turns every bit around."),
                    row("*  /  MOD", NUMBER, "Multiply, divide, remainder. Integers: 7 / 2 = 3 and 7 MOD 2 = 1. A Time can be multiplied and divided by an integer."),
                    row("+  -", "Number or Time", "Add, subtract."),
                    row("<  >  <=  >=", "Number, Time, Date, TOD", "Compare; the result is a Bool."),
                    row("=  <>", "Any elementary type", "Equal, not equal."),
                    row("AND  &", "Bool or bits", "TRUE when both are. On integers and Words: bit by bit."),
                    row("XOR", "Bool or bits", "TRUE when just one is."),
                    row("OR", "Bool or bits", "TRUE when at least one is."),
                ],
            )
            .note("Integers wrap around like on a real PLC: Int 32767 + 1 = -32768.")
            .note("Dividing an integer by 0 (also with MOD) stops the PLC with a fault.")
            .note("`:=` assigns; `=` compares.")
            .st("\"Motor\" := (\"Start\" OR \"Motor\") AND NOT \"Stop\";\n#odd := #i MOD 2 = 1;")
            .see(&["CMP", "EXPT", LITERALS]),
        Topic::new(LITERALS, "Constants: how to write values", g)
            .table(
                "Constants",
                vec![
                    row("TRUE, FALSE", "Bool", ""),
                    row("42, -5, 1_000", "Integer", "`_` only makes long numbers readable."),
                    row("16#FF, 2#1010, 8#17", "Integer", "Hexadecimal, binary and octal."),
                    row("3.14, 1.5E-3", "Real", "With a decimal point."),
                    row("T#5s, T#1h30m, T#250ms", "Time", "Units d, h, m, s and ms; at most about 24 days."),
                    row("D#2026-01-31", "Date", "Year-month-day, from 1990 to 2168."),
                    row("TOD#08:30:00.5", "Time_Of_Day", "Hours:minutes:seconds; the seconds can be left out."),
                    row("INT#5, WORD#16#FF", "Given type", "A constant of a certain type."),
                ],
            )
            .text("They can be used in ST, on ladder pins, and as start values.")
            .st("#t := T#1m30s;\n#w := 16#00FF;\n#x := 1.5E-3;\n\"Set_Date\" := D#2026-01-31;\n\"Set_Time\" := TOD#08:30;")
            .see(&[TYPES]),
        Topic::new(CONVERSIONS, "X_TO_Y: type conversions", g)
            .text("A function for each pair of elementary types: the name is the two types with `_TO_` between them. The table has the usual ones.")
            .table("Functions", conv_rows)
            .note("The compiler makes conversions that can't lose anything by itself, such as Int to DInt, Int to Real or Real to LReal.")
            .note("In ladder, use the CONV box.")
            .st("\"Speed_SP\" := REAL_TO_INT(\"Speed\");\n#x := DINT_TO_REAL(\"Total\") / 10.0;")
            .see(&["CONV", "ROUND", "TRUNC", TYPES]),
    ]
}

// ---- Data types, addresses, blocks -------------------------------------------------------

fn data_topics() -> Vec<Topic> {
    let g = Group::Data;
    let types = Elementary::ALL
        .into_iter()
        .map(|e| {
            let bits = if e == Elementary::String { String::new() } else { format!("{} bit{}", e.bits(), if e.bits() == 1 { "" } else { "s" }) };
            let text = match e {
                Elementary::Bool => "TRUE or FALSE.".to_string(),
                Elementary::Byte | Elementary::Word | Elementary::DWord | Elementary::LWord => {
                    format!("Bits, shown in hex: 16#0 to 16#{:X}.", int_range(e).1)
                }
                Elementary::Real => "Decimal number with about 7 digits.".into(),
                Elementary::LReal => "Decimal number with about 15 digits.".into(),
                Elementary::Time => "Length of time in ms, e.g. T#5s; at most about 24 days.".into(),
                Elementary::Date => "Date, e.g. D#2026-01-31.".into(),
                Elementary::Tod => "Time of day, e.g. TOD#08:30:00. TOD for short.".into(),
                Elementary::Char => "One character, by its number.".into(),
                Elementary::HwIo => "Where IO bytes start, for the LADDR of COM_Read and COM_Write. Only for an Input of an FC or FB.".into(),
                Elementary::String => "Not supported by the compiler yet.".into(),
                _ => {
                    let (lo, hi) = int_range(e);
                    format!("Whole number, {lo} to {hi}.")
                }
            };
            row(e.name(), bits, text)
        })
        .collect();
    let system = SYSTEM_TAGS.iter().map(|t| row(t.name, t.data_type, t.help)).collect();
    vec![
        Topic::new(BLOCKS, "Blocks: OB, FC, FB", g)
            .text("The program is made of blocks. Add one with Add new block in the project tree and choose ladder or structured text for it.")
            .table(
                "Kinds",
                vec![
                    row("OB", "Organization block", format!("Called by the system: Program cycle in every cycle, Startup once on the way to RUN, and up to {MAX_CYCLIC_INTERRUPTS} cyclic interrupts at a fixed interval.")),
                    row("FC", "Function", "Called by the program. Keeps nothing between calls; can have a return value."),
                    row("FB", "Function block", "Called with an instance, which keeps its inputs, outputs and Static variables between calls."),
                    row("DB", "Data block", "Holds data only."),
                ],
            )
            .table(
                "Interface",
                vec![
                    row("Input", "FC, FB", "Values the caller gives."),
                    row("Output", "FC, FB", "Values the caller gets."),
                    row("InOut", "FC, FB", "A variable of the caller that the block reads and writes. It must be connected."),
                    row("Static", "FB", "Kept between calls. Timers and other FBs can be declared here (multi-instance)."),
                    row("Temp", "OB, FC, FB", "Only during the call."),
                    row("Constant", "OB, FC, FB", "A name for a fixed value."),
                ],
            )
            .note("Write a comment in a block's Properties and beside its parameters: F1 on a call of the block shows them.")
            .note("Right-click a block in the project tree to rename it, delete it, create an instance DB or add it to a library.")
            .see(&[DATA_BLOCKS, LADDER, ST_EDITOR, LIBRARIES]),
        Topic::new(DATA_BLOCKS, "Data blocks (DB)", g)
            .text("A global DB holds variables that every block can use: `\"Data\".level`.")
            .table(
                "Kinds",
                vec![
                    row("Global", "", "With members of its own."),
                    row("Of a data type", "", "With the members of a PLC data type, following its later changes. Each simple member can have its own start value here."),
                    row("Instance", "", "The data of one FB, timer, counter or technology object. Its members are the FB's interface."),
                ],
            )
            .note("Retain keeps a value over a warm restart.")
            .note("Right-click a data type › Create DB makes a DB of it.")
            .st("\"Plant\".level := 50;\n\"Motor\" := \"Plant\".level > 20;")
            .see(&[UDTS, BLOCKS, "COM_READ"]),
        Topic::new(UDTS, "PLC data types", g)
            .text("A PLC data type (UDT) is a structure of your own, used as a type for variables, array elements and DBs. A change to the type goes to everything that uses it.")
            .note("In a type field write it in quotes, or pick it from the list: `\"MotorData\"`, `Array[1..4] of \"MotorData\"`.")
            .see(&[DATA_BLOCKS, TYPES]),
        Topic::new(TYPES, "Data types", g)
            .table("Elementary types", types)
            .text("Besides these there are arrays, PLC data types, and in an FB's Static section timers, counters and other FBs.")
            .note("An array is written `Array[0..9] of Int`. For more dimensions, use an array of arrays.")
            .see(&[LITERALS, UDTS, CONVERSIONS]),
        Topic::new(ADDRESSES, "Addresses: %I, %Q, %M", g)
            .text("An address is the area, the size and the first byte. A tag gives it a name, which is easier to read and follows its pin when addresses shift.")
            .table(
                "Areas",
                vec![
                    row("%I", format!("{} bytes", plc_vm::layout::I_SIZE), "Inputs, read before each cycle."),
                    row("%Q", format!("{} bytes", plc_vm::layout::Q_SIZE), "Outputs, sent after each cycle."),
                    row("%M", format!("{} bytes", plc_vm::layout::M_SIZE), "Memory for the program's own use."),
                ],
            )
            .table(
                "Sizes",
                vec![
                    row("%M10.3", "Bool", "Bit 3 of byte 10."),
                    row("%MB10", "8 bits", "Byte 10."),
                    row("%MW10", "16 bits", "Bytes 10 and 11."),
                    row("%MD10", "32 bits", "Bytes 10 to 13."),
                    row("%ML10", "64 bits", "Bytes 10 to 17."),
                ],
            )
            .note("Addresses overlap: %MW10 holds %MB10, %MB11 and %M10.0 to %M11.7. The tag table warns about it.")
            .see(&[TAGS, IO, SYSTEM]),
        Topic::new(SYSTEM, "System tags", g)
            .text("Built-in, read-only tags that work in every block, with or without quotes, and need no entry in the tag table.")
            .table("Tags", system)
            .note("The bits need Pico firmware or a Raspberry Pi runtime v0.3.0 or newer, the date and time tags v0.4.0 or newer.")
            .note("A Pico W has the time from the network (NTP), a Raspberry Pi from its system clock while NTP keeps it right, the simulator from the PC.")
            .lad(vec![no("\"Alarm\""), no("\"_Clock_1s\""), coil_of(CoilKind::Normal, "\"Alarm_Lamp\"")])
            .st("\"Alarm_Lamp\" := \"Alarm\" AND _Clock_1s;")
            .see(&["SET_CLOCK", SETTINGS]),
    ]
}

// ---- The IDE -----------------------------------------------------------------------------

fn io_modes() -> Vec<Row> {
    let modes = [
        IoMode::DigitalIn { pull: Pull::None, inverted: false },
        IoMode::DigitalOut,
        IoMode::AnalogIn,
        IoMode::PwmOut { freq_hz: 1000 },
        IoMode::ServoOut,
        IoMode::Encoder { b: 0 },
        IoMode::Stepper { dir: 0 },
        IoMode::NeoPixel,
        IoMode::Serial { rx: 0 },
    ];
    modes
        .into_iter()
        .map(|m| {
            let (addr, text) = match m {
                IoMode::DigitalIn { .. } => ("Bool, %I", "With pull-up or pull-down, and inverted if you want."),
                IoMode::DigitalOut => ("Bool, %Q", "On or off."),
                IoMode::AnalogIn => ("Int, %IW", "0 to 27648 for 0 to full scale. Pico only, GPIO26 to 28; the Raspberry Pi has none."),
                IoMode::PwmOut { .. } => ("Int, %QW", "Duty cycle, 0 to 27648. On a Raspberry Pi on GPIO12, 13, 18 and 19."),
                IoMode::ServoOut => ("Int, %QW", "50 Hz pulses; the value is their width in µs. Same pins as PWM."),
                IoMode::Encoder { .. } => ("DInt, %ID", "Counts, 4 per line. The second pin is B."),
                IoMode::Stepper { .. } => ("DInt, 2 × %QD, %ID", "Target position and speed in steps/s as outputs, steps made as input. The second pin is DIR."),
                IoMode::NeoPixel => ("None", "A string of WS2812B LEDs, set by its TPO_NeoPixel object."),
                IoMode::Serial { .. } => ("None", "Telegrams of a TPO_Serial object. RX is the pin after TX."),
            };
            row(m.label(), addr, text)
        })
        .collect()
}

fn ide_topics() -> Vec<Topic> {
    let g = Group::Ide;
    vec![
        Topic::new(CONTENTS, "Contents", g)
            .text("Select something and press F1 to come straight to its topic: a contact, coil or box in ladder, a word in structured text, or a technology object."),
        Topic::new("GETTING STARTED", "First steps", g)
            .text("From a new project to a running program:")
            .table(
                "Steps",
                vec![
                    row("1", "Project", "Project › New: give it a name and pick the target device."),
                    row("2", "Inputs and outputs", "Device configuration: set a mode for each GPIO you use, and give it a tag."),
                    row("3", "Program", "Open Main [OB1] in the project tree and write the program, or add blocks and call them from Main."),
                    row("4", "Try it", "F5 starts the simulator: operate the inputs and watch the outputs and the power flow."),
                    row("5", "Download", "Device: connect to the Raspberry Pi or Pico, Download, Run."),
                ],
            )
            .note("Project › New from example opens a small finished program to look at.")
            .note("Project › Open Recent Project lists the last 10 projects you opened or saved.")
            .see(&[IO, BLOCKS, LADDER, SIMULATOR, DEVICE]),
        Topic::new("PROJECT TREE", "Project tree", g)
            .text("Everything in the project: device, blocks, technology objects, tags, data types, watch tables and trends. Click an item to open it; right-click for rename, delete and more.")
            .note("An item with an error is shown in red.")
            .note("The arrow beside the tree folds it away. The panels on the right have one too, and keep running while folded.")
            .see(&[BLOCKS, TPOS, TAGS, UDTS, WATCH, TREND]),
        Topic::new(LADDER, "Ladder editor", g)
            .text("A block in ladder is a list of networks, worked through from top to bottom. In each, power flows from the left rail through the contacts to the coils and boxes.")
            .note("Click an element, or the wire at the end of the rung, to select where the next one goes. Then insert it from the bar above.")
            .note("Double-click an operand, or press Enter or F2, to edit it. Suggestions come up while you type; Tab takes the first one, a click any of them.")
            .note("Suggestions go on after every `.` and `[`, through structures, DBs, block instances and arrays: `\"Plant\".line[2].motor.speed`. After picking a structure, pick or type what comes next, or press Enter to use all of it.")
            .note("Double-click inside the box of an FC or FB call to open that block.")
            .note("Inserting a timer or counter creates its instance. Call boxes follow changes to the called block's interface.")
            .note("With monitoring on, powered wires are green and operands show their values.")
            .note("F1 on a selected element opens its topic.")
            .lad(vec![
                LadElem::Parallel(vec![vec![no("\"Start\"")], vec![no("\"Motor\"")]]),
                contact_of(ContactKind::Nc, "\"Fault\""),
                coil_of(CoilKind::Normal, "\"Motor\""),
            ])
            .see(&["CONTACT NO", "COIL", BRANCH, "TON", COMPARE, "MOVE", TPOS, SHORTCUT_KEYS]),
        Topic::new(ST_EDITOR, "Structured text editor", g)
            .text("The buttons above the code insert frames for the usual statements at the cursor; Variables inserts a variable of the block.")
            .note("Lines with an error have a red number; point at it for the message. The inspector lists all of them.")
            .note("With monitoring on, the values of the variables on each line are shown beside it.")
            .note("Double-click the name in a call to open its FC or FB: `\"Scale\"(…)`. On an instance, `\"Pump_DB\"(…)` or `#pump(…)`, its FB opens.")
            .note("F1 on a word opens its topic: a keyword, function, type, variable or block.")
            .see(&[ST, "IF", OPERATORS, CONVERSIONS, "TON"]),
        Topic::new(TAGS, "PLC tags", g)
            .text("Names for inputs, outputs and memory. A tag has an elementary type that fits the size of its address: Bool for %I0.0, Int or Word for %MW10, Real or DInt for %MD10.")
            .note("Tags of a pin are easiest made in Device configuration, and follow the pin when addresses shift.")
            .note("The table warns when two tags overlap. Below it are the system tags with their values.")
            .see(&[ADDRESSES, SYSTEM, IO]),
        Topic::new(IO, "Device configuration", g)
            .text("Pick the board, then a mode for each GPIO you use. Addresses are assigned by themselves, and each pin can have a tag.")
            .table("Modes", io_modes())
            .note(format!("At most {MAX_FAST} encoders and steppers, and {MAX_LED_STRINGS} NeoPixel strings (one on a Raspberry Pi)."))
            .note("The pins are 3.3 V. Modes that a pin can't do are greyed out.")
            .see(&[ADDRESSES, TPOS, "NORM_X", PROFINET]),
        Topic::new(PROFINET, "Profinet IO", g)
            .text("Makes the Raspberry Pi the IO controller of up to 32 Profinet devices. Install a device's GSDML file, add the device from the catalog, give it its name of station and IP address, and plug its modules into the slots.")
            .note("Inputs and outputs get addresses from %IB4 and %QB4 on, which you can change; Create tags makes a tag for each item.")
            .note("Inputs read 0 while a device is not connected. In STOP the devices get zero outputs marked invalid (runtimes after v0.10.0), so a drive faults and stops. In RUN, stop a PROFIdrive drive by clearing ON with control word bit 10 still set: an all-zero control word makes it keep its last command.")
            .note("Raspberry Pi only, on its Ethernet port, with a runtime v0.9.0 or newer; the state of each device is shown from v0.9.1 on. The simulator does not run Profinet.")
            .note("The other way round, the PLC as a device of another controller: `TPO_Profinet`.")
            .see(&["COM_READ", "COM_WRITE", "TPO_PROFINET", ADDRESSES]),
        Topic::new(SETTINGS, "Project properties", g)
            .text("The project's name, author and comment, the target device, and the time zone for the date and time system tags.")
            .note("Changing the device can leave pins that the new board doesn't have; the inspector lists them.")
            .see(&[SYSTEM, "SET_CLOCK", IO]),
        Topic::new(WATCH, "Watch tables", g)
            .text("A list of operands with their live values, from the simulator or the device: `\"Motor\"`, `%MW10`, `\"Data\".motors[2].speed`.")
            .note("Type a value and write it, for one row, or for several with \"Modify all ticked\". A value that the program also writes is overwritten in the next cycle.")
            .see(&[TREND, SIMULATOR, DEVICE]),
        Topic::new(TREND, "Trends", g)
            .text(format!("A chart of up to {TREND_TAGS} tags, recorded in every PLC cycle, on the device too."))
            .note("Record continuously, or wait for a trigger: an edge of a Bool, or a value rising above or falling below a limit. Part of the recording can lie before the trigger.")
            .note("Point at the chart to read the values at that moment.")
            .see(&[WATCH, SIMULATOR]),
        Topic::new(SIMULATOR, "Simulator", g)
            .text("F5 compiles the program and runs it inside the IDE, in real time. The panel on the right has the inputs to operate and shows the outputs.")
            .note("After a change, Download loads the new program; the inputs keep their state.")
            .note("A fault (division by zero, an array index outside its limits, a cycle that takes too long) stops the PLC and leads to the network or line.")
            .note("Encoders, steppers, NeoPixels, serial ports, web, OPC UA and Modbus servers and the EtherNet/IP adapter are simulated too; Profinet is not. Modbus and EtherNet/IP clients really connect, from this computer.")
            .see(&[WATCH, TREND, DEVICE]),
        Topic::new(DEVICE, "Device panel", g)
            .text("Connects to the PLC: a Raspberry Pi over the network (port 7878), a Pico over USB. Then Download loads the program and Run starts it.")
            .note("The device keeps the program, and after a power cut comes back in RUN or STOP as it was.")
            .note("A Raspberry Pi (runtime v0.15 or newer) also keeps the project itself. Upload from Pi opens it on any computer: first connect from a project for a Raspberry Pi, with its address.")
            .note("Anyone who can reach the Pi over the network can read that project. Passwords (OPC UA, Wi-Fi) and the web page's PinCode are therefore left out and must be typed again after an upload, but not one written in the program's code or in a comment.")
            .note("When the device runs this project's program, the editors, watch tables and trends show its values.")
            .note("Update runtime… installs a newer firmware or runtime (from v0.4.0 on; for an older Pico, hold BOOTSEL while plugging it in).")
            .note("On Linux, your user must be in the `dialout` group for a Pico.")
            .see(&[SIMULATOR, IO]),
        Topic::new(LIBRARIES, "Libraries", g)
            .text("A library (`.pilib` file) holds blocks and data types to use in several projects. Libraries in the toolbar opens the panel.")
            .note("Right-click a block or data type in the project tree › Add to library. The types and blocks it needs come along; global DBs and tags don't.")
            .note("Add copies an item into the project. If something of that name is already there with other content, you are asked first.")
            .see(&[BLOCKS, UDTS]),
        Topic::new(TPOS, "Technology objects (TPO)", g)
            .text("Ready-made function blocks for machine functions. Each object is a DB with its configuration; call it from ladder or structured text.")
            .table("Objects", TpoType::ALL.map(|t| row(t.fb_name(), "", format!("{}.", t.label()))).into())
            .note("Add one in the project tree, or insert its box from the Technology menu of the ladder editor.")
            .note("Its page shows the pins with live values, the configuration, and the channels it can use.")
            .see(&TpoType::ALL.map(|t| t.fb_name())),
        Topic::new(SHORTCUT_KEYS, "Keyboard shortcuts", g)
            .text("On a Mac, use Cmd in place of Ctrl.")
            .table("Keys", SHORTCUTS.iter().map(|(k, what)| row(*k, "", *what)).collect())
            .see(&[LADDER]),
    ]
}

// ---- Blocks of the project -----------------------------------------------------------------

/// The topic on an FC or FB of the project: its comment and interface.
pub fn user_block(p: &Project, b: &Block) -> Option<Topic> {
    let ty = b.block_type();
    if !matches!(ty, BlockType::Fc | BlockType::Fb) {
        return None;
    }
    let iface = &b.code()?.interface;
    let mut t = Topic::new(&block_id(&b.name), &b.title(), Group::Project);
    let comment = b.comment.trim();
    if comment.is_empty() {
        t = t.text("This block has no comment yet. Write one under Properties at the top of the block, and it is shown here.");
    } else {
        t.text.extend(comment.lines().filter(|l| !l.trim().is_empty()).map(|l| l.replace('`', "'")));
    }
    for s in [Section::Input, Section::Output, Section::InOut] {
        let rows = iface
            .section(s)
            .iter()
            .map(|v| {
                let mut text = v.comment.replace('`', "'");
                let initial = v.initial.trim();
                if !initial.is_empty() && s == Section::Input && v.data_type.parse::<DataType>().map_or(true, |t| t.default_value() != initial) {
                    let gap = if text.is_empty() { "" } else { " " };
                    text.push_str(&format!("{gap}Default: {initial}."));
                }
                row(&v.name, &v.data_type, text)
            })
            .collect();
        t = t.table(s.label(), rows);
    }
    let rt = iface.return_type.trim();
    let returns = ty == BlockType::Fc && !rt.is_empty() && !rt.eq_ignore_ascii_case("void");
    if returns {
        t = t.table("Return value", vec![row("Ret_Val", rt, "")]);
    }
    if t.tables.is_empty() {
        t = t.text("It has no parameters.");
    }

    // The instance: an existing DB, or the name one would get.
    let instance = if ty == BlockType::Fb {
        let existing = p.blocks.iter().find(|d| matches!(&d.kind, BlockKind::Db(DataBlock::Instance { fb, .. }) if fb.eq_ignore_ascii_case(&b.name)));
        t = t.note(match existing {
            Some(_) => "It is an FB: each use needs an instance, a DB or a Static variable of another FB.".to_string(),
            None => "It is an FB: each use needs an instance, a DB or a Static variable of another FB. There is no instance DB yet; calling it from ladder creates one.".to_string(),
        });
        format!("\"{}\"", existing.map_or(format!("{}_DB", b.name), |d| d.name.clone()))
    } else {
        String::new()
    };

    let args: Vec<String> = iface
        .input
        .iter()
        .chain(&iface.in_out)
        .map(|v| format!("{} := ", v.name))
        .chain(iface.output.iter().map(|v| format!("{} => ", v.name)))
        .collect();
    let target = if ty == BlockType::Fb { instance.clone() } else { format!("\"{}\"", b.name) };
    let sep = if args.len() > 3 { ",\n    " } else { ", " };
    t = t.st(&format!("{}{target}({});", if returns { "#result := " } else { "" }, args.join(sep)));

    let pins = p
        .call_pins(&b.name)
        .into_iter()
        .map(|pin| {
            let ty = if returns && pin.name == "Ret_Val" { rt.to_string() } else { iface.find(&pin.name).map_or(String::new(), |(_, v)| v.data_type.clone()) };
            (pin.name, pin.dir, ty)
        })
        .collect();
    t.lad = Some(typed_box(BoxKind::Call(b.name.clone()), instance, pins));
    Some(t.see(&[BLOCKS]).done())
}
