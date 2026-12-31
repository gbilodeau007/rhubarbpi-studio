//! The project model: everything the IDE edits and saves.

use crate::io::{Device, IoChannel};
use crate::ladder::Network;
use crate::types::DataType;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FORMAT_VERSION: u32 = 1;
pub const PROJECT_EXTENSION: &str = "piproj";
/// The most cyclic-interrupt OBs a program may contain.
pub const MAX_CYCLIC_INTERRUPTS: usize = 3;

pub type Id = u32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub format_version: u32,
    pub name: String,
    #[serde(default)]
    pub comment: String,
    pub device: Device,
    #[serde(default)]
    pub io: Vec<IoChannel>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    #[serde(default)]
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub udts: Vec<Udt>,
    /// Next free id for blocks and UDTs. Ids stay stable across renames.
    pub next_id: Id,
    /// How the IDE reaches the device.
    #[serde(default)]
    pub connection: Connection,
    /// Named watch tables (VAT): values to monitor and modify.
    #[serde(default)]
    pub watch_tables: Vec<WatchTable>,
    /// Named trends of up to four tags.
    #[serde(default)]
    pub trends: Vec<Trend>,
    /// The time zone of the date and time system tags (_TOD, _Date…).
    #[serde(default, skip_serializing_if = "ClockSettings::is_default")]
    pub clock: ClockSettings,
    /// Profinet IO devices the Pi connects as an IO controller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profinet: Option<crate::profinet::ProfinetConfig>,
}

/// The device's time zone: the date and time system tags show local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClockSettings {
    /// Standard (winter) time minus UTC, in minutes: -300 for New York, 60 for Paris.
    #[serde(default)]
    pub utc_offset_min: i32,
    #[serde(default)]
    pub dst: DstRule,
}

impl ClockSettings {
    pub fn is_default(&self) -> bool {
        *self == ClockSettings::default()
    }
}

/// When summer (daylight saving) time applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DstRule {
    #[default]
    None,
    /// Last Sunday of March to last Sunday of October (EU, UK).
    Europe,
    /// Second Sunday of March to first Sunday of November (USA, Canada).
    NorthAmerica,
}

impl DstRule {
    pub const ALL: [DstRule; 3] = [DstRule::None, DstRule::Europe, DstRule::NorthAmerica];

    pub fn label(self) -> &'static str {
        match self {
            DstRule::None => "No summer time",
            DstRule::Europe => "Europe (last Sun. Mar → last Sun. Oct)",
            DstRule::NorthAmerica => "North America (2nd Sun. Mar → 1st Sun. Nov)",
        }
    }
}

/// A watch table: operands to monitor online, with values to write.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchTable {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub rows: Vec<WatchRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct WatchRow {
    /// A tag, address or DB member: `"Motor"`, `%MW10`, `"Data".level_pct`.
    pub operand: String,
    /// Value to write with "Modify".
    #[serde(default)]
    pub modify: String,
    /// Include this row in "Modify all".
    #[serde(default)]
    pub modify_enabled: bool,
    #[serde(default)]
    pub comment: String,
}

/// Most tags one trend shows.
pub const TREND_TAGS: usize = 4;

/// A trend: up to four tags recorded every PLC cycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trend {
    pub id: Id,
    pub name: String,
    /// Operands, like watch table rows; at most [`TREND_TAGS`].
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub trigger: TrendTrigger,
    /// Time shown (continuous) or recorded (triggered), in ms.
    #[serde(default = "default_span")]
    pub span_ms: u32,
    /// Share of the recording before the trigger, in percent.
    #[serde(default = "default_pre")]
    pub pre_trigger_pct: u8,
}

fn default_span() -> u32 {
    10_000
}

fn default_pre() -> u8 {
    20
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub enum TrendTrigger {
    /// Record all the time; the chart scrolls.
    #[default]
    Continuous,
    /// Wait for a condition on a tag, then record once.
    OnTag { operand: String, condition: TriggerCondition, value: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TriggerCondition {
    /// The value becomes TRUE (or non-zero).
    #[default]
    Rising,
    /// The value becomes FALSE (or zero).
    Falling,
    /// The value rises above the trigger value.
    Above,
    /// The value falls below the trigger value.
    Below,
}

impl TriggerCondition {
    pub const ALL: [TriggerCondition; 4] = [TriggerCondition::Rising, TriggerCondition::Falling, TriggerCondition::Above, TriggerCondition::Below];

    pub fn label(self) -> &'static str {
        match self {
            TriggerCondition::Rising => "rising edge (becomes TRUE)",
            TriggerCondition::Falling => "falling edge (becomes FALSE)",
            TriggerCondition::Above => "rises above",
            TriggerCondition::Below => "falls below",
        }
    }

    pub fn needs_value(self) -> bool {
        matches!(self, TriggerCondition::Above | TriggerCondition::Below)
    }
}

/// How to reach the device: a Raspberry Pi over the network, a Pico over USB.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    /// Host name or IP address of a Raspberry Pi.
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// Serial device of a Pico, e.g. /dev/ttyACM0.
    #[serde(default)]
    pub serial: String,
}

fn default_port() -> u16 {
    7878
}

impl Default for Connection {
    fn default() -> Self {
        Connection { host: String::new(), port: default_port(), serial: String::new() }
    }
}

/// A PLC tag: a global, symbolic name for an I/O or memory address.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Tag {
    pub name: String,
    pub data_type: String,
    pub address: String,
    #[serde(default)]
    pub retain: bool,
    #[serde(default)]
    pub comment: String,
}

/// A PLC data type (UDT): a named structure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Udt {
    pub id: Id,
    pub name: String,
    #[serde(default)]
    pub comment: String,
    pub members: Vec<VarDecl>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub id: Id,
    pub name: String,
    pub number: u16,
    #[serde(default)]
    pub comment: String,
    pub kind: BlockKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BlockKind {
    Ob { event: ObEvent, code: CodeBlock },
    Fc { code: CodeBlock },
    Fb { code: CodeBlock },
    Db(DataBlock),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlockType {
    Ob,
    Fc,
    Fb,
    Db,
}

impl BlockType {
    pub fn prefix(self) -> &'static str {
        match self {
            BlockType::Ob => "OB",
            BlockType::Fc => "FC",
            BlockType::Fb => "FB",
            BlockType::Db => "DB",
        }
    }
}

