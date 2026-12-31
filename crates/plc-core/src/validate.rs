//! Consistency checks over a whole project, run by the IDE's "Compile" command.
//!
//! This is not the compiler: it checks names, types, addresses and references, so the
//! editors can show problems early. ST statements are only lexed, not parsed, here.

use crate::address::{Address, Width};
use crate::io::{assign_addresses, IoMode};
use crate::ladder::{BoxKind, LadElem, Network, PinDir};
use crate::project::*;
use crate::st_lexer::{self, Reference, TokenKind};
use crate::types::{is_identifier, DataType, Elementary};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Location {
    Project,
    Block(Id),
    Udt(Id),
    Tags,
    Io,
    Profinet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub location: Location,
    /// Where inside the location, e.g. "Network 2" or "line 4".
    pub detail: String,
    pub message: String,
}

/// Standard function blocks that may be declared as multi-instances.
/// Most tags on a web server's page (as the runtimes accept).
pub const MAX_WEB_TAGS: usize = 64;
/// Most tags one OPC UA server shows.
pub const MAX_OPCUA_TAGS: usize = 1000;
/// Most Modbus client objects in a program, and jobs in one.
pub const MAX_MODBUS_CLIENTS: usize = 8;
pub const MAX_MODBUS_JOBS: usize = 32;
/// Most EtherNet/IP client objects in a program, and jobs in one.
pub const MAX_LOGIX_CLIENTS: usize = 8;
pub const MAX_LOGIX_JOBS: usize = 32;
/// Most Modbus RTU objects (serial ports) in a program.
pub const MAX_RTU_PORTS: usize = 8;
/// Most CSV file objects in a program.
pub const MAX_CSV_OBJECTS: usize = 16;

pub const STANDARD_FBS: &[&str] = &["TON", "TOF", "TP", "CTU", "CTD", "CTUD", "R_TRIG", "F_TRIG", "TPO_RFG", "TPO_RCServo", "TPO_Stepper", "TPO_EncDial", "TPO_EncPos", "TPO_NeoPixel", "TPO_Serial", "TPO_WebServer", "TPO_OPCUA", "TPO_ModbusServer", "TPO_ModbusClient", "TPO_LogixClient", "TPO_CSV", "TPO_ModbusRTUMaster", "TPO_ModbusRTUSlave", "TPO_EtherNetIP", "TPO_Profinet"];

/// Where the type HW_IO can be used.
pub const HW_IO_PLACE: &str = "HW_IO can only be the type of an Input of an FC or FB";

struct Checker<'a> {
    p: &'a Project,
    out: Vec<Diagnostic>,
}

/// Checks one ladder operand of a block with interface `iface`. Returns why it is
/// invalid, or `None` if it resolves. `writable` operands (coils, outputs) cannot be literals.
pub fn check_operand(p: &Project, iface: &Interface, operand: &str, writable: bool) -> Option<String> {
    Checker { p, out: Vec::new() }.operand(iface, operand, writable)
}

pub fn check(p: &Project) -> Vec<Diagnostic> {
    let mut c = Checker { p, out: Vec::new() };
    c.project();
    c.tags();
    c.io();
    c.profinet();
    for u in &p.udts {
        c.udt(u);
    }
    for b in &p.blocks {
        c.block(b);
    }
    c.out.sort_by_key(|d| d.severity);
    c.out
}

impl<'a> Checker<'a> {
    fn push(&mut self, severity: Severity, location: Location, detail: impl Into<String>, message: impl Into<String>) {
        self.out.push(Diagnostic { severity, location, detail: detail.into(), message: message.into() });
    }

    fn err(&mut self, location: Location, detail: impl Into<String>, message: impl Into<String>) {
        self.push(Severity::Error, location, detail, message);
    }

    fn warn(&mut self, location: Location, detail: impl Into<String>, message: impl Into<String>) {
        self.push(Severity::Warning, location, detail, message);
    }

    fn project(&mut self) {
        let p = self.p;
        // Names are shared by blocks and UDTs (both are referenced as "Name").
        let mut names: HashMap<String, usize> = HashMap::new();
        for n in p.blocks.iter().map(|b| &b.name).chain(p.udts.iter().map(|u| &u.name)) {
            *names.entry(n.to_ascii_lowercase()).or_default() += 1;
        }
        let mut numbers: HashSet<(BlockType, u16)> = HashSet::new();
        for b in &p.blocks {
            let loc = Location::Block(b.id);
            if !is_identifier(&b.name) {
                self.err(loc.clone(), "", format!("'{}' is not a valid block name", b.name));
            } else if names[&b.name.to_ascii_lowercase()] > 1 {
                self.err(loc.clone(), "", format!("name '{}' is used more than once", b.name));
            }
            if b.number == 0 {
                self.err(loc.clone(), "", "block number must be at least 1");
            }
            if !numbers.insert((b.block_type(), b.number)) {
                self.err(loc.clone(), "", format!("{}{} is used more than once", b.block_type().prefix(), b.number));
            }
        }
        for u in &p.udts {
            if !is_identifier(&u.name) {
                self.err(Location::Udt(u.id), "", format!("'{}' is not a valid type name", u.name));
            } else if names[&u.name.to_ascii_lowercase()] > 1 {
                self.err(Location::Udt(u.id), "", format!("name '{}' is used more than once", u.name));
            }
        }
        let cycle_obs = p.blocks.iter().filter(|b| matches!(b.kind, BlockKind::Ob { event: ObEvent::ProgramCycle, .. })).count();
        if cycle_obs == 0 {
            self.err(Location::Project, "", "the program needs a program-cycle OB (Main)");
        }
        let n = p.cyclic_interrupt_count();
        if n > MAX_CYCLIC_INTERRUPTS {
            self.err(Location::Project, "", format!("{n} cyclic interrupt OBs; at most {MAX_CYCLIC_INTERRUPTS} are supported"));
        }
    }

    fn tags(&mut self) {
        let p = self.p;
        let mut seen: HashSet<String> = HashSet::new();
        let mut addrs: Vec<(Address, &str)> = Vec::new();
        for t in &p.tags {
            let detail = format!("tag '{}'", t.name);
            if !is_identifier(&t.name) {
                self.err(Location::Tags, &detail, format!("'{}' is not a valid tag name", t.name));
            }
            if !seen.insert(t.name.to_ascii_lowercase()) {
                self.err(Location::Tags, &detail, "tag name is used more than once");
            }
            if p.block_by_name(&t.name).is_some() {
                self.err(Location::Tags, &detail, "a block has the same name");
            }
            if crate::system::system_tag(&t.name).is_some() {
                self.err(Location::Tags, &detail, "this name is reserved for a system tag");
            }
            let ty = match t.data_type.parse::<DataType>() {
                Ok(DataType::Elementary(Elementary::HwIo)) => {
                    self.err(Location::Tags, &detail, HW_IO_PLACE);
                    None
                }
                Ok(DataType::Elementary(e)) => Some(e),
                Ok(_) => {
                    self.err(Location::Tags, &detail, "PLC tags must have an elementary type");
                    None
                }
                Err(e) => {
                    self.err(Location::Tags, &detail, e.to_string());
                    None
                }
            };
            match t.address.parse::<Address>() {
                Ok(a) => {
                    if let Some(ty) = ty {
                        let fits = match a.width {
                            Width::Bit(_) => ty == Elementary::Bool,
                            w => w.bits() == ty.bits() && ty != Elementary::Bool,
                        };
                        if !fits {
                            self.err(Location::Tags, &detail, format!("type {} does not match address {a}", ty.name()));
                        }
                    }
                    if let Some((_, other)) = addrs.iter().find(|(b, _)| b.overlaps(&a)) {
                        self.warn(Location::Tags, &detail, format!("address {a} overlaps tag '{other}'"));
                    }
                    addrs.push((a, &t.name));
                }
                Err(e) => self.err(Location::Tags, &detail, e.to_string()),
            }
        }
    }