/// What starts an organization block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ObEvent {
    /// Runs every scan cycle (OB1 "Main").
    ProgramCycle,
    /// Runs once when the PLC goes to RUN.
    Startup,
    /// Runs every `interval_ms`, offset by `phase_ms`.
    CyclicInterrupt { interval_ms: u32, phase_ms: u32 },
}

impl ObEvent {
    pub fn label(&self) -> &'static str {
        match self {
            ObEvent::ProgramCycle => "Program cycle",
            ObEvent::Startup => "Startup",
            ObEvent::CyclicInterrupt { .. } => "Cyclic interrupt",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodeBlock {
    pub interface: Interface,
    pub body: Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Language {
    Lad,
    St,
}

impl Language {
    pub fn label(self) -> &'static str {
        match self {
            Language::Lad => "LAD",
            Language::St => "SCL/ST",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Body {
    Lad(Vec<Network>),
    St(String),
}

impl Body {
    pub fn new(language: Language) -> Self {
        match language {
            Language::Lad => Body::Lad(vec![Network::default()]),
            Language::St => Body::St(String::new()),
        }
    }

    pub fn language(&self) -> Language {
        match self {
            Body::Lad(_) => Language::Lad,
            Body::St(_) => Language::St,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Section {
    Input,
    Output,
    InOut,
    Static,
    Temp,
    Constant,
}

impl Section {
    pub const ALL: [Section; 6] =
        [Section::Input, Section::Output, Section::InOut, Section::Static, Section::Temp, Section::Constant];

    pub fn label(self) -> &'static str {
        match self {
            Section::Input => "Input",
            Section::Output => "Output",
            Section::InOut => "InOut",
            Section::Static => "Static",
            Section::Temp => "Temp",
            Section::Constant => "Constant",
        }
    }

    /// Which interface sections a block of this type has (as in TIA Portal).
    pub fn allowed_in(self, block: BlockType) -> bool {
        match block {
            BlockType::Ob => matches!(self, Section::Temp | Section::Constant),
            BlockType::Fc => !matches!(self, Section::Static),
            BlockType::Fb => true,
            BlockType::Db => matches!(self, Section::Static),
        }
    }
}

/// A block interface: variable declarations by section, plus an FC's return type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Interface {
    #[serde(default)]
    pub input: Vec<VarDecl>,
    #[serde(default)]
    pub output: Vec<VarDecl>,
    #[serde(default)]
    pub in_out: Vec<VarDecl>,
    #[serde(default, rename = "static")]
    pub stat: Vec<VarDecl>,
    #[serde(default)]
    pub temp: Vec<VarDecl>,
    #[serde(default)]
    pub constant: Vec<VarDecl>,
    /// FC only: the return type, `Void` or empty for none.
    #[serde(default)]
    pub return_type: String,
}

impl Interface {
    pub fn section(&self, s: Section) -> &Vec<VarDecl> {
        match s {
            Section::Input => &self.input,
            Section::Output => &self.output,
            Section::InOut => &self.in_out,
            Section::Static => &self.stat,
            Section::Temp => &self.temp,
            Section::Constant => &self.constant,
        }
    }

    pub fn section_mut(&mut self, s: Section) -> &mut Vec<VarDecl> {
        match s {
            Section::Input => &mut self.input,
            Section::Output => &mut self.output,
            Section::InOut => &mut self.in_out,
            Section::Static => &mut self.stat,
            Section::Temp => &mut self.temp,
            Section::Constant => &mut self.constant,
        }
    }

    pub fn all(&self) -> impl Iterator<Item = (Section, &VarDecl)> {
        Section::ALL.into_iter().flat_map(move |s| self.section(s).iter().map(move |v| (s, v)))
    }

    pub fn find(&self, name: &str) -> Option<(Section, &VarDecl)> {
        self.all().find(|(_, v)| v.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct VarDecl {
    pub name: String,
    /// Type as written by the user; checked with [`VarDecl::parsed_type`].
    pub data_type: String,
    #[serde(default)]
    pub initial: String,
    #[serde(default)]
    pub retain: bool,
    #[serde(default)]
    pub comment: String,
}

impl VarDecl {
    pub fn new(name: &str, data_type: &str) -> Self {
        VarDecl { name: name.into(), data_type: data_type.into(), ..Default::default() }
    }

    pub fn parsed_type(&self) -> Result<DataType, crate::types::TypeParseError> {
        self.data_type.parse()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(clippy::large_enum_variant)]
pub enum DataBlock {
    /// A global DB with its own variables.
    Global { vars: Vec<VarDecl> },
    /// A global DB made from a PLC data type: its variables are the type's members, and
    /// follow it when it changes. Start values override the type's default values.
    OfType {
        udt: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        start: Vec<StartValue>,
        /// The whole DB keeps its values over a warm restart.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        retain: bool,
    },
    /// The instance data of a function block: its variables are the FB's interface.
    /// Start values override the FB's initial values for this instance; technology
    /// objects keep their configuration in them.
    Instance {
        fb: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        start: Vec<StartValue>,
        /// A TPO_WebServer's page: the tags it shows and the Wi-Fi it joins.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        web: Option<WebPage>,
        /// A TPO_OPCUA's tags and login.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opcua: Option<OpcUaSettings>,
        /// A TPO_ModbusClient's server and jobs, a TPO_ModbusRTUMaster's port and jobs, or a
        /// TPO_ModbusRTUSlave's port.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        modbus: Option<Box<ModbusClientSettings>>,
        /// A TPO_LogixClient's controller and jobs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logix: Option<LogixSettings>,
        /// A TPO_CSV's file and records.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        csv: Option<Box<CsvSettings>>,
        /// A TPO_Profinet's name, network and numbers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pndev: Option<Box<PnDeviceSettings>>,
    },
}

/// How a TPO_Profinet shows up on the network and in its GSD file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PnDeviceSettings {
    /// Network interface of the Pi the controller is on (`eth0`).
    #[serde(default = "pn_interface")]
    pub interface: String,
    /// The name of station the controller finds it by.
    #[serde(default = "pn_station")]
    pub station_name: String,
    /// The numbers PROFIBUS & PROFINET International gives a manufacturer, and that one
    /// gives its device. Nobody else's may be used, so they are empty until the user has
    /// their own; without them the device doesn't run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<u16>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vendor_name: String,
    #[serde(default = "pn_product")]
    pub product: String,
}

fn pn_interface() -> String {
    crate::profinet::DEFAULT_INTERFACE.into()
}

fn pn_station() -> String {
    "rhubarbpi".into()
}

fn pn_product() -> String {
    "RhubarbPi".into()
}

impl Default for PnDeviceSettings {
    fn default() -> Self {
        PnDeviceSettings { interface: pn_interface(), station_name: pn_station(), vendor_id: None, device_id: None, vendor_name: String::new(), product: pn_product() }
    }
}

impl PnDeviceSettings {
    /// Most characters of the product name: the type of station.
    pub const MAX_PRODUCT: usize = 25;

    /// Whether both numbers are set.
    pub fn has_ids(&self) -> bool {
        self.vendor_id.is_some_and(|v| v != 0) && self.device_id.is_some_and(|v| v != 0)
    }
}

/// The file of a TPO_CSV, and the records that are its rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CsvSettings {
    /// The file name, which may have parts the PLC fills in: see [`crate::csv::parse_name`].
    #[serde(default)]
    pub file: String,
    /// The array of characters for `{name}` in the file name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name_operand: String,
    /// The records: a DB, or a member of one. An array is one row per element; the
    /// members of a data type are the columns.
    #[serde(default)]
    pub operand: String,
    #[serde(default)]
    pub separator: CsvSeparator,
    /// 1,5 rather than 1.5.
    #[serde(default)]
    pub decimal_comma: bool,
    /// The first row holds the column names.
    #[serde(default = "yes")]
    pub header: bool,
    /// The first column is the time of the request.
    #[serde(default)]
    pub timestamp: bool,
}

fn yes() -> bool {
    true
}

impl Default for CsvSettings {
    fn default() -> Self {
        CsvSettings {
            file: "log.csv".into(),
            name_operand: String::new(),
            operand: String::new(),
            separator: CsvSeparator::Comma,
            decimal_comma: false,
            header: true,
            timestamp: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CsvSeparator {
    #[default]
    Comma,
    Semicolon,
    Tab,
}

impl CsvSeparator {
    pub const ALL: [CsvSeparator; 3] = [CsvSeparator::Comma, CsvSeparator::Semicolon, CsvSeparator::Tab];

    pub fn label(self) -> &'static str {
        match self {
            CsvSeparator::Comma => "Comma ,",
            CsvSeparator::Semicolon => "Semicolon ;",
            CsvSeparator::Tab => "Tab",
        }
    }

    pub fn byte(self) -> u8 {
        match self {
            CsvSeparator::Comma => b',',
            CsvSeparator::Semicolon => b';',
            CsvSeparator::Tab => b'\t',
        }
    }
}

/// What a TPO_ModbusClient or TPO_ModbusRTUMaster connects to, and what it reads and
/// writes there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ModbusClientSettings {
    /// The server's IPv4 address or host name.
    #[serde(default)]
    pub host: String,
    /// Modbus RTU: the serial port on the Raspberry Pi, `/dev/ttyUSB0`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub port: String,
    #[serde(default)]
    pub jobs: Vec<ModbusJob>,
}

/// Why this can't be the serial port of a Modbus RTU object, if it can't.
pub fn serial_port_problem(port: &str) -> Option<String> {
    let port = port.trim();
    let name = port.strip_prefix("/dev/").unwrap_or("");
    let ok = !name.is_empty() && name.split('/').all(|p| !matches!(p, "" | "." | "..")) && !name.contains(|c: char| c.is_whitespace() || c.is_control());
    match () {
        _ if port.is_empty() => Some("set the serial port on the object's page: /dev/ttyUSB0 for a USB adapter".into()),
        _ if !ok => Some(format!("\"{port}\" is not a serial port of a Raspberry Pi, such as /dev/ttyUSB0")),
        _ => None,
    }
}

fn unit_one() -> u8 {
    1
}

fn is_one(v: &u8) -> bool {
    *v == 1
}

/// One request of a Modbus client, run every round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModbusJob {
    /// Modbus RTU: the slave asked, 1 to 247, or 0 to write to all. Over TCP the object's
    /// UnitId counts.
    #[serde(default = "unit_one", skip_serializing_if = "is_one")]
    pub unit: u8,
    pub function: ModbusFunction,
    /// The first coil or register on the server, counted from 0 (register 40001 is 0).
    #[serde(default)]
    pub address: u16,
    /// Coils or registers.
    pub count: u16,
    /// Where the values come from or go: a tag, address or DB member, as in watch
    /// tables. Bool for coils and discrete inputs; a word or larger for registers.
    #[serde(default)]
    pub operand: String,
}

impl Default for ModbusJob {
    fn default() -> Self {
        ModbusJob { unit: 1, function: ModbusFunction::ReadHoldingRegisters, address: 0, count: 1, operand: String::new() }
    }
}

/// The Allen-Bradley controller a TPO_LogixClient connects to, and the tags it reads
/// and writes there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LogixSettings {
    /// The controller's (or its Ethernet module's) IPv4 address or host name.
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub jobs: Vec<LogixJob>,
}

/// One tag, or part of an array, read or written every round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogixJob {
    /// Written to the controller, rather than read from it.
    #[serde(default)]
    pub write: bool,
    /// The tag in the controller: `Speed`, `Line[2].Run`, `Program:Main.Count`.
    #[serde(default)]
    pub tag: String,
    pub data_type: LogixType,
    /// Values: more than 1 for an array.
    pub count: u16,
    /// Where the values go or come from, as in watch tables.
    #[serde(default)]
    pub operand: String,
}

impl Default for LogixJob {
    fn default() -> Self {
        LogixJob { write: false, tag: String::new(), data_type: LogixType::Dint, count: 1, operand: String::new() }
    }
}

/// The data type of a tag in a Logix controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogixType {
    Bool,
    Sint,
    Int,
    Dint,
    Real,
}

impl LogixType {
    pub const ALL: [LogixType; 5] = [LogixType::Bool, LogixType::Sint, LogixType::Int, LogixType::Dint, LogixType::Real];

    /// Its name in Studio 5000.
    pub fn label(self) -> &'static str {
        match self {
            LogixType::Bool => "BOOL",
            LogixType::Sint => "SINT",
            LogixType::Int => "INT",
            LogixType::Dint => "DINT",
            LogixType::Real => "REAL",
        }
    }

    /// Most values one job moves.
    pub fn max_count(self) -> u16 {
        match self {
            LogixType::Bool => 3169,
            LogixType::Sint => 400,
            LogixType::Int => 200,
            LogixType::Dint | LogixType::Real => 100,
        }
    }

    /// The PLC types its values go to or come from.
    pub fn local(self) -> &'static str {
        match self {
            LogixType::Bool => "Bool",
            LogixType::Sint => "SInt, USInt, Byte or Char",
            LogixType::Int => "Int, UInt or Word",
            LogixType::Dint => "DInt, UDInt, DWord or Time",
            LogixType::Real => "Real",
        }
    }
}

/// What a Modbus job does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModbusFunction {
    ReadCoils,
    ReadDiscreteInputs,
    ReadHoldingRegisters,
    ReadInputRegisters,
    WriteCoils,
    WriteHoldingRegisters,
}

impl ModbusFunction {
    pub const ALL: [ModbusFunction; 6] = [
        ModbusFunction::ReadCoils,
        ModbusFunction::ReadDiscreteInputs,
        ModbusFunction::ReadHoldingRegisters,
        ModbusFunction::ReadInputRegisters,
        ModbusFunction::WriteCoils,
        ModbusFunction::WriteHoldingRegisters,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ModbusFunction::ReadCoils => "Read coils (FC 1)",
            ModbusFunction::ReadDiscreteInputs => "Read discrete inputs (FC 2)",
            ModbusFunction::ReadHoldingRegisters => "Read holding registers (FC 3)",
            ModbusFunction::ReadInputRegisters => "Read input registers (FC 4)",
            ModbusFunction::WriteCoils => "Write coils (FC 15, 5)",
            ModbusFunction::WriteHoldingRegisters => "Write holding registers (FC 16, 6)",
        }
    }

    /// Coils or discrete inputs (bits), rather than registers.
    pub fn bits(self) -> bool {
        matches!(self, ModbusFunction::ReadCoils | ModbusFunction::ReadDiscreteInputs | ModbusFunction::WriteCoils)
    }

    pub fn writes(self) -> bool {
        matches!(self, ModbusFunction::WriteCoils | ModbusFunction::WriteHoldingRegisters)
    }

    /// Most coils or registers one request moves.
    pub fn max_count(self) -> u16 {
        match self {
            ModbusFunction::ReadCoils | ModbusFunction::ReadDiscreteInputs => 2000,
            ModbusFunction::ReadHoldingRegisters | ModbusFunction::ReadInputRegisters => 125,
            ModbusFunction::WriteCoils => 1968,
            ModbusFunction::WriteHoldingRegisters => 123,
        }
    }

    /// The conventional number of item 0 in documentation: coil 00001, discrete input
    /// 10001, input register 30001, holding register 40001.
    pub fn first_number(self) -> u32 {
        match self {
            ModbusFunction::ReadCoils | ModbusFunction::WriteCoils => 1,
            ModbusFunction::ReadDiscreteInputs => 10_001,
            ModbusFunction::ReadInputRegisters => 30_001,
            ModbusFunction::ReadHoldingRegisters | ModbusFunction::WriteHoldingRegisters => 40_001,
        }
    }
}

/// What a TPO_OPCUA shows, and the login clients need.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct OpcUaSettings {
    /// The tags, each a variable `ns=2;s=Tags.<name>`.
    #[serde(default)]
    pub tags: Vec<WebTag>,
    /// User name clients log in with; empty: anonymous access.
    #[serde(default)]
    pub user: String,
    /// Its password, kept in the project file and sent to the device with the program.
    #[serde(default)]
    pub password: String,
}

/// What a TPO_WebServer shows, and the Wi-Fi network a Pico W joins for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WebPage {
    #[serde(default)]
    pub tags: Vec<WebTag>,
    /// Wi-Fi network name (Pico W). A Raspberry Pi uses its own network settings.
    #[serde(default)]
    pub ssid: String,
    /// Wi-Fi password (Pico W); empty for an open network. Kept in the project file
    /// and sent to the device with the program.
    #[serde(default)]
    pub password: String,
    /// A fixed IPv4 address instead of one from DHCP (Pico W).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_ip: Option<FixedIp>,
}

/// A fixed IPv4 setup, as text the user types: `192.168.1.50`, prefix `24`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FixedIp {
    pub address: String,
    /// Subnet mask, as `255.255.255.0` or a prefix length `24`.
    pub netmask: String,
    pub gateway: String,
    /// DNS server, for network time (NTP); empty: the gateway.
    #[serde(default)]
    pub dns: String,
}

impl FixedIp {
    /// The settings as numbers: (address, prefix length, gateway, DNS server), or what
    /// is wrong.
    pub fn parse(&self) -> Result<(u32, u8, u32, u32), String> {
        let ip = |what: &str, s: &str| -> Result<u32, String> {
            s.trim().parse::<std::net::Ipv4Addr>().map(u32::from).map_err(|_| format!("{what} '{}' is not an IPv4 address like 192.168.1.50", s.trim()))
        };
        let address = ip("address", &self.address)?;
        let m = self.netmask.trim();
        let prefix = match m.strip_prefix('/').unwrap_or(m).parse::<u8>() {
            Ok(n) if (1..=30).contains(&n) => n,
            Ok(_) => return Err(format!("subnet prefix /{m} must be 1 to 30")),
            Err(_) => {
                let mask = ip("subnet mask", m)?;
                if mask.leading_ones() + mask.trailing_zeros() != 32 || !(1..=30).contains(&mask.leading_ones()) {
                    return Err(format!("subnet mask {m} is not valid (e.g. 255.255.255.0)"));
                }
                mask.leading_ones() as u8
            }
        };
        let gateway = ip("gateway", &self.gateway)?;
        let dns = if self.dns.trim().is_empty() { gateway } else { ip("DNS server", &self.dns)? };
        let net = |a: u32| a >> (32 - prefix as u32);
        if net(address) != net(gateway) {
            return Err(format!("the gateway {} is not on the address's subnet (/{prefix})", self.gateway.trim()));
        }
        let host = address & (u32::MAX >> prefix);
        if host == 0 || host == u32::MAX >> prefix {
            return Err(format!("{} is the subnet's own or broadcast address", self.address.trim()));
        }
        Ok((address, prefix, gateway, dns))
    }
}