    /// The settings and page of a TPO_WebServer.
    fn web_object(&mut self, b: &Block, loc: &Location, page: Option<&crate::project::WebPage>) {
        let dev = self.p.device;
        if !dev.has_network() {
            self.err(loc.clone(), "", format!("the {} has no network; a web server needs a Pico W, Pico 2 W or a Raspberry Pi", dev.label()));
        }
        if self.p.web_servers().len() > 1 {
            self.err(loc.clone(), "", "a program can have only one web server");
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        match int("Port") {
            Some(v) if !(1..=65535).contains(&v) => self.err(loc.clone(), "Port", "must be 1 to 65535"),
            None => self.err(loc.clone(), "Port", "must be 1 to 65535"),
            Some(v) if dev.family() == crate::io::Family::RaspberryPi && v as u16 == self.p.connection.port => {
                self.err(loc.clone(), "Port", format!("port {v} is the one the IDE connects to"))
            }
            _ => {}
        }
        match int("PinCode") {
            Some(v) if (0..=99_999_999).contains(&v) => {}
            _ => self.err(loc.clone(), "PinCode", "must be 0 (no PIN) or a PIN of up to 8 digits"),
        }
        let empty = crate::project::WebPage::default();
        let page = page.unwrap_or(&empty);
        if page.tags.is_empty() {
            self.warn(loc.clone(), "", "the page shows no tags yet; add them on the object's page");
        }
        if page.tags.len() > MAX_WEB_TAGS {
            self.err(loc.clone(), "", format!("{} tags; a page shows at most {MAX_WEB_TAGS}", page.tags.len()));
        }
        let mut names = HashSet::new();
        for (i, t) in page.tags.iter().enumerate() {
            let detail = format!("tag {}", i + 1);
            if t.operand.trim().is_empty() {
                self.err(loc.clone(), &detail, "no operand");
            } else if !names.insert(t.shown_name().to_ascii_lowercase()) {
                self.err(loc.clone(), &detail, format!("the page already has a tag called {}", t.shown_name()));
            }
        }
        if dev.has_wifi_chip() {
            if page.ssid.trim().is_empty() {
                self.err(loc.clone(), "Wi-Fi", "set the name (SSID) of the Wi-Fi network to join");
            }
            if !page.password.is_empty() && !(8..=63).contains(&page.password.len()) {
                self.err(loc.clone(), "Wi-Fi", "a WPA2 password has 8 to 63 characters (leave it empty for an open network)");
            }
            if let Some(Err(e)) = page.fixed_ip.as_ref().map(|f| f.parse()) {
                self.err(loc.clone(), "Fixed IP", e);
            }
        }
    }

    /// The settings and tags of a TPO_OPCUA.
    fn opcua_object(&mut self, b: &Block, loc: &Location, cfg: Option<&crate::project::OpcUaSettings>) {
        let dev = self.p.device;
        if dev.family() != crate::io::Family::RaspberryPi {
            self.err(loc.clone(), "", format!("the {} cannot run an OPC UA server; it needs a Raspberry Pi", dev.label()));
        }
        if self.p.opcua_servers().len() > 1 {
            self.err(loc.clone(), "", "a program can have only one OPC UA server");
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        let port = int("Port");
        match port {
            Some(v) if !(1..=65535).contains(&v) => self.err(loc.clone(), "Port", "must be 1 to 65535"),
            None => self.err(loc.clone(), "Port", "must be 1 to 65535"),
            Some(v) if v as u16 == self.p.connection.port => self.err(loc.clone(), "Port", format!("port {v} is the one the IDE connects to")),
            _ => {}
        }
        if let (Some(v), Some(w)) = (port, self.p.web_servers().first().and_then(|w| Project::start_value(w, "Port")).and_then(|v| v.parse::<i64>().ok()))
            && v == w
        {
            self.err(loc.clone(), "Port", format!("port {v} is the web server's"));
        }
        if !matches!(int("Security"), Some(0 | 1)) {
            self.err(loc.clone(), "Security", "must be 0 (None or encrypted) or 1 (encrypted only)");
        }
        let empty = crate::project::OpcUaSettings::default();
        let cfg = cfg.unwrap_or(&empty);
        if cfg.tags.is_empty() {
            self.warn(loc.clone(), "", "the server shows no tags yet; add them on the object's page");
        }
        if cfg.tags.len() > MAX_OPCUA_TAGS {
            self.err(loc.clone(), "", format!("{} tags; an OPC UA server shows at most {MAX_OPCUA_TAGS}", cfg.tags.len()));
        }
        let mut names = HashSet::new();
        for (i, t) in cfg.tags.iter().enumerate() {
            let detail = format!("tag {}", i + 1);
            let name = t.shown_name();
            if t.operand.trim().is_empty() {
                self.err(loc.clone(), &detail, "no operand");
            } else if name.contains('/') {
                self.err(loc.clone(), &detail, format!("the name {name} contains '/'"));
            } else if !names.insert(name.to_ascii_lowercase()) {
                self.err(loc.clone(), &detail, format!("the server already has a tag called {name}"));
            }
        }
        let user = cfg.user.trim();
        if user.is_empty() && !cfg.password.is_empty() {
            self.err(loc.clone(), "Login", "a password is set but no user name");
        }
        if !user.is_empty() && cfg.password.is_empty() {
            self.err(loc.clone(), "Login", "set a password for the user, or clear the user name for anonymous access");
        }
        if user.is_empty() && int("Security") == Some(0) {
            self.warn(loc.clone(), "Login", "anyone on the network can read and write the tags: set a user and password, or use it on a network you trust");
        }
    }

    /// The device a Modbus object needs, and its WordOrder.
    fn modbus_common(&mut self, b: &Block, loc: &Location, what: &str) {
        let dev = self.p.device;
        if dev.family() != crate::io::Family::RaspberryPi {
            self.err(loc.clone(), "", format!("the {} cannot run a Modbus {what}; it needs a Raspberry Pi", dev.label()));
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        if !matches!(int("WordOrder"), Some(0 | 1)) {
            self.err(loc.clone(), "WordOrder", "must be 0 (high word first) or 1 (low word first)");
        }
    }

    /// The settings of a TPO_ModbusServer.
    fn modbus_server_object(&mut self, b: &Block, loc: &Location) {
        self.modbus_common(b, loc, "TCP server");
        if self.p.modbus_servers().len() > 1 {
            self.err(loc.clone(), "", "a program can have only one Modbus server");
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        let port = int("Port");
        match port {
            Some(v) if !(1..=65535).contains(&v) => self.err(loc.clone(), "Port", "must be 1 to 65535"),
            None => self.err(loc.clone(), "Port", "must be 1 to 65535"),
            Some(v) if v as u16 == self.p.connection.port => self.err(loc.clone(), "Port", format!("port {v} is the one the IDE connects to")),
            _ => {}
        }
        let others = [("web server", self.p.web_servers()), ("OPC UA server", self.p.opcua_servers())];
        for (what, blocks) in others {
            let theirs = blocks.first().and_then(|w| Project::start_value(w, "Port")).and_then(|v| v.parse::<i64>().ok());
            if let (Some(v), Some(w)) = (port, theirs)
                && v == w
            {
                self.err(loc.clone(), "Port", format!("port {v} is the {what}'s"));
            }
        }
        self.hold_db(b, loc);
    }

    /// The HoldDB of a Modbus server or slave.
    fn hold_db(&mut self, b: &Block, loc: &Location) {
        match Project::start_value(b, "HoldDB").and_then(|v| v.parse::<i64>().ok()) {
            None => self.err(loc.clone(), "HoldDB", "must be a DB number, or 0 for %MW"),
            Some(0) => {}
            Some(n) => {
                if !self.p.db_by_number(n).is_some_and(|d| matches!(&d.kind, BlockKind::Db(db) if db.is_global())) {
                    self.err(loc.clone(), "HoldDB", format!("DB{n} is not a global DB"));
                }
            }
        }
    }

    /// The settings and jobs of a TPO_ModbusClient.
    fn modbus_client_object(&mut self, b: &Block, loc: &Location, cfg: Option<&crate::project::ModbusClientSettings>) {
        self.modbus_common(b, loc, "TCP client");
        let clients = self.p.modbus_clients();
        if clients.len() > MAX_MODBUS_CLIENTS && clients.iter().position(|c| c.id == b.id) == Some(MAX_MODBUS_CLIENTS) {
            self.err(loc.clone(), "", format!("a program can have at most {MAX_MODBUS_CLIENTS} Modbus clients"));
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        type Rule = (&'static str, fn(i64) -> bool, &'static str);
        let checks: [Rule; 4] = [
            ("Port", |v| (1..=65535).contains(&v), "must be 1 to 65535"),
            ("UnitId", |v| (0..=255).contains(&v), "must be 0 to 255"),
            ("Interval", |v| (0..=3_600_000).contains(&v), "must be 0 (on Req) to 3600000 ms"),
            ("Timeout", |v| (10..=60_000).contains(&v), "must be 10 to 60000 ms"),
        ];
        for (name, ok, msg) in checks {
            if !int(name).is_some_and(ok) {
                self.err(loc.clone(), name, msg);
            }
        }
        let empty = crate::project::ModbusClientSettings::default();
        let cfg = cfg.unwrap_or(&empty);
        let host = cfg.host.trim();
        if host.is_empty() {
            self.err(loc.clone(), "Server", "set the server's IP address or host name on the object's page");
        } else if host.contains(|c: char| c.is_whitespace() || c == '/' || c == ':') {
            self.err(loc.clone(), "Server", format!("\"{host}\" is not an IP address or host name (set the port in Port)"));
        }
        self.modbus_jobs(loc, cfg);
    }

    /// The jobs of a Modbus client or RTU master. The compiler checks their operands.
    fn modbus_jobs(&mut self, loc: &Location, cfg: &crate::project::ModbusClientSettings) {
        if cfg.jobs.is_empty() {
            self.warn(loc.clone(), "", "no jobs yet; add them on the object's page");
        }
        if cfg.jobs.len() > MAX_MODBUS_JOBS {
            self.err(loc.clone(), "", format!("{} jobs; a client runs at most {MAX_MODBUS_JOBS}", cfg.jobs.len()));
        }
        for (i, j) in cfg.jobs.iter().enumerate() {
            let detail = format!("job {}", i + 1);
            let max = j.function.max_count();
            if j.operand.trim().is_empty() {
                self.err(loc.clone(), &detail, "no operand");
            }
            if j.count == 0 || j.count > max {
                self.err(loc.clone(), &detail, format!("count must be 1 to {max} for {}", j.function.label()));
            } else if j.address as u32 + j.count as u32 > 0x1_0000 {
                self.err(loc.clone(), &detail, "goes past address 65535");
            }
        }
    }

    /// The file of a TPO_CSV. Its records are checked by the compiler, which knows their type.
    fn csv_object(&mut self, b: &Block, loc: &Location, cfg: Option<&crate::project::CsvSettings>) {
        use crate::csv::{parse_name, NamePart};
        let dev = self.p.device;
        if dev.family() != crate::io::Family::RaspberryPi {
            self.err(loc.clone(), "", format!("the {} cannot keep CSV files; it needs a Raspberry Pi", dev.label()));
        }
        let all = self.p.csv_objects();
        if all.len() > MAX_CSV_OBJECTS && all.iter().position(|c| c.id == b.id) == Some(MAX_CSV_OBJECTS) {
            self.err(loc.clone(), "", format!("a program can have at most {MAX_CSV_OBJECTS} CSV objects"));
        }
        let empty = crate::project::CsvSettings::default();
        let cfg = cfg.unwrap_or(&empty);
        match parse_name(&cfg.file) {
            Err(e) => self.err(loc.clone(), "File name", e),
            Ok(parts) => {
                if parts.contains(&NamePart::Name) && cfg.name_operand.trim().is_empty() {
                    self.err(loc.clone(), "File name", "set where the text for {name} comes from: an Array of Char in a DB");
                }
            }
        }
        if cfg.operand.trim().is_empty() {
            self.err(loc.clone(), "Records", "set the records on the object's page: a DB, or a member of one");
        }
        if cfg.decimal_comma && cfg.separator == crate::project::CsvSeparator::Comma {
            self.err(loc.clone(), "Decimal comma", "the separator can't be a comma too; use a semicolon or a tab");
        }
    }

    /// The settings of a TPO_ModbusRTUMaster or TPO_ModbusRTUSlave.
    fn rtu_object(&mut self, b: &Block, loc: &Location, cfg: Option<&crate::project::ModbusClientSettings>, master: bool) {
        self.modbus_common(b, loc, if master { "RTU master" } else { "RTU slave" });
        let all: Vec<&Block> = [self.p.rtu_masters(), self.p.rtu_slaves()].concat();
        if all.len() > MAX_RTU_PORTS && all.iter().position(|c| c.id == b.id) == Some(MAX_RTU_PORTS) {
            self.err(loc.clone(), "", format!("a program can have at most {MAX_RTU_PORTS} Modbus RTU objects"));
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        type Rule = (&'static str, fn(i64) -> bool, &'static str);
        let line: [Rule; 3] = [
            ("Baud", |v| (300..=921_600).contains(&v), "must be 300 to 921600"),
            ("Parity", |v| (0..=2).contains(&v), "must be 0 (none), 1 (odd) or 2 (even)"),
            ("StopBits", |v| v == 1 || v == 2, "must be 1 or 2"),
        ];
        let master_rules: [Rule; 2] = [
            ("Interval", |v| (0..=3_600_000).contains(&v), "must be 0 (on Req) to 3600000 ms"),
            ("Timeout", |v| (10..=60_000).contains(&v), "must be 10 to 60000 ms"),
        ];
        let slave_rules: [Rule; 1] = [("UnitId", |v| (1..=247).contains(&v), "must be 1 to 247")];
        for &(name, ok, msg) in line.iter().chain(if master { &master_rules[..] } else { &slave_rules[..] }) {
            if !int(name).is_some_and(ok) {
                self.err(loc.clone(), name, msg);
            }
        }
        let empty = crate::project::ModbusClientSettings::default();
        let cfg = cfg.unwrap_or(&empty);
        let port = cfg.port.trim();
        if let Some(e) = crate::project::serial_port_problem(port) {
            self.err(loc.clone(), "Serial port", e);
        } else {
            let port_of = |b: &Block| match &b.kind {
                BlockKind::Db(db) => db.modbus().map(|m| m.port.trim().to_string()),
                _ => None,
            };
            if let Some(other) = all.iter().find(|o| o.id != b.id && port_of(o).as_deref() == Some(port)) {
                self.err(loc.clone(), "Serial port", format!("\"{}\" uses {port} too; an object needs a port of its own (one master serves the whole line)", other.name));
            }
            // The Pi's own UART, whatever it is called.
            let uart = matches!(port, "/dev/serial0" | "/dev/ttyAMA0" | "/dev/ttyS0" | "/dev/ttyAMA10");
            if uart && self.p.io.iter().any(|c| matches!(c.mode, IoMode::Serial { .. })) {
                self.err(loc.clone(), "Serial port", format!("{port} is on GPIO14 and GPIO15, which the device configuration gives to a TPO_Serial"));
            }
        }
        if master {
            self.modbus_jobs(loc, cfg);
            for (i, j) in cfg.jobs.iter().enumerate() {
                let detail = format!("job {}", i + 1);
                if j.unit > 247 {
                    self.err(loc.clone(), &detail, "the slave must be 1 to 247, or 0 to write to all of them");
                } else if j.unit == 0 && !j.function.writes() {
                    self.err(loc.clone(), &detail, "slave 0 means all of them, which can only be written: nobody answers a read");
                }
            }
        } else {
            self.hold_db(b, loc);
        }
    }

    /// The settings of a TPO_EtherNetIP.
    fn enip_object(&mut self, b: &Block, loc: &Location) {
        let dev = self.p.device;
        if dev.family() != crate::io::Family::RaspberryPi {
            self.err(loc.clone(), "", format!("the {} cannot be an EtherNet/IP adapter; it needs a Raspberry Pi", dev.label()));
        }
        if self.p.enip_adapters().len() > 1 {
            self.err(loc.clone(), "", "a program can have only one EtherNet/IP adapter");
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        let (send, recv) = (int("SendDB"), int("RecvDB"));
        for (name, n) in [("SendDB", send), ("RecvDB", recv)] {
            match n {
                None => self.err(loc.clone(), name, "must be a DB number, or 0 for none"),
                Some(0) => {}
                Some(n) if self.p.db_by_number(n).is_some_and(|d| matches!(&d.kind, BlockKind::Db(db) if db.is_global())) => {}
                Some(n) => self.err(loc.clone(), name, format!("DB{n} is not a global DB")),
            }
        }
        if send == Some(0) && recv == Some(0) {
            self.warn(loc.clone(), "", "neither SendDB nor RecvDB is set: no data goes anywhere");
        }
        if send == recv && send != Some(0) {
            self.err(loc.clone(), "RecvDB", "must be another DB than SendDB");
        }
        let (send, recv) = (int("SendInst"), int("RecvInst"));
        for (name, n) in [("SendInst", send), ("RecvInst", recv)] {
            // 192 to 199: what modules use for connections without outputs.
            if !n.is_some_and(|n| (1..=i16::MAX as i64).contains(&n) && !(192..=199).contains(&n)) {
                self.err(loc.clone(), name, "must be 1 to 32767, but not 192 to 199");
            }
        }
        if send == recv {
            self.err(loc.clone(), "RecvInst", "must differ from SendInst");
        }
        if !matches!(int("OnLoss"), Some(0 | 1)) {
            self.err(loc.clone(), "OnLoss", "must be 0 (set to zero) or 1 (keep last)");
        }
        if !int("VendorID").is_some_and(|v| (0..=65535).contains(&v)) {
            self.err(loc.clone(), "VendorID", "must be 0 to 65535");
        }
        // The ports are fixed by the protocol.
        for (what, blocks) in [("web server", self.p.web_servers()), ("OPC UA server", self.p.opcua_servers()), ("Modbus server", self.p.modbus_servers())] {
            if blocks.first().and_then(|w| Project::start_value(w, "Port")).is_some_and(|v| v.trim() == "44818") {
                self.err(loc.clone(), "", format!("the {what} uses port 44818, which EtherNet/IP needs"));
            }
        }
        if self.p.connection.port == 44818 {
            self.err(loc.clone(), "", "port 44818, which EtherNet/IP needs, is the one the IDE connects to");
        }
    }

    /// The settings of a TPO_Profinet. Without its numbers it compiles, but doesn't run.
    fn pn_device_object(&mut self, b: &Block, loc: &Location, cfg: Option<&crate::project::PnDeviceSettings>) {
        let dev = self.p.device;
        if dev.family() != crate::io::Family::RaspberryPi {
            self.err(loc.clone(), "", format!("the {} cannot be a PROFINET device; it needs a Raspberry Pi", dev.label()));
        }
        if self.p.pn_device_objects().len() > 1 {
            self.err(loc.clone(), "", "a program can have only one PROFINET device");
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        let (send, recv) = (int("SendDB"), int("RecvDB"));
        for (name, n) in [("SendDB", send), ("RecvDB", recv)] {
            match n {
                None => self.err(loc.clone(), name, "must be a DB number, or 0 for none"),
                Some(0) => {}
                Some(n) if self.p.db_by_number(n).is_some_and(|d| matches!(&d.kind, BlockKind::Db(db) if db.is_global())) => {}
                Some(n) => self.err(loc.clone(), name, format!("DB{n} is not a global DB")),
            }
        }
        if send == Some(0) && recv == Some(0) {
            self.warn(loc.clone(), "", "neither SendDB nor RecvDB is set: no data goes anywhere");
        }
        if send == recv && send != Some(0) {
            self.err(loc.clone(), "RecvDB", "must be another DB than SendDB");
        }
        if !matches!(int("OnLoss"), Some(0 | 1)) {
            self.err(loc.clone(), "OnLoss", "must be 0 (set to zero) or 1 (keep last)");
        }
        let default = crate::project::PnDeviceSettings::default();
        let cfg = cfg.unwrap_or(&default);
        if !cfg.has_ids() {
            self.warn(loc.clone(), "Vendor ID", "the device does not run until its vendor ID and device ID are set on its page: use your own, from PROFIBUS & PROFINET International");
        }
        if cfg.interface.trim().is_empty() {
            self.err(loc.clone(), "Interface", "no network interface is set");
        }
        if let Err(e) = crate::profinet::check_station_name(&cfg.station_name) {
            self.err(loc.clone(), "Name of station", e);
        }
        if self.p.profinet.as_ref().is_some_and(|p| p.devices.iter().any(|d| d.station_name == cfg.station_name)) {
            self.err(loc.clone(), "Name of station", format!("'{}' is one of the devices this PLC controls", cfg.station_name));
        }
        let n = cfg.product.trim().len();
        if n == 0 || n > crate::project::PnDeviceSettings::MAX_PRODUCT || !cfg.product.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
            self.err(loc.clone(), "Product", format!("must be 1 to {} letters, digits and signs", crate::project::PnDeviceSettings::MAX_PRODUCT));
        }
    }

    /// The settings and jobs of a TPO_LogixClient.
    fn logix_object(&mut self, b: &Block, loc: &Location, cfg: Option<&crate::project::LogixSettings>) {
        use crate::logix::{parse_tag, Segment};
        use crate::project::LogixType;
        let dev = self.p.device;
        if dev.family() != crate::io::Family::RaspberryPi {
            self.err(loc.clone(), "", format!("the {} cannot run an EtherNet/IP client; it needs a Raspberry Pi", dev.label()));
        }
        let clients = self.p.logix_clients();
        if clients.len() > MAX_LOGIX_CLIENTS && clients.iter().position(|c| c.id == b.id) == Some(MAX_LOGIX_CLIENTS) {
            self.err(loc.clone(), "", format!("a program can have at most {MAX_LOGIX_CLIENTS} EtherNet/IP clients"));
        }
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        type Rule = (&'static str, fn(i64) -> bool, &'static str);
        let checks: [Rule; 4] = [
            ("Port", |v| (1..=65535).contains(&v), "must be 1 to 65535"),
            ("Slot", |v| (-1..=16).contains(&v), "must be 0 to 16, or -1 for a device without a rack"),
            ("Interval", |v| (0..=3_600_000).contains(&v), "must be 0 (on Req) to 3600000 ms"),
            ("Timeout", |v| (10..=60_000).contains(&v), "must be 10 to 60000 ms"),
        ];
        for (name, ok, msg) in checks {
            if !int(name).is_some_and(ok) {
                self.err(loc.clone(), name, msg);
            }
        }
        let empty = crate::project::LogixSettings::default();
        let cfg = cfg.unwrap_or(&empty);
        let host = cfg.host.trim();
        if host.is_empty() {
            self.err(loc.clone(), "Controller", "set the controller's IP address or host name on the object's page");
        } else if host.contains(|c: char| c.is_whitespace() || c == '/' || c == ':') {
            self.err(loc.clone(), "Controller", format!("\"{host}\" is not an IP address or host name (set the port in Port)"));
        }
        if cfg.jobs.is_empty() {
            self.warn(loc.clone(), "", "no jobs yet; add them on the object's page");
        }
        if cfg.jobs.len() > MAX_LOGIX_JOBS {
            self.err(loc.clone(), "", format!("{} jobs; a client runs at most {MAX_LOGIX_JOBS}", cfg.jobs.len()));
        }
        for (i, j) in cfg.jobs.iter().enumerate() {
            let detail = format!("job {}", i + 1);
            match parse_tag(&j.tag) {
                Err(e) => self.err(loc.clone(), &detail, e),
                Ok(t) => {
                    let indexes = t.iter().rev().take_while(|s| matches!(s, Segment::Index(_))).count();
                    if j.data_type == LogixType::Bool && indexes > 1 {
                        self.err(loc.clone(), &detail, "a BOOL array has one index");
                    }
                }
            }
            if j.operand.trim().is_empty() {
                self.err(loc.clone(), &detail, "no operand");
            }
            let max = j.data_type.max_count();
            if j.count == 0 || j.count > max {
                self.err(loc.clone(), &detail, format!("count must be 1 to {max} for {}", j.data_type.label()));
            }
        }
    }

    /// The settings of a TPO_Serial.
    fn serial_object(&mut self, b: &Block, loc: &Location) {
        let int = |name: &str| Project::start_value(b, name).and_then(|v| v.parse::<i64>().ok());
        let pin = int("Pin").unwrap_or(-1);
        let channel = u8::try_from(pin).ok().and_then(|g| self.p.io.iter().find(|c| c.gpio == g));
        if pin < 0 {
            self.warn(loc.clone(), "Pin", "not connected to a serial port; pick one on the object's page");
        } else if !channel.is_some_and(|c| matches!(c.mode, IoMode::Serial { .. })) {
            self.warn(loc.clone(), "Pin", format!("GPIO{pin} is not set to a serial port in the device configuration"));
        }
        type Rule = (&'static str, fn(i64) -> bool, &'static str);
        let checks: [Rule; 5] = [
            ("Baud", |v| (300..=921_600).contains(&v), "must be 300 to 921600"),
            ("DataBits", |v| v == 7 || v == 8, "must be 7 or 8"),
            ("StopBits", |v| v == 1 || v == 2, "must be 1 or 2"),
            ("Words", |v| (1..=crate::io::MAX_SERIAL_WORDS).contains(&v), "must be 1 to 50"),
            ("Parity", |v| (0..=2).contains(&v), "must be 0 (none), 1 (odd) or 2 (even)"),
        ];
        for (name, ok, msg) in checks {
            match int(name) {
                Some(v) if ok(v) => {}
                _ => self.err(loc.clone(), name, msg),
            }
        }
        let (send, recv) = (int("SendDB").unwrap_or(0), int("RecvDB").unwrap_or(0));
        for (name, n) in [("SendDB", send), ("RecvDB", recv)] {
            if n == 0 {
                continue;
            }
            match self.p.db_by_number(n).map(|d| &d.kind) {
                None => self.err(loc.clone(), name, format!("there is no DB{n}")),
                Some(BlockKind::Db(db)) if db.is_global() => {}
                Some(_) => self.err(loc.clone(), name, format!("DB{n} is an instance DB; use a global DB")),
            }
        }
        if send == 0 && recv == 0 {
            self.warn(loc.clone(), "", "neither SendDB nor RecvDB is set: no data goes anywhere");
        }
    }

    fn profinet(&mut self) {
        let p = self.p;
        let Some(pn) = &p.profinet else { return };
        if pn.devices.is_empty() {
            return;
        }
        if p.device.family() != crate::io::Family::RaspberryPi {
            self.err(Location::Profinet, "Profinet", format!("Profinet IO needs a Raspberry Pi; this project is for a {}", p.device.label()));
            return;
        }
        for (detail, message) in pn.check(&p.io) {
            self.err(Location::Profinet, detail, message);
        }
    }

    fn io(&mut self) {
        let p = self.p;
        let mut seen = HashSet::new();
        for ch in &p.io {
            let detail = format!("GPIO{}", ch.gpio);
            match p.device.pin(ch.gpio) {
                None => self.err(Location::Io, &detail, format!("not available on {}", p.device.label())),
                Some(pin) if !ch.mode.supported_by(&pin) => {
                    self.err(Location::Io, &detail, format!("{} is not supported on this pin", ch.mode.label()))
                }
                _ => {}
            }
            if !seen.insert(ch.gpio) {
                self.err(Location::Io, &detail, "GPIO configured more than once");
            }
        }
        // The second pin of encoders and steppers, and a serial port's RX.
        let mut fast = 0;
        let mut uarts = HashSet::new();
        for ch in &p.io {
            let Some((g, what)) = ch.mode.second_pin() else { continue };
            let detail = format!("GPIO{}", ch.gpio);
            if let IoMode::Serial { rx } = ch.mode {
                let Some((uart, want)) = p.device.pin(ch.gpio).and_then(|pin| pin.uart) else { continue };
                if rx != want {
                    self.err(Location::Io, &detail, format!("the RX pin of this serial port is GPIO{want}"));
                } else if !seen.insert(rx) {
                    self.err(Location::Io, &detail, format!("RX pin GPIO{rx} is also used by another channel"));
                }
                if !uarts.insert(uart) {
                    self.err(Location::Io, &detail, format!("UART{uart} is already used by another serial port"));
                }
                continue;
            }
            fast += 1;
            let digital = if matches!(ch.mode, IoMode::Encoder { .. }) {
                IoMode::DigitalIn { pull: crate::io::Pull::Up, inverted: false }
            } else {
                IoMode::DigitalOut
            };
            match p.device.pin(g) {
                _ if g == ch.gpio => self.err(Location::Io, &detail, format!("{what} needs a pin of its own")),
                None => self.err(Location::Io, &detail, format!("{what} pin GPIO{g} is not available on {}", p.device.label())),
                Some(pin) if !digital.supported_by(&pin) => self.err(Location::Io, &detail, format!("GPIO{g} can't be the {what} pin")),
                _ => {
                    if !seen.insert(g) {
                        self.err(Location::Io, &detail, format!("{what} pin GPIO{g} is also used by another channel"));
                    }
                }
            }
        }
        let strings: Vec<u8> = p.io.iter().filter(|c| c.mode == IoMode::NeoPixel).map(|c| c.gpio).collect();
        for g in &strings {
            match p.neopixels_on(*g).len() {
                0 => self.err(Location::Io, format!("GPIO{g}"), format!("no TPO_NeoPixel has Pin = {g}: add a NeoPixel technology object and pick this pin")),
                1 => {}
                n => self.err(Location::Io, format!("GPIO{g}"), format!("{n} TPO_NeoPixel objects have Pin = {g}; one string can have only one")),
            }
        }
        for ch in p.io.iter().filter(|c| matches!(c.mode, IoMode::Serial { .. })) {
            let g = ch.gpio;
            match p.serials_on(g).len() {
                0 => self.err(Location::Io, format!("GPIO{g}"), format!("no TPO_Serial has Pin = {g}: add a serial technology object and pick this port")),
                1 => {}
                n => self.err(Location::Io, format!("GPIO{g}"), format!("{n} TPO_Serial objects have Pin = {g}; a port can have only one")),
            }
        }
        if strings.len() > crate::io::MAX_LED_STRINGS {
            self.err(Location::Io, "", format!("{} NeoPixel strings; at most {} are supported", strings.len(), crate::io::MAX_LED_STRINGS));
        }
        if fast > crate::io::MAX_FAST {
            self.err(Location::Io, "", format!("{fast} encoders and steppers; at most {} are supported", crate::io::MAX_FAST));
        }
        // On the Pico, two GPIOs share each PWM slice (GPIO 2n and 2n+1, wrapping at 16),
        // and a slice has one frequency.
        if p.device.family() == crate::io::Family::Pico {
            let freq = |m: &IoMode| match m {
                IoMode::PwmOut { freq_hz } => Some(*freq_hz),
                IoMode::ServoOut => Some(50),
                _ => None,
            };
            let pwm: Vec<(u8, u32)> = p.io.iter().filter_map(|c| freq(&c.mode).map(|f| (c.gpio, f))).collect();
            for (i, (ga, fa)) in pwm.iter().enumerate() {
                for (gb, fb) in &pwm[i + 1..] {
                    if (ga / 2) % 8 == (gb / 2) % 8 && fa != fb {
                        let (lo, hi) = if ga < gb { (ga, gb) } else { (gb, ga) };
                        self.err(
                            Location::Io,
                            format!("GPIO{hi}"),
                            format!(
                                "shares PWM slice {} with GPIO{lo} but runs at a different frequency ({fb} Hz vs {fa} Hz; servo outputs run at 50 Hz). Use a pin of another slice.",
                                (ga / 2) % 8
                            ),
                        );
                    }
                }
            }
        }
        let mut expected = p.io.clone();
        assign_addresses(&mut expected);
        for ch in &p.io {
            if let Some(e) = expected.iter().find(|e| e.gpio == ch.gpio)
                && e.address != ch.address {
                    self.warn(Location::Io, format!("GPIO{}", ch.gpio), "address is out of date; reopen the I/O configuration");
                }
        }
    }

    fn udt(&mut self, u: &Udt) {
        let loc = Location::Udt(u.id);
        if u.members.is_empty() {
            self.warn(loc.clone(), "", "the type has no members");
        }
        self.var_list(&loc, "", &u.members, false);
        if self.udt_contains(&u.name, &u.name, &mut HashSet::new()) {
            self.err(loc, "", format!("'{}' contains itself", u.name));
        }
    }

    /// True if UDT `name` (directly or through other UDTs) has a member of type `target`.
    fn udt_contains(&self, name: &str, target: &str, visited: &mut HashSet<String>) -> bool {
        if !visited.insert(name.to_ascii_lowercase()) {
            return false;
        }
        let Some(u) = self.p.udt_by_name(name) else { return false };
        u.members.iter().filter_map(|m| m.parsed_type().ok()).any(|t| {
            let mut inner = &t;
            while let DataType::Array { elem, .. } = inner {
                inner = elem;
            }
            match inner {
                DataType::Named(n) => n.eq_ignore_ascii_case(target) || self.udt_contains(n, target, visited),
                _ => false,
            }
        })
    }

    /// Checks names and types of a list of declarations. `fb_ok` allows FB instances.
    fn var_list(&mut self, loc: &Location, section: &str, vars: &[VarDecl], fb_ok: bool) {
        let mut seen = HashSet::new();
        for v in vars {
            let detail = if section.is_empty() { format!("'{}'", v.name) } else { format!("{section} '{}'", v.name) };
            if !is_identifier(&v.name) {
                self.err(loc.clone(), &detail, format!("'{}' is not a valid name", v.name));
            }
            if !seen.insert(v.name.to_ascii_lowercase()) {
                self.err(loc.clone(), &detail, "name is declared more than once");
            }
            match v.parsed_type() {
                Err(e) => self.err(loc.clone(), &detail, e.to_string()),
                Ok(DataType::Elementary(Elementary::HwIo)) if section == Section::Input.label() => {
                    if !v.initial.trim().is_empty() {
                        self.err(loc.clone(), &detail, "an HW_IO input can't have a default value: each call gives it an address");
                    }
                }
                Ok(t) => self.named_type(loc, &detail, &t, fb_ok),
            }
        }
    }

    fn named_type(&mut self, loc: &Location, detail: &str, t: &DataType, fb_ok: bool) {
        let mut inner = t;
        while let DataType::Array { elem, .. } = inner {
            inner = elem;
        }
        if *inner == DataType::Elementary(Elementary::HwIo) {
            self.err(loc.clone(), detail, HW_IO_PLACE);
        }
        let DataType::Named(n) = inner else { return };
        let is_fb = STANDARD_FBS.iter().any(|s| s.eq_ignore_ascii_case(n))
            || matches!(self.p.block_by_name(n).map(|b| b.block_type()), Some(BlockType::Fb));
        if self.p.udt_by_name(n).is_some() || (is_fb && fb_ok) {
            // A UDT, or an FB multi-instance where one is allowed. A CSV object's file is set on
            // the page of its DB; so is the port of a Modbus RTU object. The
            // network side of an EtherNet/IP adapter or a PROFINET device looks for its DB.
            if let Some(t) = ["TPO_CSV", "TPO_ModbusRTUMaster", "TPO_ModbusRTUSlave", "TPO_EtherNetIP", "TPO_Profinet"].iter().find(|t| n.eq_ignore_ascii_case(t)) {
                self.err(loc.clone(), detail, format!("a {t} needs a DB of its own: add it under Technology objects"));
            }
        } else if is_fb {
            self.err(loc.clone(), detail, format!("FB instance \"{n}\" is only allowed in the Static section of an FB"));
        } else {
            self.err(loc.clone(), detail, format!("unknown type \"{n}\""));
        }
    }

    fn block(&mut self, b: &Block) {
        let loc = Location::Block(b.id);
        let ty = b.block_type();
        match &b.kind {
            BlockKind::Db(DataBlock::Global { vars }) => self.var_list(&loc, "", vars, false),
            BlockKind::Db(DataBlock::OfType { udt, start, .. }) => match self.p.udt_by_name(udt) {
                None => self.err(loc.clone(), "", format!("DB of data type \"{udt}\", which does not exist")),
                Some(u) => {
                    for sv in start {
                        if !u.members.iter().any(|m| m.name.eq_ignore_ascii_case(&sv.name)) {
                            self.warn(loc.clone(), "", format!("start value for '{}', which \"{udt}\" no longer has, is not used", sv.name));
                        }
                    }
                }
            },
            BlockKind::Db(DataBlock::Instance { fb, start, web, opcua, modbus, logix, csv, pndev }) => {
                let standard = STANDARD_FBS.iter().any(|s| s.eq_ignore_ascii_case(fb));
                if !standard && !matches!(self.p.block_by_name(fb).map(|f| f.block_type()), Some(BlockType::Fb)) {
                    self.err(loc.clone(), "", format!("instance DB of \"{fb}\", which is not an FB"));
                }
                // Start values must name a variable of the instance.
                let tpo = crate::tpo::TpoType::from_fb(fb);
                let iface = self.p.block_by_name(fb).and_then(|f| f.code()).map(|c| &c.interface);
                for sv in start {
                    let known = match (tpo, iface) {
                        (Some(t), _) => t.param(&sv.name).is_some(),
                        (None, Some(i)) => i.find(&sv.name).is_some(),
                        _ => true,
                    };
                    if !known {
                        self.err(loc.clone(), "", format!("start value for '{}', which \"{fb}\" does not have", sv.name));
                    } else if sv.value.trim().is_empty() {
                        self.err(loc.clone(), "", format!("start value for '{}' is empty", sv.name));
                    }
                }
                if let Some(pin) = Project::neopixel_pin(b) {
                    let channel = u8::try_from(pin).ok().and_then(|g| self.p.io.iter().find(|c| c.gpio == g));
                    if pin < 0 {
                        self.warn(loc.clone(), "Pin", "not connected to a NeoPixel channel; pick one on the object's page");
                    } else if !channel.is_some_and(|c| c.mode == crate::io::IoMode::NeoPixel) {
                        self.warn(loc.clone(), "Pin", format!("GPIO{pin} is not set to NeoPixel LEDs in the device configuration"));
                    }
                }
                if tpo == Some(crate::tpo::TpoType::Serial) {
                    self.serial_object(b, &loc);
                }
                if tpo == Some(crate::tpo::TpoType::WebServer) {
                    self.web_object(b, &loc, web.as_ref());
                } else if web.is_some() {
                    self.err(loc.clone(), "", "only a web server has a page");
                }
                if tpo == Some(crate::tpo::TpoType::OpcUa) {
                    self.opcua_object(b, &loc, opcua.as_ref());
                } else if opcua.is_some() {
                    self.err(loc.clone(), "", "only an OPC UA server has OPC UA tags");
                }
                if tpo == Some(crate::tpo::TpoType::ModbusServer) {
                    self.modbus_server_object(b, &loc);
                }
                if tpo == Some(crate::tpo::TpoType::ModbusClient) {
                    self.modbus_client_object(b, &loc, modbus.as_deref());
                } else if matches!(tpo, Some(crate::tpo::TpoType::RtuMaster | crate::tpo::TpoType::RtuSlave)) {
                    self.rtu_object(b, &loc, modbus.as_deref(), tpo == Some(crate::tpo::TpoType::RtuMaster));
                } else if modbus.is_some() {
                    self.err(loc.clone(), "", "only a Modbus client or RTU object has Modbus settings");
                }
                if tpo == Some(crate::tpo::TpoType::EtherNetIp) {
                    self.enip_object(b, &loc);
                }
                if tpo == Some(crate::tpo::TpoType::Profinet) {
                    self.pn_device_object(b, &loc, pndev.as_deref());
                } else if pndev.is_some() {
                    self.err(loc.clone(), "", "only a TPO_Profinet has PROFINET device settings");
                }
                if tpo == Some(crate::tpo::TpoType::LogixClient) {
                    self.logix_object(b, &loc, logix.as_ref());
                } else if logix.is_some() {
                    self.err(loc.clone(), "", "only an EtherNet/IP client has AB tags");
                }
                if tpo == Some(crate::tpo::TpoType::Csv) {
                    self.csv_object(b, &loc, csv.as_deref());
                } else if csv.is_some() {
                    self.err(loc.clone(), "", "only a CSV object has a file");
                }
            }
            BlockKind::Ob { event, code } => {
                if let ObEvent::CyclicInterrupt { interval_ms, phase_ms } = event {
                    if *interval_ms == 0 {
                        self.err(loc.clone(), "", "cyclic interrupt interval must be at least 1 ms");
                    } else if phase_ms >= interval_ms {
                        self.err(loc.clone(), "", "phase offset must be shorter than the interval");
                    }
                }
                self.code(b, ty, code);
            }
            BlockKind::Fc { code } | BlockKind::Fb { code } => self.code(b, ty, code),
        }
    }

    fn code(&mut self, b: &Block, ty: BlockType, code: &CodeBlock) {
        let loc = Location::Block(b.id);
        for s in Section::ALL {
            let vars = code.interface.section(s);
            if !s.allowed_in(ty) && !vars.is_empty() {
                self.err(loc.clone(), s.label(), format!("{} blocks have no {} section", ty.prefix(), s.label()));
            }
            self.var_list(&loc, s.label(), vars, ty == BlockType::Fb && s == Section::Static);
        }
        // Names must be unique across sections too.
        let mut seen = HashSet::new();
        for (_, v) in code.interface.all() {
            if !seen.insert(v.name.to_ascii_lowercase()) && !v.name.is_empty() {
                // Reported once per extra occurrence; same-section duplicates were already reported.
                let dup_in_same = Section::ALL.iter().any(|s| {
                    code.interface.section(*s).iter().filter(|x| x.name.eq_ignore_ascii_case(&v.name)).count() > 1
                });
                if !dup_in_same {
                    self.err(loc.clone(), format!("'{}'", v.name), "name is declared in more than one section");
                }
            }
        }
        if ty == BlockType::Fc {
            let rt = code.interface.return_type.trim();
            if !rt.is_empty() && !rt.eq_ignore_ascii_case("void")
                && let Err(e) = rt.parse::<DataType>() {
                    self.err(loc.clone(), "Return", e.to_string());
                }
        }
        match &code.body {
            Body::St(src) => self.st(b, &code.interface, src),
            Body::Lad(networks) => {
                if networks.is_empty() {
                    self.warn(loc.clone(), "", "the block has no networks");
                }
                for (i, n) in networks.iter().enumerate() {
                    self.network(b, &code.interface, i + 1, n);
                }
            }
        }
    }

    fn st(&mut self, b: &Block, iface: &Interface, src: &str) {
        let loc = Location::Block(b.id);
        for t in st_lexer::lex(src) {
            if t.kind == TokenKind::Error {
                let (l, c) = st_lexer::line_col(src, t.start);
                let what = match src.as_bytes()[t.start] {
                    b'(' | b'{' => "unterminated comment",
                    b'\'' => "unterminated string",
                    b'"' => "unterminated name",
                    _ => "unexpected character",
                };
                self.err(loc.clone(), format!("line {l}, col {c}"), what);
            }
        }
        for (off, r) in st_lexer::references(src) {
            let (l, c) = st_lexer::line_col(src, off);
            if let Some(msg) = self.reference(iface, &r) {
                self.err(loc.clone(), format!("line {l}, col {c}"), msg);
            }
        }
    }

    /// Checks one reference; returns an error message if it does not resolve.
    fn reference(&self, iface: &Interface, r: &Reference) -> Option<String> {
        match r {
            Reference::Local(n) => iface.find(n).is_none().then(|| format!("#{n} is not declared in the block interface")),
            Reference::Global(n) => {
                let known = self.p.tag(n).is_some() || self.p.block_by_name(n).is_some() || crate::system::system_tag(n).is_some();
                (!known).then(|| format!("\"{n}\" is not a PLC tag or block"))
            }
        }
    }

    /// Checks a ladder operand. `writable` operands cannot be literals.
    fn operand(&self, iface: &Interface, op: &str, writable: bool) -> Option<String> {
        let op = op.trim();
        if op.is_empty() {
            return Some("operand is missing".into());
        }
        // The base name ends at the first member access or index.
        let base_end = |s: &str| s.find(['.', '[']).unwrap_or(s.len());
        if let Some(rest) = op.strip_prefix('#') {
            return self.reference(iface, &Reference::Local(rest[..base_end(rest)].to_string()));
        }
        if let Some(rest) = op.strip_prefix('"') {
            let Some(close) = rest.find('"') else { return Some(format!("{op}: missing closing quote")) };
            if writable && crate::system::system_tag(&rest[..close]).is_some() {
                return Some(format!("{op} is a system tag and can only be read"));
            }
            return self.reference(iface, &Reference::Global(rest[..close].to_string()));
        }
        if op.starts_with('%') {
            return op.parse::<Address>().err().map(|e| e.to_string());
        }
        let toks: Vec<_> = st_lexer::lex(op).into_iter().filter(|t| t.kind != TokenKind::Whitespace).collect();
        let literal = matches!(toks.first().map(|t| t.kind), Some(TokenKind::Number | TokenKind::TimeLiteral | TokenKind::StringLiteral))
            || op.eq_ignore_ascii_case("TRUE")
            || op.eq_ignore_ascii_case("FALSE")
            || (op.starts_with('-') && op[1..].trim_start().starts_with(|c: char| c.is_ascii_digit()));
        if literal {
            return writable.then(|| format!("cannot write to the constant {op}"));
        }
        // A bare name, as TIA accepts while typing: resolve it as local first, then global.
        let name = &op[..base_end(op)];
        if iface.find(name).is_none() && crate::system::system_tag(name).is_some() {
            return writable.then(|| format!("{op} is a system tag and can only be read"));
        }
        if iface.find(name).is_some() || self.p.tag(name).is_some() || self.p.block_by_name(name).is_some() {
            None
        } else {
            Some(format!("'{op}' is not a declared variable, PLC tag or address"))
        }
    }

    fn network(&mut self, b: &Block, iface: &Interface, num: usize, n: &Network) {
        let loc = Location::Block(b.id);
        let detail = format!("Network {num}");
        if n.elements.is_empty() {
            return;
        }
        let mut has_output = false;
        let mut problems: Vec<String> = Vec::new();
        n.walk(&mut |_, e| match e {
            LadElem::Contact { kind, operand, edge_mem } => {
                if let Some(m) = self.operand(iface, operand, false) {
                    problems.push(format!("contact: {m}"));
                }
                if matches!(kind, crate::ladder::ContactKind::Pos | crate::ladder::ContactKind::Neg)
                    && let Some(m) = self.operand(iface, edge_mem, true) {
                        problems.push(format!("edge memory bit: {m}"));
                    }
            }
            LadElem::Coil { operand, .. } => {
                has_output = true;
                if let Some(m) = self.operand(iface, operand, true) {
                    problems.push(format!("coil: {m}"));
                }
            }
            LadElem::Box(fb) => {
                has_output = true;
                let title = fb.kind.title();
                if let BoxKind::Call(callee) = &fb.kind {
                    match self.p.block_by_name(callee).map(|c| c.block_type()) {
                        Some(BlockType::Fc) => {}
                        Some(BlockType::Fb) => {
                            if fb.instance.trim().is_empty() {
                                problems.push(format!("{title}: FB call needs an instance DB"));
                            }
                        }
                        _ => problems.push(format!("{title}: no FC or FB with that name")),
                    }
                }
                if fb.kind.needs_instance() && fb.instance.trim().is_empty() {
                    problems.push(format!("{title}: needs an instance (a DB or a #static variable)"));
                }
                if !fb.instance.trim().is_empty()
                    && let Some(m) = self.operand(iface, &fb.instance, true) {
                        problems.push(format!("{title} instance: {m}"));
                    }
                for pin in &fb.pins {
                    if pin.operand.trim().is_empty() {
                        if !fb.pin_optional(pin) {
                            let what = if pin.dir == PinDir::In { "input" } else { "output" };
                            problems.push(format!("{title}.{}: {what} is not connected", pin.name));
                        }
                        continue;
                    }
                    if let Some(m) = self.operand(iface, &pin.operand, pin.dir == PinDir::Out) {
                        problems.push(format!("{title}.{}: {m}", pin.name));
                    }
                }
            }
            LadElem::Parallel(_) => {}
        });
        for m in problems {
            self.err(loc.clone(), &detail, m);
        }
        if !has_output {
            self.warn(loc, detail, "network has no coil or box, so it does nothing");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::example_project;
    use crate::io::Device;
    use crate::ladder::{CoilKind, ContactKind};

    fn errors(p: &Project) -> Vec<String> {
        check(p).into_iter().filter(|d| d.severity == Severity::Error).map(|d| format!("{} {}", d.detail, d.message)).collect()
    }

    #[test]
    fn example_project_is_clean() {
        let p = example_project();
        let diags = check(&p);
        assert!(diags.is_empty(), "{diags:#?}");
    }

    #[test]
    fn unknown_operands_are_reported() {
        let mut p = Project::new("T", Device::Pico);
        let BlockKind::Ob { code, .. } = &mut p.blocks[0].kind else { panic!() };
        code.body = Body::Lad(vec![Network {
            elements: vec![LadElem::contact(ContactKind::No, "\"Nope\""), LadElem::coil(CoilKind::Normal, "TRUE")],
            ..Default::default()
        }]);
        let e = errors(&p);
        assert!(e.iter().any(|m| m.contains("\"Nope\" is not a PLC tag")), "{e:?}");
        assert!(e.iter().any(|m| m.contains("cannot write to the constant TRUE")), "{e:?}");
    }

    #[test]
    fn tag_type_must_match_address() {
        let mut p = Project::new("T", Device::Pico);
        p.tags.push(Tag { name: "A".into(), data_type: "Int".into(), address: "%I0.0".into(), ..Default::default() });
        p.tags.push(Tag { name: "B".into(), data_type: "Bool".into(), address: "%MW0".into(), ..Default::default() });
        p.tags.push(Tag { name: "C".into(), data_type: "Int".into(), address: "%MW0".into(), ..Default::default() });
        let e = errors(&p);
        assert_eq!(e.len(), 2, "{e:?}");
    }

    #[test]
    fn duplicate_names_and_too_many_interrupts() {
        let mut p = Project::new("T", Device::Pico);
        for i in 0..4 {
            p.add_block(
                &format!("Cyc{i}"),
                30 + i,
                BlockKind::Ob {
                    event: ObEvent::CyclicInterrupt { interval_ms: 100, phase_ms: 0 },
                    code: CodeBlock { interface: Interface::default(), body: Body::St(String::new()) },
                },
            );
        }
        p.add_udt("Main");
        let e = errors(&p);
        assert!(e.iter().any(|m| m.contains("at most 3")), "{e:?}");
        assert!(e.iter().any(|m| m.contains("used more than once")), "{e:?}");
    }

    #[test]
    fn recursive_udt() {
        let mut p = Project::new("T", Device::Pico);
        let a = p.add_udt("A");
        let b = p.add_udt("B");
        p.udt_mut(a).unwrap().members.push(VarDecl::new("x", "\"B\""));
        p.udt_mut(b).unwrap().members.push(VarDecl::new("y", "Array[0..1] of A"));
        let e = errors(&p);
        assert!(e.iter().any(|m| m.contains("contains itself")), "{e:?}");
    }

    #[test]
    fn st_errors_have_line_numbers() {
        let mut p = Project::new("T", Device::Pico);
        let BlockKind::Ob { code, .. } = &mut p.blocks[0].kind else { panic!() };
        code.body = Body::St("#x := 1;\n\"Missing\" := 'open".into());
        let e = errors(&p);
        assert!(e.iter().any(|m| m == "line 1, col 1 #x is not declared in the block interface"), "{e:?}");
        assert!(e.iter().any(|m| m == "line 2, col 14 unterminated string"), "{e:?}");
    }

    #[test]
    fn fb_instances_only_in_fb_static() {
        let mut p = Project::new("T", Device::Pico);
        let BlockKind::Ob { code, .. } = &mut p.blocks[0].kind else { panic!() };
        code.interface.temp.push(VarDecl::new("t", "TON"));
        let e = errors(&p);
        assert!(e.iter().any(|m| m.contains("only allowed in the Static section")), "{e:?}");
    }
}