/// One value on a web server's page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WebTag {
    /// A tag, address or DB member, as in watch tables: `"Motor"`, `"Data".level`.
    pub operand: String,
    /// What the page calls it; empty: the operand.
    #[serde(default)]
    pub label: String,
    /// Whether it can be changed from the page.
    #[serde(default)]
    pub writable: bool,
}

impl WebTag {
    /// The name shown on the page and used by /api/write.
    pub fn shown_name(&self) -> String {
        let l = self.label.trim();
        if l.is_empty() { self.operand.trim().replace('"', "") } else { l.to_string() }
    }
}

impl DataBlock {
    /// A global DB with the members of data type `udt`.
    pub fn of_type(udt: &str) -> Self {
        DataBlock::OfType { udt: udt.to_string(), start: Vec::new(), retain: false }
    }

    /// Whether this is a global DB (with its own variables or of a data type), not an
    /// instance DB.
    pub fn is_global(&self) -> bool {
        matches!(self, DataBlock::Global { .. } | DataBlock::OfType { .. })
    }

    pub fn instance(fb: &str) -> Self {
        let tpo = crate::tpo::TpoType::from_fb(fb);
        let web = (tpo == Some(crate::tpo::TpoType::WebServer)).then(WebPage::default);
        let opcua = (tpo == Some(crate::tpo::TpoType::OpcUa)).then(OpcUaSettings::default);
        let modbus = tpo.is_some_and(|t| t.modbus_settings()).then(Box::<ModbusClientSettings>::default);
        let logix = (tpo == Some(crate::tpo::TpoType::LogixClient)).then(LogixSettings::default);
        let csv = (tpo == Some(crate::tpo::TpoType::Csv)).then(Box::<CsvSettings>::default);
        let pndev = (tpo == Some(crate::tpo::TpoType::Profinet)).then(Box::<PnDeviceSettings>::default);
        DataBlock::Instance { fb: fb.to_string(), start: Vec::new(), web, opcua, modbus, logix, csv, pndev }
    }

    /// The server or port, and the jobs, of a TPO_ModbusClient or a Modbus RTU object.
    pub fn modbus(&self) -> Option<&ModbusClientSettings> {
        match self {
            DataBlock::Instance { modbus, .. } => modbus.as_deref(),
            _ => None,
        }
    }

    /// The controller and jobs of a TPO_LogixClient.
    pub fn logix(&self) -> Option<&LogixSettings> {
        match self {
            DataBlock::Instance { logix, .. } => logix.as_ref(),
            _ => None,
        }
    }

    /// The file and records of a TPO_CSV.
    pub fn csv(&self) -> Option<&CsvSettings> {
        match self {
            DataBlock::Instance { csv, .. } => csv.as_deref(),
            _ => None,
        }
    }

    /// The name, network and numbers of a TPO_Profinet.
    pub fn pn_device(&self) -> Option<&PnDeviceSettings> {
        match self {
            DataBlock::Instance { pndev, .. } => pndev.as_deref(),
            _ => None,
        }
    }

    /// The tags and login of a TPO_OPCUA.
    pub fn opcua(&self) -> Option<&OpcUaSettings> {
        match self {
            DataBlock::Instance { opcua, .. } => opcua.as_ref(),
            _ => None,
        }
    }

    /// The page of a TPO_WebServer.
    pub fn web(&self) -> Option<&WebPage> {
        match self {
            DataBlock::Instance { web, .. } => web.as_ref(),
            _ => None,
        }
    }

    /// The technology object this DB is, if it is one.
    pub fn tpo(&self) -> Option<crate::tpo::TpoType> {
        match self {
            DataBlock::Instance { fb, .. } => crate::tpo::TpoType::from_fb(fb),
            _ => None,
        }
    }
}

/// The start value of one variable of an instance DB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartValue {
    pub name: String,
    pub value: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("cannot read or write project file: {0}")]
    Io(#[from] std::io::Error),
    #[error("project file is not valid: {0}")]
    Format(#[from] serde_json::Error),
    #[error("project file format {0} is newer than this IDE supports ({FORMAT_VERSION})")]
    TooNew(u32),
}

impl Project {
    /// Whether two versions of the project compile to the same program: everything the compiler
    /// reads is equal. Online tools (watch tables, trends), the connection settings, the
    /// project comment and the id counter don't count.
    pub fn same_program(&self, other: &Project) -> bool {
        // Destructured so that a new field must be classified here.
        let Project {
            format_version,
            name,
            comment: _,
            device,
            io,
            tags,
            blocks,
            udts,
            next_id: _,
            connection: _,
            watch_tables: _,
            trends: _,
            clock,
            profinet,
        } = self;
        *format_version == other.format_version
            && *clock == other.clock
            && *profinet == other.profinet
            && *name == other.name
            && *device == other.device
            && *io == other.io
            && *tags == other.tags
            && *blocks == other.blocks
            && *udts == other.udts
    }

    /// An empty project with a ladder `Main` [OB1].
    pub fn new(name: &str, device: Device) -> Self {
        let mut p = Project {
            format_version: FORMAT_VERSION,
            name: name.into(),
            comment: String::new(),
            device,
            io: Vec::new(),
            tags: Vec::new(),
            blocks: Vec::new(),
            udts: Vec::new(),
            next_id: 1,
            connection: Connection::default(),
            clock: ClockSettings::default(),
            watch_tables: Vec::new(),
            trends: Vec::new(),
            profinet: None,
        };
        p.add_block(
            "Main",
            1,
            BlockKind::Ob {
                event: ObEvent::ProgramCycle,
                code: CodeBlock { interface: Interface::default(), body: Body::new(Language::Lad) },
            },
        );
        p
    }

    pub fn alloc_id(&mut self) -> Id {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn add_block(&mut self, name: &str, number: u16, kind: BlockKind) -> Id {
        let id = self.alloc_id();
        self.blocks.push(Block { id, name: name.into(), number, comment: String::new(), kind });
        id
    }

    pub fn add_udt(&mut self, name: &str) -> Id {
        let id = self.alloc_id();
        self.udts.push(Udt { id, name: name.into(), comment: String::new(), members: Vec::new() });
        id
    }

    /// A name not used by another watch table or trend.
    pub fn free_tool_name(&self, base: &str) -> String {
        let taken = |n: &str| {
            self.watch_tables.iter().any(|t| t.name.eq_ignore_ascii_case(n)) || self.trends.iter().any(|t| t.name.eq_ignore_ascii_case(n))
        };
        (1..).map(|i| format!("{base}_{i}")).find(|n| !taken(n)).unwrap()
    }

    pub fn add_watch_table(&mut self) -> Id {
        let id = self.alloc_id();
        let name = self.free_tool_name("Watch_table");
        let rows = self.tags.iter().map(|t| WatchRow { operand: format!("\"{}\"", t.name), ..Default::default() }).collect();
        self.watch_tables.push(WatchTable { id, name, rows });
        id
    }

    pub fn watch_table_mut(&mut self, id: Id) -> Option<&mut WatchTable> {
        self.watch_tables.iter_mut().find(|t| t.id == id)
    }

    pub fn add_trend(&mut self) -> Id {
        let id = self.alloc_id();
        let name = self.free_tool_name("Trend");
        let tags = self.tags.iter().take(TREND_TAGS).map(|t| format!("\"{}\"", t.name)).collect();
        self.trends.push(Trend { id, name, tags, trigger: TrendTrigger::Continuous, span_ms: default_span(), pre_trigger_pct: default_pre() });
        id
    }

    pub fn trend_mut(&mut self, id: Id) -> Option<&mut Trend> {
        self.trends.iter_mut().find(|t| t.id == id)
    }

    pub fn block(&self, id: Id) -> Option<&Block> {
        self.blocks.iter().find(|b| b.id == id)
    }

    pub fn block_mut(&mut self, id: Id) -> Option<&mut Block> {
        self.blocks.iter_mut().find(|b| b.id == id)
    }

    pub fn block_by_name(&self, name: &str) -> Option<&Block> {
        self.blocks.iter().find(|b| b.name.eq_ignore_ascii_case(name))
    }

    pub fn udt(&self, id: Id) -> Option<&Udt> {
        self.udts.iter().find(|u| u.id == id)
    }

    pub fn udt_mut(&mut self, id: Id) -> Option<&mut Udt> {
        self.udts.iter_mut().find(|u| u.id == id)
    }

    pub fn udt_by_name(&self, name: &str) -> Option<&Udt> {
        self.udts.iter().find(|u| u.name.eq_ignore_ascii_case(name))
    }

    pub fn tag(&self, name: &str) -> Option<&Tag> {
        self.tags.iter().find(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// Lowest unused number for a block type (OBs start at 1, DBs/FCs/FBs too; cyclic interrupts at 30).
    pub fn free_number(&self, ty: BlockType, start: u16) -> u16 {
        (start..=u16::MAX).find(|n| !self.blocks.iter().any(|b| b.block_type() == ty && b.number == *n)).unwrap_or(start)
    }

    /// A name not yet used by any block or UDT, made from `base` plus a number.
    pub fn free_name(&self, base: &str) -> String {
        let taken = |n: &str| self.block_by_name(n).is_some() || self.udt_by_name(n).is_some();
        if !taken(base) {
            return base.to_string();
        }
        (1..).map(|i| format!("{base}_{i}")).find(|n| !taken(n)).unwrap()
    }

    /// A name not yet used by any block or UDT: `base_1`, `base_2`, ...
    pub fn free_numbered_name(&self, base: &str) -> String {
        let taken = |n: &str| self.block_by_name(n).is_some() || self.udt_by_name(n).is_some();
        (1..).map(|i| format!("{base}_{i}")).find(|n| !taken(n)).unwrap()
    }

    /// Pins of a call box for FC/FB `callee`, from its interface: Input and InOut
    /// parameters on the left, Output parameters and an FC's return value on the right.
    pub fn call_pins(&self, callee: &str) -> Vec<crate::ladder::BoxPin> {
        use crate::ladder::{BoxPin, PinDir};
        let Some(code) = self.block_by_name(callee).and_then(|b| b.code()) else { return Vec::new() };
        let pin = |v: &VarDecl, dir| BoxPin { name: v.name.clone(), dir, operand: String::new() };
        let iface = &code.interface;
        let mut pins: Vec<BoxPin> = iface.input.iter().chain(&iface.in_out).map(|v| pin(v, PinDir::In)).collect();
        pins.extend(iface.output.iter().map(|v| pin(v, PinDir::Out)));
        let rt = iface.return_type.trim();
        if matches!(self.block_by_name(callee).map(|b| b.block_type()), Some(BlockType::Fc))
            && !rt.is_empty()
            && !rt.eq_ignore_ascii_case("void")
        {
            pins.push(BoxPin { name: "Ret_Val".into(), dir: PinDir::Out, operand: String::new() });
        }
        pins
    }

    /// Renames a block or UDT and updates what refers to it by name: call boxes,
    /// instance DBs, interface types and `"Name"` references in operands and ST code.
    pub fn rename(&mut self, old: &str, new: &str) {
        let quoted_old = format!("\"{old}\"");
        let quoted_new = format!("\"{new}\"");
        let fix_text = |s: &mut String| {
            if s.contains(&quoted_old) {
                *s = s.replace(&quoted_old, &quoted_new);
            }
        };
        let fix_type = |s: &mut String| {
            if let Ok(t) = s.parse::<DataType>() {
                let renamed = rename_in_type(t.clone(), old, new);
                if renamed != t {
                    *s = renamed.to_string();
                }
            }
        };
        let fix_vars = |vars: &mut Vec<VarDecl>| vars.iter_mut().for_each(|v| fix_type(&mut v.data_type));
        for b in &mut self.blocks {
            if b.name == old {
                b.name = new.to_string();
            }
            match &mut b.kind {
                BlockKind::Db(DataBlock::Instance { fb, web, opcua, modbus, logix, csv, .. }) => {
                    if fb == old {
                        *fb = new.to_string();
                    }
                    for t in web.iter_mut().flat_map(|w| w.tags.iter_mut()).chain(opcua.iter_mut().flat_map(|o| o.tags.iter_mut())) {
                        fix_text(&mut t.operand);
                    }
                    for j in modbus.iter_mut().flat_map(|m| m.jobs.iter_mut()) {
                        fix_text(&mut j.operand);
                    }
                    for j in logix.iter_mut().flat_map(|m| m.jobs.iter_mut()) {
                        fix_text(&mut j.operand);
                    }
                    if let Some(c) = csv {
                        fix_text(&mut c.operand);
                        fix_text(&mut c.name_operand);
                    }
                }
                BlockKind::Db(DataBlock::Global { vars }) => fix_vars(vars),
                BlockKind::Db(DataBlock::OfType { udt, .. }) if udt == old => *udt = new.to_string(),
                _ => {}
            }
            if let Some(code) = b.code_mut() {
                for s in Section::ALL {
                    fix_vars(code.interface.section_mut(s));
                }
                match &mut code.body {
                    Body::St(src) => fix_text(src),
                    Body::Lad(networks) => {
                        for n in networks {
                            n.walk_mut(&mut |e| match e {
                                crate::ladder::LadElem::Contact { operand, edge_mem, .. } => {
                                    fix_text(operand);
                                    fix_text(edge_mem);
                                }
                                crate::ladder::LadElem::Coil { operand, .. } => fix_text(operand),
                                crate::ladder::LadElem::Box(fb) => {
                                    if let crate::ladder::BoxKind::Call(c) = &mut fb.kind
                                        && c == old {
                                            *c = new.to_string();
                                        }
                                    fix_text(&mut fb.instance);
                                    fb.pins.iter_mut().for_each(|p| fix_text(&mut p.operand));
                                }
                                crate::ladder::LadElem::Parallel(_) => {}
                            });
                        }
                    }
                }
            }
        }
        for u in &mut self.udts {
            if u.name == old {
                u.name = new.to_string();
            }
            fix_vars(&mut u.members);
        }
    }

    /// Re-assigns I/O addresses after the configuration changed, and moves each tag that
    /// pointed at a channel's old address to that channel's new address.
    pub fn reassign_io(&mut self) {
        let addrs = |c: &crate::io::IoChannel| c.addresses().into_iter().map(|a| a.0).collect::<Vec<_>>();
        let before: Vec<(u8, Vec<String>)> = self.io.iter().map(|c| (c.gpio, addrs(c))).collect();
        crate::io::assign_addresses(&mut self.io);
        let mut moves: Vec<(String, String)> = Vec::new();
        for c in &self.io {
            if let Some((_, old)) = before.iter().find(|(g, _)| *g == c.gpio) {
                for (o, n) in old.iter().zip(addrs(c)) {
                    if !o.is_empty() && *o != n {
                        moves.push((o.clone(), n));
                    }
                }
            }
        }
        // Apply all moves at once, so swapped addresses do not chain.
        for t in &mut self.tags {
            if let Some((_, new)) = moves.iter().find(|(old, _)| old.eq_ignore_ascii_case(&t.address)) {
                t.address = new.clone();
            }
        }
    }

    /// The Pin start value of a technology object linked to its channel by a Pin
    /// setting (NeoPixel, serial), and which object it is (-1 when not set).
    pub fn linked_pin(b: &Block) -> Option<(crate::tpo::TpoType, i64)> {
        use crate::tpo::TpoType;
        match &b.kind {
            BlockKind::Db(db @ DataBlock::Instance { start, .. }) => {
                let t = db.tpo().filter(|t| matches!(t, TpoType::NeoPixel | TpoType::Serial))?;
                let pin = start.iter().find(|sv| sv.name.eq_ignore_ascii_case("Pin")).and_then(|sv| sv.value.trim().parse().ok());
                Some((t, pin.unwrap_or(-1)))
            }
            _ => None,
        }
    }

    /// The Pin start value of a TPO_NeoPixel instance DB (-1 when not set).
    pub fn neopixel_pin(b: &Block) -> Option<i64> {
        Self::linked_pin(b).filter(|(t, _)| *t == crate::tpo::TpoType::NeoPixel).map(|(_, p)| p)
    }

    /// The TPO_NeoPixel instance DBs whose Pin is `gpio`.
    pub fn neopixels_on(&self, gpio: u8) -> Vec<&Block> {
        self.blocks.iter().filter(|b| Self::neopixel_pin(b) == Some(gpio as i64)).collect()
    }

    /// The TPO_Serial instance DBs whose Pin is `gpio`.
    pub fn serials_on(&self, gpio: u8) -> Vec<&Block> {
        let on = |b: &&Block| Self::linked_pin(b) == Some((crate::tpo::TpoType::Serial, gpio as i64));
        self.blocks.iter().filter(on).collect()
    }

    /// A start value of an instance DB, or the object's default.
    pub fn start_value(b: &Block, name: &str) -> Option<String> {
        let BlockKind::Db(db @ DataBlock::Instance { start, .. }) = &b.kind else { return None };
        start
            .iter()
            .find(|sv| sv.name.eq_ignore_ascii_case(name))
            .map(|sv| sv.value.trim().to_string())
            .or_else(|| db.tpo()?.params().iter().find(|p| p.name.eq_ignore_ascii_case(name)).map(|p| p.default.to_string()))
    }

    /// The TPO_WebServer instance DBs.
    pub fn web_servers(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::WebServer))).collect()
    }

    /// The TPO_OPCUA instance DBs.
    pub fn opcua_servers(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::OpcUa))).collect()
    }

    /// The TPO_ModbusServer instance DBs.
    pub fn modbus_servers(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::ModbusServer))).collect()
    }

    /// The TPO_ModbusClient instance DBs.
    pub fn modbus_clients(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::ModbusClient))).collect()
    }

    /// The TPO_ModbusRTUMaster instance DBs.
    pub fn rtu_masters(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::RtuMaster))).collect()
    }

    /// The TPO_ModbusRTUSlave instance DBs.
    pub fn rtu_slaves(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::RtuSlave))).collect()
    }

    /// The TPO_EtherNetIP instance DBs.
    pub fn enip_adapters(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::EtherNetIp))).collect()
    }

    /// The TPO_Profinet instance DBs.
    pub fn pn_device_objects(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::Profinet))).collect()
    }

    /// The TPO_CSV instance DBs.
    pub fn csv_objects(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::Csv))).collect()
    }

    /// The TPO_LogixClient instance DBs.
    pub fn logix_clients(&self) -> Vec<&Block> {
        self.blocks.iter().filter(|b| matches!(&b.kind, BlockKind::Db(db) if db.tpo() == Some(crate::tpo::TpoType::LogixClient))).collect()
    }

    /// The DB with this number.
    pub fn db_by_number(&self, number: i64) -> Option<&Block> {
        self.blocks.iter().find(|b| matches!(b.kind, BlockKind::Db(_)) && b.number as i64 == number)
    }

    /// The variables of a global DB: its own, or the members of its data type (none
    /// when the type doesn't exist). `None` for an instance DB.
    pub fn global_vars<'a>(&'a self, db: &'a DataBlock) -> Option<&'a [VarDecl]> {
        match db {
            DataBlock::Global { vars } => Some(vars),
            DataBlock::OfType { udt, .. } => Some(self.udt_by_name(udt).map_or(&[], |u| &u.members)),
            DataBlock::Instance { .. } => None,
        }
    }

    /// Adds a global DB with the members of data type `udt`, named after it.
    pub fn add_db_of_type(&mut self, udt: &str) -> Id {
        let name = self.free_name(&format!("{udt}_DB"));
        let number = self.free_number(BlockType::Db, 1);
        self.add_block(&name, number, BlockKind::Db(DataBlock::of_type(udt)))
    }

    /// The PLC tag mapped to exactly `address`, if any.
    pub fn tag_at(&self, address: &str) -> Option<&Tag> {
        self.tags.iter().find(|t| !address.is_empty() && t.address.eq_ignore_ascii_case(address))
    }

    pub fn cyclic_interrupt_count(&self) -> usize {
        self.blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::Ob { event: ObEvent::CyclicInterrupt { .. }, .. }))
            .count()
    }

    pub fn to_json(&self) -> Result<String, ProjectError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(s: &str) -> Result<Self, ProjectError> {
        let p: Project = serde_json::from_str(s)?;
        if p.format_version > FORMAT_VERSION {
            return Err(ProjectError::TooNew(p.format_version));
        }
        Ok(p)
    }

    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        Self::from_json(&std::fs::read_to_string(path)?)
    }

    /// Writes to a temporary file first, so a failed save never truncates the project.
    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        let json = self.to_json()?;
        let tmp = path.with_extension(format!("{PROJECT_EXTENSION}.tmp"));
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

fn rename_in_type(t: DataType, old: &str, new: &str) -> DataType {
    match t {
        DataType::Named(n) if n == old => DataType::Named(new.to_string()),
        DataType::Array { lo, hi, elem } => DataType::Array { lo, hi, elem: Box::new(rename_in_type(*elem, old, new)) },
        other => other,
    }
}

impl Block {
    pub fn block_type(&self) -> BlockType {
        match self.kind {
            BlockKind::Ob { .. } => BlockType::Ob,
            BlockKind::Fc { .. } => BlockType::Fc,
            BlockKind::Fb { .. } => BlockType::Fb,
            BlockKind::Db(_) => BlockType::Db,
        }
    }

    /// e.g. `Main [OB1]`
    pub fn title(&self) -> String {
        format!("{} [{}{}]", self.name, self.block_type().prefix(), self.number)
    }

    pub fn code(&self) -> Option<&CodeBlock> {
        match &self.kind {
            BlockKind::Ob { code, .. } | BlockKind::Fc { code } | BlockKind::Fb { code } => Some(code),
            BlockKind::Db(_) => None,
        }
    }

    pub fn code_mut(&mut self) -> Option<&mut CodeBlock> {
        match &mut self.kind {
            BlockKind::Ob { code, .. } | BlockKind::Fc { code } | BlockKind::Fb { code } => Some(code),
            BlockKind::Db(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_project_has_main_ob1() {
        let p = Project::new("Test", Device::Pico);
        assert_eq!(p.blocks.len(), 1);
        assert_eq!(p.blocks[0].title(), "Main [OB1]");
    }

    #[test]
    fn online_tools_do_not_change_the_program() {
        let p = crate::example::example_project();
        let mut q = p.clone();
        let w = q.add_watch_table();
        q.watch_table_mut(w).unwrap().rows[0].modify = "1234".into();
        q.add_trend();
        q.connection.host = "192.168.1.20".into();
        q.comment = "notes".into();
        assert!(p.same_program(&q));
        // A tag change is a program change.
        q.tags[0].address = "%I0.7".into();
        assert!(!p.same_program(&q));
    }

    #[test]
    fn json_roundtrip() {
        let p = crate::example::example_project();
        let back = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(p, back);
    }

    #[test]
    fn rejects_newer_format() {
        let mut p = Project::new("Test", Device::Pico);
        p.format_version = FORMAT_VERSION + 1;
        let json = serde_json::to_string(&p).unwrap();
        assert!(matches!(Project::from_json(&json), Err(ProjectError::TooNew(_))));
    }

    #[test]
    fn free_names_and_numbers() {
        let p = Project::new("Test", Device::Pico);
        assert_eq!(p.free_name("Main"), "Main_1");
        assert_eq!(p.free_name("Pump"), "Pump");
        assert_eq!(p.free_number(BlockType::Ob, 1), 2);
        assert_eq!(p.free_number(BlockType::Fc, 1), 1);
    }

    #[test]
    fn rename_updates_references() {
        let mut p = crate::example::example_project();
        p.rename("Conveyor", "Belt");
        p.rename("MotorData", "MotorInfo");
        p.rename("Data", "Values");
        assert!(p.block_by_name("Belt").is_some());
        assert!(matches!(&p.block_by_name("Conveyor_DB").unwrap().kind, BlockKind::Db(DataBlock::Instance { fb, .. }) if fb == "Belt"));
        let fb = p.block_by_name("Belt").unwrap().code().unwrap();
        assert_eq!(fb.interface.stat[0].data_type, "\"MotorInfo\"");
        let diags = crate::validate::check(&p);
        assert!(diags.is_empty(), "{diags:#?}");
    }

    #[test]
    fn reassign_io_moves_tags() {
        use crate::io::{IoChannel, IoMode, Pull};
        let mut p = crate::example::example_project();
        // A new input on GPIO0 shifts Start (GPIO2) from %I0.0 to %I0.1 and Stop to %I0.2.
        p.io.push(IoChannel::new(0, IoMode::DigitalIn { pull: Pull::None, inverted: false }));
        p.reassign_io();
        assert_eq!(p.tag("Start").unwrap().address, "%I0.1");
        assert_eq!(p.tag("Stop").unwrap().address, "%I0.2");
        assert_eq!(p.tag("Motor").unwrap().address, "%Q0.0");
    }

    #[test]
    fn save_and_load_file() {
        let dir = std::env::temp_dir().join(format!("plc-core-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.piproj");
        let p = crate::example::example_project();
        p.save(&path).unwrap();
        assert_eq!(Project::load(&path).unwrap(), p);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
