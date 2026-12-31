//! Technology Pi Objects (TPOs): ready-made function blocks for common machine
//! functions, in the spirit of TIA Portal's technology objects.
//!
//! A TPO lives in the project as an instance DB of a built-in FB such as `TPO_RFG`.
//! Its configuration (rates, limits, ranges) is part of the instance data and is set
//! by start values in the DB, edited on the object's configuration page. The VM's
//! `stdfb` module holds the memory layout and the code; this module describes the
//! objects for the IDE and gives the configuration defaults.

/// The kinds of technology object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TpoType {
    /// Ramp function generator: ramps an output towards a setpoint.
    Rfg,
    /// Hobby (RC) servo: ramps a position and turns it into a pulse width.
    RcServo,
    /// Stepper motor on a step/direction driver: positioning, jogging, homing.
    Stepper,
    /// Encoder used as a dial: turning it steps a value up or down.
    EncDial,
    /// Encoder on a motor or machine: position and speed in engineering units.
    EncPos,
    /// NeoPixel (WS2812) LED string: colours and effects.
    NeoPixel,
    /// Serial (RS232) telegrams of words between DBs and another device.
    Serial,
    /// Web server: a page showing tags, some of them writable.
    WebServer,
    /// OPC UA server: tags for SCADA, HMIs and other PLCs (Raspberry Pi).
    OpcUa,
    /// Modbus TCP server (slave): other devices read and write the PLC's areas (Raspberry Pi).
    ModbusServer,
    /// Modbus TCP client (master): reads and writes another device (Raspberry Pi).
    ModbusClient,
    /// EtherNet/IP client reading and writing Allen-Bradley Logix tags.
    LogixClient,
    /// CSV files on the device (Raspberry Pi).
    Csv,
    /// Modbus RTU master on a serial line (Raspberry Pi).
    RtuMaster,
    /// Modbus RTU slave on a serial line (Raspberry Pi).
    RtuSlave,
    /// EtherNet/IP adapter: remote I/O of a Logix controller (Raspberry Pi).
    EtherNetIp,
    /// PROFINET device: I/O of another controller (Raspberry Pi).
    Profinet,
}

/// One configuration value of a TPO.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TpoParam {
    pub name: &'static str,
    /// "Real" or "Int".
    pub data_type: &'static str,
    pub default: &'static str,
    pub unit: &'static str,
    pub help: &'static str,
    /// For an Int that selects between options: the option labels, by value.
    pub options: &'static [&'static str],
}

/// A parameter on the call: a box pin or an ST call argument.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TpoPin {
    pub name: &'static str,
    pub data_type: &'static str,
    pub help: &'static str,
}

const fn param(name: &'static str, data_type: &'static str, default: &'static str, unit: &'static str, help: &'static str) -> TpoParam {
    TpoParam { name, data_type, default, unit, help, options: &[] }
}

const fn pin(name: &'static str, data_type: &'static str, help: &'static str) -> TpoPin {
    TpoPin { name, data_type, help }
}

const RFG_PARAMS: &[TpoParam] = &[
    param("AccRate", "Real", "10.0", "units/s", "How fast SP_Out moves away from 0. 0 = at once."),
    param("DecRate", "Real", "10.0", "units/s", "How fast SP_Out moves towards 0. 0 = at once."),
    param("MaxValue", "Real", "100.0", "units", "The setpoint is limited to this value."),
    param("MinValue", "Real", "-100.0", "units", "The setpoint is limited to this value."),
];
const RFG_INPUTS: &[TpoPin] = &[
    pin("SP", "Real", "Setpoint to ramp to, limited to MinValue..MaxValue."),
    pin("Run", "Bool", "TRUE: ramp to SP. FALSE: ramp down to 0 at DecRate."),
    pin("Disable", "Bool", "TRUE: no ramp; SP_Out follows the target at once."),
];
const RFG_OUTPUTS: &[TpoPin] = &[
    pin("SP_Out", "Real", "The ramped setpoint."),
    pin("At_SP", "Bool", "TRUE when running and SP_Out has reached the (limited) setpoint."),
];

const SERVO_PARAMS: &[TpoParam] = &[
    param("AccRate", "Real", "90.0", "units/s", "How fast the position rises. 0 = at once."),
    param("DecRate", "Real", "90.0", "units/s", "How fast the position falls. 0 = at once."),
    param("Range", "Real", "180.0", "°", "Range of motion of the servo, in degrees."),
    TpoParam {
        name: "Unit",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "Unit of Position, ActPos and the rates: degrees (0..Range) or percent (0..100).",
        options: &["degrees", "percent"],
    },
    param("MinPulse", "Int", "1000", "µs", "Pulse width at position 0."),
    param("MaxPulse", "Int", "2000", "µs", "Pulse width at the end of the range."),
];
const SERVO_INPUTS: &[TpoPin] = &[
    pin("Move", "Bool", "TRUE: move to Position. FALSE: hold the current position."),
    pin("Position", "Real", "Position setpoint, in degrees or percent (see Unit)."),
];
const SERVO_OUTPUTS: &[TpoPin] = &[
    pin("Pulse", "Int", "Pulse width in µs: connect it to a Servo output from the device configuration."),
    pin("InPos", "Bool", "TRUE when the servo has reached Position."),
    pin("ActPos", "Real", "The position being commanded now, ramped."),
];

const STEPPER_PARAMS: &[TpoParam] = &[
    param("StepsPerUnit", "Real", "200.0", "steps/unit", "Steps for one unit of travel, e.g. 200 full steps × 16 microsteps per revolution = 3200 steps/rev."),
    param("MaxSpeed", "Real", "5.0", "units/s", "Top speed when positioning."),
    param("Acc", "Real", "10.0", "units/s²", "Acceleration. 0 = full speed at once."),
    param("Dec", "Real", "10.0", "units/s²", "Deceleration. 0 = stop at once."),
    param("JogSpeed", "Real", "1.0", "units/s", "Speed when jogging (at most MaxSpeed)."),
    param("HomePos", "Real", "0.0", "units", "The position set by Home."),
];
const STEPPER_INPUTS: &[TpoPin] = &[
    pin("Move", "Bool", "TRUE: go to Position and stay there. FALSE: stop (with Dec), unless jogging."),
    pin("Jog_Fwd", "Bool", "While Move is off: run forward at JogSpeed."),
    pin("Jog_Bwd", "Bool", "While Move is off: run backward at JogSpeed."),
    pin("Home", "Bool", "Rising edge: the current position becomes HomePos (the motor doesn't move)."),
    pin("Position", "Real", "Target position, in units."),
    pin("ActSteps", "DInt", "Steps made: connect the position input (%ID) of the Stepper channel."),
];
const STEPPER_OUTPUTS: &[TpoPin] = &[
    pin("Target", "DInt", "Target step: connect the target output (%QD) of the Stepper channel."),
    pin("Speed", "DInt", "Step rate in steps/s: connect the speed output (%QD) of the Stepper channel."),
    pin("ActPos", "Real", "The motor's position, in units."),
    pin("InPos", "Bool", "TRUE when Move is on and the motor is at Position."),
    pin("Busy", "Bool", "TRUE while the motor is moving."),
];

const DIAL_PARAMS: &[TpoParam] = &[
    param("CountsPerDetent", "Int", "4", "counts", "Encoder counts per click of the knob (4 for most, 2 for some)."),
    TpoParam {
        name: "AtLimit",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "What happens past MinValue or MaxValue: stop there, or wrap around to the other end.",
        options: &["stop", "wrap"],
    },
    param("Step", "Real", "1.0", "units", "How much one click changes Value."),
    param("MinValue", "Real", "0.0", "units", "Lowest value."),
    param("MaxValue", "Real", "100.0", "units", "Highest value."),
    param("Initial", "Real", "0.0", "units", "Value after a cold start."),
];
const DIAL_INPUTS: &[TpoPin] = &[
    pin("Enable", "Bool", "TRUE: turning the knob changes Value. FALSE: turns are ignored."),
    pin("Set", "Bool", "TRUE: Value is set to SetValue."),
    pin("Count", "DInt", "Encoder count: connect the Encoder channel (%ID)."),
    pin("SetValue", "Real", "Value to set with Set."),
];
const DIAL_OUTPUTS: &[TpoPin] = &[
    pin("Value", "Real", "The dialled value, MinValue..MaxValue."),
    pin("Changed", "Bool", "TRUE for one cycle when Value has changed."),
];

const ENCPOS_PARAMS: &[TpoParam] = &[
    param("CountsPerUnit", "Real", "4.0", "counts/unit", "Encoder counts per unit: 4 per line, e.g. a 600-line encoder gives 2400 counts/rev."),
    param("HomePos", "Real", "0.0", "units", "The position set by Home (and at start-up)."),
    TpoParam {
        name: "Direction",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "Count direction: normal (up when A leads B) or reversed.",
        options: &["normal", "reversed"],
    },
    param("VelFilter", "Real", "0.1", "s", "Time constant smoothing Velocity. 0 = no smoothing."),
];
const ENCPOS_INPUTS: &[TpoPin] = &[
    pin("Enable", "Bool", "TRUE: Homed is reported. Position and Velocity are always updated."),
    pin("Home", "Bool", "Rising edge: the current position becomes HomePos."),
    pin("Count", "DInt", "Encoder count: connect the Encoder channel (%ID)."),
];
const ENCPOS_OUTPUTS: &[TpoPin] = &[
    pin("Position", "Real", "Position in units."),
    pin("Velocity", "Real", "Speed in units/s."),
    pin("Homed", "Bool", "TRUE when enabled and homed since start-up."),
];

const NEO_PARAMS: &[TpoParam] = &[
    param("Count", "Int", "8", "LEDs", "Number of LEDs in the string (at most 300)."),
    param("Brightness", "Real", "30.0", "%", "Scales every colour. Mind the power supply: a white LED at 100 % draws about 60 mA."),
    param("Speed", "Real", "1.0", "", "Blink: blinks per second. Chase: LEDs per second. Rainbow: turns per second."),
    TpoParam {
        name: "ColorOrder",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "Byte order the LEDs expect: GRB for WS2812B and most strings, RGB for some.",
        options: &["GRB", "RGB"],
    },
    param("Pin", "Int", "-1", "GPIO", "The GPIO of the NeoPixel channel driving the string; set it on this page. Applies at the next download."),
];
const NEO_INPUTS: &[TpoPin] = &[
    pin("Enable", "Bool", "TRUE: show the mode. FALSE: all LEDs off."),
    pin("Mode", "Int", "0 off, 1 solid, 2 blink (Color/Color2), 3 bar graph of Value %, 4 chase, 5 rainbow, 6 manual (Set/Index)."),
    pin("Color", "DWord", "Main colour, 16#RRGGBB (e.g. 16#FF0000 red)."),
    pin("Color2", "DWord", "Second colour: blink's off phase, the bar's background, the chase's background."),
    pin("Value", "Real", "Bar graph: how much of the string is lit, 0..100 %."),
    pin("Index", "Int", "Manual: the LED to set with Set (0 = first; -1 = all)."),
    pin("Set", "Bool", "Manual: TRUE stores Color in LED Index. Call it in a loop to set several LEDs."),
];
const NEO_OUTPUTS: &[TpoPin] = &[pin("Active", "Bool", "TRUE when enabled.")];

const SERIAL_PARAMS: &[TpoParam] = &[
    param("Baud", "DInt", "9600", "bit/s", "Baud rate: 300 to 921600, e.g. 9600, 19200, 38400, 57600, 115200."),
    param("DataBits", "Int", "8", "bits", "Byte size, 7 or 8. With 7 the telegram is sent as hex text."),
    TpoParam {
        name: "Parity",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "Parity bit of each byte.",
        options: &["None", "Odd", "Even"],
    },
    param("StopBits", "Int", "1", "bits", "Stop bits, 1 or 2."),
    param("Words", "Int", "10", "words", "Words in each telegram, 1 to 50, the same both ways."),
    TpoParam {
        name: "Checksum",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "How the telegram's checksum is made, over the word count and the data bytes.",
        options: &["Sum (8-bit)", "XOR (8-bit)", "CRC-16 (Modbus)"],
    },
    param("SendDB", "Int", "0", "DB", "Number of the global DB whose first Words words are sent. 0 = only receive."),
    param("RecvDB", "Int", "0", "DB", "Number of the global DB a good telegram's words are copied into. 0 = only send."),
    param("Timeout", "DInt", "0", "ms", "Valid goes FALSE when no good telegram came for this long. 0 = no timeout."),
    param("Pin", "Int", "-1", "GPIO", "The TX GPIO of the serial port channel; set it on this page. Applies at the next download."),
];
const SERIAL_INPUTS: &[TpoPin] = &[
    pin("Enable", "Bool", "TRUE: send and receive. FALSE: telegrams are ignored, Valid is FALSE."),
    pin("Send", "Bool", "A rising edge sends one telegram with the words of SendDB."),
    pin("Reset", "Bool", "TRUE: sets GoodCount, BadCount and SentCount to 0."),
];
const SERIAL_OUTPUTS: &[TpoPin] = &[
    pin("Valid", "Bool", "TRUE when the last telegram received was good (and came within Timeout)."),
    pin("NewData", "Bool", "TRUE for one call after a good telegram was copied into RecvDB."),
    pin("GoodCount", "DInt", "Good telegrams received."),
    pin("BadCount", "DInt", "Bad telegrams received: wrong checksum, length or framing."),
    pin("SentCount", "DInt", "Telegrams sent."),
];

const WEB_PARAMS: &[TpoParam] = &[
    param("Port", "Int", "80", "TCP", "TCP port of the page: 80 is the browser's default. On a Raspberry Pi, a port below 1024 needs the runtime to run as root (it does as a service)."),
    param("PinCode", "DInt", "0", "", "PIN asked on the page before a value is changed, up to 8 digits. 0 = no PIN. After 5 wrong PINs, changes are refused for 30 s."),
];
const OPCUA_PARAMS: &[TpoParam] = &[
    param("Port", "Int", "4840", "TCP", "TCP port of the server: 4840 is the OPC UA default. Clients connect to opc.tcp://<pi-address>:4840/."),
    TpoParam {
        name: "Security",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "0: clients may connect without security (None) or signed and encrypted. 1: signed and encrypted connections only (Basic256Sha256, Aes128/256). Client certificates are trusted automatically.",
        options: &["None or encrypted", "Encrypted only"],
    },
];
const OPCUA_INPUTS: &[TpoPin] = &[pin("Enable", "Bool", "TRUE: clients can write the writable tags. FALSE: they can still read, but writes are refused.")];
const OPCUA_OUTPUTS: &[TpoPin] = &[
    pin("Active", "Bool", "TRUE when enabled and the server listens on the network."),
    pin("Written", "Bool", "TRUE for one call after a client changed a value."),
    pin("Writes", "DInt", "Values changed by clients."),
    pin("Address", "DWord", "The device's IPv4 address, e.g. 16#C0A80105 = 192.168.1.5; 0 while not on the network."),
];
const WORD_ORDER: TpoParam = TpoParam {
    name: "WordOrder",
    data_type: "Int",
    default: "0",
    unit: "",
    help: "How 32- and 64-bit values (DInt, Real, DWord, Time, LReal…) are split into registers: high word first, as most devices expect, or low word first.",
    options: &["High word first", "Low word first"],
};
const MBSERVER_PARAMS: &[TpoParam] = &[
    param("Port", "Int", "502", "TCP", "TCP port of the server: 502 is the Modbus default (the runtime needs to run as root for it, which it does as a service)."),
    param("HoldDB", "Int", "0", "DB", "Global DB whose words are the holding registers: register 0 is its first word, register 1 the next. None: the memory words %MW0, %MW2…"),
    WORD_ORDER,
];
const ENIP_PARAMS: &[TpoParam] = &[
    param("SendDB", "Int", "0", "DB", "Global DB whose bytes go to the controller (its input data), at most 496. None: nothing is sent but the state of the connection."),
    param("RecvDB", "Int", "0", "DB", "Global DB the controller's output data goes into, at most 496 bytes. None: the controller has nothing to write."),
    param("SendInst", "Int", "100", "", "Assembly instance of the data to the controller: the Input instance of its module."),
    param("RecvInst", "Int", "150", "", "Assembly instance of the data from the controller: the Output instance of its module."),
    TpoParam {
        name: "OnLoss",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "What RecvDB gets when the connection is lost or the controller leaves Run mode: zeros, or the last values stay.",
        options: &["Set to zero", "Keep last"],
    },
    param("VendorID", "DInt", "0", "", "ODVA vendor number the device answers with. 0 = none: right unless you have a number of your own."),
];
const ENIP_INPUTS: &[TpoPin] = &[pin("Enable", "Bool", "TRUE: take part (in RUN). FALSE: the connection ends and the controller sees a fault.")];
const ENIP_OUTPUTS: &[TpoPin] = &[
    pin("Active", "Bool", "TRUE when enabled and the PLC listens on the network."),
    pin("Connected", "Bool", "TRUE while a controller has its I/O connection open."),
    pin("Run", "Bool", "TRUE while that controller is in Run mode: only then is its data taken."),
    pin("LastError", "DWord", "Why the last connection asked for was refused, 0 if it wasn't. 16#0127 wrong output size, 16#0128 wrong input size, 16#012A or 16#012B wrong instance, 16#0114 to 16#0116 electronic keying, 16#0106 another controller has it."),
    pin("Controller", "DWord", "IPv4 address of the controller, e.g. 16#C0A80105 = 192.168.1.5; 0 while there is none."),
    pin("Opened", "DInt", "Connections opened so far: one that keeps growing tells of a bad network."),
];
const PNDEV_PARAMS: &[TpoParam] = &[
    param("SendDB", "Int", "0", "DB", "Global DB that goes to the controller (its input data), at most 512 bytes. None: nothing is sent but the state of the connection."),
    param("RecvDB", "Int", "0", "DB", "Global DB the controller's output data goes into, at most 512 bytes. None: the controller has nothing to write."),
    TpoParam {
        name: "OnLoss",
        data_type: "Int",
        default: "0",
        unit: "",
        help: "What RecvDB gets when the connection is lost or the controller goes to STOP: zeros, or the last values stay.",
        options: &["Set to zero", "Keep last"],
    },
];
const PNDEV_INPUTS: &[TpoPin] = &[pin("Enable", "Bool", "TRUE: be on the network. FALSE: the connection ends and the controller reports a missing device.")];
const PNDEV_OUTPUTS: &[TpoPin] = &[
    pin("Active", "Bool", "TRUE when enabled and the PLC answers on the network."),
    pin("Connected", "Bool", "TRUE while a controller exchanges data with it."),
    pin("Run", "Bool", "TRUE while that controller is in RUN: only then is its data taken."),
    pin("LastError", "Int", "0 none, 1 vendor or device ID not set, 2 network interface not usable, 3 the controller expects other data than the DBs have (export the GSD file again), 4 it wants to give another IP address, 5 another name, 6 connection lost, 7 request refused. The runtime's log says more."),
    pin("Controller", "DWord", "IPv4 address of the controller, e.g. 16#C0A80105 = 192.168.1.5; 0 while there is none."),
    pin("Opened", "DInt", "Connections opened so far: one that keeps growing tells of a bad network."),
];
const LINE_BAUD: TpoParam = param("Baud", "DInt", "19200", "bit/s", "Baud rate, the same in every device on the line: often 9600 or 19200.");
const LINE_PARITY: TpoParam = TpoParam {
    name: "Parity",
    data_type: "Int",
    default: "2",
    unit: "",
    help: "Parity bit, the same in every device. Even is the Modbus default; many devices come with none. There are always 8 data bits.",
    options: &["None", "Odd", "Even"],
};
const LINE_STOP: TpoParam = param("StopBits", "Int", "1", "bits", "Stop bits, 1 or 2. Modbus asks for 2 without parity, but most devices without parity use 1.");
const RTU_SLAVE_PARAMS: &[TpoParam] = &[
    param("UnitId", "Int", "1", "", "This PLC's slave address on the line, 1 to 247. No two devices may have the same."),
    LINE_BAUD,
    LINE_PARITY,
    LINE_STOP,
    param("HoldDB", "Int", "0", "DB", "Global DB whose words are the holding registers: register 0 is its first word, register 1 the next. None: the memory words %MW0, %MW2…"),
    WORD_ORDER,
];
const RTU_SLAVE_INPUTS: &[TpoPin] = &[pin("Enable", "Bool", "TRUE: the master can write coils and holding registers. FALSE: it can still read; writes get exception 6 (busy).")];
const RTU_SLAVE_OUTPUTS: &[TpoPin] = &[
    pin("Active", "Bool", "TRUE when enabled and the serial port is open. It doesn't say that a master is there: watch Requests."),
    pin("Written", "Bool", "TRUE for one call after the master wrote coils or registers."),
    pin("Requests", "DInt", "Requests for this slave."),
    pin("Writes", "DInt", "Write requests carried out."),
    pin("Errors", "DInt", "Bad frames seen on the line: noise, or another baud rate or parity."),
];
const RTU_MASTER_PARAMS: &[TpoParam] = &[
    LINE_BAUD,
    LINE_PARITY,
    LINE_STOP,
    param("Interval", "DInt", "100", "ms", "Time between rounds of jobs; a round that takes longer is followed by the next. 0: one round for each rising edge of Req."),
    param("Timeout", "DInt", "500", "ms", "How long to wait for each slave's answer (10 to 60000)."),
    WORD_ORDER,
];
const RTU_MASTER_INPUTS: &[TpoPin] = &[
    pin("Enable", "Bool", "TRUE: open the port and run the jobs (in RUN). FALSE: close it."),
    pin("Req", "Bool", "With Interval 0: a rising edge runs the jobs once."),
];
const RTU_MASTER_OUTPUTS: &[TpoPin] = &[
    pin("PortOpen", "Bool", "TRUE when enabled and the serial port is open. It doesn't say that the slaves answer: see Error."),
    pin("Done", "Bool", "TRUE for one call after a round in which every job succeeded."),
    pin("Error", "Bool", "TRUE while a job failed in the last round: see Status and FailedJob."),
    pin("Status", "DWord", "0 OK. 1 to 255: exception from the slave (1 illegal function, 2 illegal data address, 3 illegal data value, 6 busy). 16#8002 no answer within Timeout, 16#8004 bad answer, 16#8006 the serial port can't be opened or was lost, 16#8007 bad checksum (noise, or another baud rate or parity)."),
    pin("Rounds", "DInt", "Rounds in which every job succeeded."),
    pin("Errors", "DInt", "Rounds in which a job failed."),
    pin("FailedJob", "Int", "The first job that failed in the last round, counted from 1; 0 if none did, or if the port failed."),
];
const MBSERVER_INPUTS: &[TpoPin] = &[pin("Enable", "Bool", "TRUE: clients can write coils and holding registers. FALSE: they can still read; writes get exception 6 (busy).")];
const MBSERVER_OUTPUTS: &[TpoPin] = &[
    pin("Active", "Bool", "TRUE when enabled and the server listens on the network."),
    pin("Written", "Bool", "TRUE for one call after a client wrote coils or registers."),
    pin("Requests", "DInt", "Requests answered."),
    pin("Writes", "DInt", "Write requests carried out."),
    pin("Address", "DWord", "The device's IPv4 address, e.g. 16#C0A80105 = 192.168.1.5; 0 while not listening."),
];
const MBCLIENT_PARAMS: &[TpoParam] = &[
    param("Port", "Int", "502", "TCP", "TCP port of the server (the other device): 502 is the Modbus default."),
    param("UnitId", "Int", "1", "", "Unit identifier sent with each request, 0 to 255. Most devices ignore it; gateways to Modbus RTU use it as the slave address."),
    param("Interval", "DInt", "100", "ms", "Time between rounds of jobs. 0: one round for each rising edge of Req."),
    param("Timeout", "DInt", "1000", "ms", "How long to wait for each answer (10 to 60000)."),
    WORD_ORDER,
];
const MBCLIENT_INPUTS: &[TpoPin] = &[
    pin("Enable", "Bool", "TRUE: connect and run the jobs (in RUN). FALSE: disconnect."),
    pin("Req", "Bool", "With Interval 0: a rising edge runs the jobs once."),
];
const MBCLIENT_OUTPUTS: &[TpoPin] = &[
    pin("Connected", "Bool", "TRUE when enabled and connected to the server."),
    pin("Done", "Bool", "TRUE for one call after a round of jobs succeeded."),
    pin("Error", "Bool", "TRUE while the last round failed: see Status."),
    pin("Status", "DWord", "0 OK. 1 to 255: exception from the server (1 illegal function, 2 illegal data address, 3 illegal data value, 6 busy). 16#8001 cannot connect, 16#8002 no answer within Timeout, 16#8003 connection closed, 16#8004 bad answer, 16#8005 host name not found."),
    pin("Rounds", "DInt", "Rounds of jobs that succeeded."),
    pin("Errors", "DInt", "Rounds that failed."),
];
const LOGIX_PARAMS: &[TpoParam] = &[
    param("Port", "DInt", "44818", "TCP", "TCP port of the controller: 44818 is EtherNet/IP's."),
    param("Slot", "Int", "0", "", "Slot of the controller in its rack: 0 for a CompactLogix, 0 to 16 for a ControlLogix (the CPU's slot, not the Ethernet module's). -1: no rack, the device at the address is asked itself."),
    param("Interval", "DInt", "100", "ms", "Time between rounds of jobs. 0: one round for each rising edge of Req."),
    param("Timeout", "DInt", "1000", "ms", "How long to wait for each answer (10 to 60000)."),
];
const LOGIX_INPUTS: &[TpoPin] = &[
    pin("Enable", "Bool", "TRUE: connect and run the jobs (in RUN). FALSE: disconnect."),
    pin("Req", "Bool", "With Interval 0: a rising edge runs the jobs once."),
];
const LOGIX_OUTPUTS: &[TpoPin] = &[
    pin("Connected", "Bool", "TRUE when enabled and connected to the controller."),
    pin("Done", "Bool", "TRUE for one call after a round of jobs succeeded."),
    pin("Error", "Bool", "TRUE while the last round failed: see Status and FailedJob."),
    pin("Status", "DWord", "0 OK. Low word 16#0001 to 16#00FF: the controller's CIP status, e.g. 4 or 5 tag not found, 16#0F no permission; the high word is its extended status. 16#8001 cannot connect, 16#8002 no answer in time, 16#8003 connection closed, 16#8004 bad answer, 16#8005 host not found, 16#8006 session refused, 16#8007 the tag has another data type."),
    pin("Rounds", "DInt", "Rounds of jobs that succeeded."),
    pin("Errors", "DInt", "Rounds that failed."),
    pin("FailedJob", "Int", "The job that failed in the last round, counted from 1; 0 if none did, or if the connection failed."),
];
const CSV_INPUTS: &[TpoPin] = &[
    pin("Req", "Bool", "A rising edge does what Mode says, once. The records are taken as they are at the end of that cycle."),
    pin("Mode", "Int", "1 Create, 2 Append, 3 Overwrite, 4 Read, 5 Delete. Create makes a file with the column names only, an error if it exists; Append adds records at the end and makes the file if there is none; Read puts records of the file into the DB."),
    pin("FileNo", "DInt", "The number for {no} in the file name."),
    pin("Row", "DInt", "Read: the first record to read, counted from 1 without the header row (0 is taken as 1)."),
    pin("Rows", "DInt", "How many records to write or read. 0: all the records of the DB (or fewer when reading, if the file ends)."),
];
const CSV_OUTPUTS: &[TpoPin] = &[
    pin("Busy", "Bool", "TRUE while a request is under way. A rising edge of Req is not carried out then, only counted in Missed."),
    pin("Done", "Bool", "TRUE for one call when a request succeeded."),
    pin("Error", "Bool", "TRUE after a request that failed, until the next one: see Status."),
    pin("Status", "DWord", "0 OK. 16#8001 Mode is not 1 to 5, 16#8002 bad file name, 16#8003 no such file, 16#8004 the file exists, 16#8005 file over 10 MB, 16#8006 the CSV folder is full (100 MB or 1000 files), 16#8007 disk nearly full, 16#8008 the file has other columns, 16#8009 a value doesn't fit (see ErrorRow), 16#800A bad Row or Rows, 16#800B date not known, 16#xxxx800C refused by the system (error number in the high word), 16#800D not a regular file."),
    pin("RowsDone", "DInt", "Records written or read by the last request."),
    pin("FileRows", "DInt", "After Read: how many records the file has."),
    pin("ErrorRow", "DInt", "With Status 16#8009: the record of the file whose value doesn't fit. Nothing was read then."),
    pin("Missed", "DInt", "Requests made while Busy, which were not carried out."),
];
const WEB_INPUTS: &[TpoPin] = &[pin("Enable", "Bool", "TRUE: the page works. FALSE: it says the server is off, and refuses changes.")];
const WEB_OUTPUTS: &[TpoPin] = &[
    pin("Active", "Bool", "TRUE when enabled and the device is on the network."),
    pin("Written", "Bool", "TRUE for one call after a value was changed from the page."),
    pin("Requests", "DInt", "Requests answered (page loads and refreshes)."),
    pin("Writes", "DInt", "Values changed from the page."),
    pin("Address", "DWord", "The device's IPv4 address, e.g. 16#C0A80105 = 192.168.1.5; 0 while not connected."),
];

impl TpoType {
    pub const ALL: [TpoType; 17] = [
        TpoType::Rfg,
        TpoType::RcServo,
        TpoType::Stepper,
        TpoType::EncDial,
        TpoType::EncPos,
        TpoType::NeoPixel,
        TpoType::Serial,
        TpoType::WebServer,
        TpoType::OpcUa,
        TpoType::ModbusServer,
        TpoType::ModbusClient,
        TpoType::LogixClient,
        TpoType::Csv,
        TpoType::RtuMaster,
        TpoType::RtuSlave,
        TpoType::EtherNetIp,
        TpoType::Profinet,
    ];

    /// The I/O channel it works with, and which pin connects to which of the
    /// channel's addresses (by the role [`crate::io::IoChannel::addresses`] gives).
    pub fn hardware(self) -> Option<(crate::io::IoMode, &'static [(&'static str, &'static str)])> {
        use crate::io::IoMode;
        match self {
            TpoType::Rfg | TpoType::WebServer | TpoType::OpcUa | TpoType::ModbusServer | TpoType::ModbusClient | TpoType::LogixClient | TpoType::Csv | TpoType::RtuMaster | TpoType::RtuSlave | TpoType::EtherNetIp | TpoType::Profinet => None,
            TpoType::RcServo => Some((IoMode::ServoOut, &[("Pulse", "")])),
            TpoType::Stepper => Some((IoMode::Stepper { dir: 0 }, &[("ActSteps", "pos"), ("Target", "target"), ("Speed", "speed")])),
            TpoType::EncDial | TpoType::EncPos => Some((IoMode::Encoder { b: 0 }, &[("Count", "")])),
            // Linked by its Pin setting rather than by wiring.
            TpoType::NeoPixel => Some((IoMode::NeoPixel, &[])),
            TpoType::Serial => Some((IoMode::Serial { rx: 0 }, &[])),
        }
    }

    /// The built-in FB that implements it, used as the instance DB's type.
    pub fn fb_name(self) -> &'static str {
        match self {
            TpoType::Rfg => "TPO_RFG",
            TpoType::RcServo => "TPO_RCServo",
            TpoType::Stepper => "TPO_Stepper",
            TpoType::EncDial => "TPO_EncDial",
            TpoType::EncPos => "TPO_EncPos",
            TpoType::NeoPixel => "TPO_NeoPixel",
            TpoType::Serial => "TPO_Serial",
            TpoType::WebServer => "TPO_WebServer",
            TpoType::OpcUa => "TPO_OPCUA",
            TpoType::ModbusServer => "TPO_ModbusServer",
            TpoType::ModbusClient => "TPO_ModbusClient",
            TpoType::LogixClient => "TPO_LogixClient",
            TpoType::Csv => "TPO_CSV",
            TpoType::RtuMaster => "TPO_ModbusRTUMaster",
            TpoType::RtuSlave => "TPO_ModbusRTUSlave",
            TpoType::EtherNetIp => "TPO_EtherNetIP",
            TpoType::Profinet => "TPO_Profinet",
        }
    }

    pub fn from_fb(name: &str) -> Option<TpoType> {
        TpoType::ALL.into_iter().find(|t| t.fb_name().eq_ignore_ascii_case(name))
    }

    pub fn label(self) -> &'static str {
        match self {
            TpoType::Rfg => "Ramp function generator (RFG)",
            TpoType::RcServo => "RC servo",
            TpoType::Stepper => "Stepper motor",
            TpoType::EncDial => "Encoder, dial type",
            TpoType::EncPos => "Encoder, motor/machine position",
            TpoType::NeoPixel => "NeoPixel LED string",
            TpoType::Serial => "Serial communication (RS232)",
            TpoType::WebServer => "Web server",
            TpoType::OpcUa => "OPC UA server",
            TpoType::ModbusServer => "Modbus TCP server (slave)",
            TpoType::ModbusClient => "Modbus TCP client (master)",
            TpoType::LogixClient => "EtherNet/IP client for AB Logix tags",
            TpoType::Csv => "CSV files",
            TpoType::RtuMaster => "Modbus RTU master (serial)",
            TpoType::RtuSlave => "Modbus RTU slave (serial)",
            TpoType::EtherNetIp => "EtherNet/IP adapter",
            TpoType::Profinet => "PROFINET device",
        }
    }

    /// Base for new object names, e.g. "RFG" gives RFG_1.
    pub fn short_name(self) -> &'static str {
        match self {
            TpoType::Rfg => "RFG",
            TpoType::RcServo => "RCServo",
            TpoType::Stepper => "Stepper",
            TpoType::EncDial => "Dial",
            TpoType::EncPos => "EncPos",
            TpoType::NeoPixel => "Strip",
            TpoType::Serial => "Serial",
            TpoType::WebServer => "Web",
            TpoType::OpcUa => "OPCUA",
            TpoType::ModbusServer => "MBServer",
            TpoType::ModbusClient => "MBClient",
            TpoType::LogixClient => "Logix",
            TpoType::Csv => "CSV",
            TpoType::RtuMaster => "RTUMaster",
            TpoType::RtuSlave => "RTUSlave",
            TpoType::EtherNetIp => "EIPAdapter",
            TpoType::Profinet => "PNDevice",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            TpoType::Rfg => {
                "Ramps SP_Out towards the setpoint SP: at AccRate while moving away from 0, at DecRate while moving towards 0. \
                 When Run is off, SP_Out ramps down to 0. Use it for smooth speed setpoints."
            }
            TpoType::RcServo => {
                "Moves a hobby servo to Position at a limited speed and outputs the pulse width for a Servo output \
                 (50 Hz, MinPulse..MaxPulse µs). When Move is off, the servo holds its position."
            }
            TpoType::Stepper => {
                "Drives a stepper motor through a step/direction driver (A4988, DRV8825, TMC…) on a Stepper channel. \
                 Move goes to Position with ramps (Acc, Dec) and stops exactly on the step; Jog runs at JogSpeed; \
                 Home sets the position. The pulses are made outside the PLC scan, up to 50 kHz."
            }
            TpoType::EncDial => {
                "Turns a rotary encoder knob (such as a KY-040) into a value: each click steps Value by Step, \
                 between MinValue and MaxValue, stopping or wrapping at the ends."
            }
            TpoType::EncPos => {
                "Turns the count of an encoder on a motor or machine into a position and speed in units \
                 (mm, degrees, revolutions…). Home sets the position. Counting runs outside the PLC scan."
            }
            TpoType::NeoPixel => {
                "Drives a string of NeoPixel (WS2812B) LEDs on a NeoPixel channel: one colour, blinking, a bar graph, \
                 a running light, a rainbow, or each LED set by the program. The device sends the colours when they change."
            }
            TpoType::Serial => {
                "Exchanges telegrams of 1 to 50 words with another device over a serial port (RS232 through a level \
                 converter such as a MAX3232). Send sends the words of SendDB; good telegrams received are copied into \
                 RecvDB. Each telegram carries a checksum; bad ones are counted and dropped."
            }
            TpoType::WebServer => {
                "Serves a web page with the tags you list below, refreshed every second, so a phone or PC on the same \
                 network can watch the machine. Tags marked writable can be changed from the page while the PLC is in \
                 RUN, optionally behind a PIN. The same values are available as JSON at /api/tags. Plain HTTP: use it on \
                 a network you trust."
            }
            TpoType::OpcUa => {
                "Makes the tags you list below available to OPC UA clients: SCADA and HMI software, other PLCs, \
                 UaExpert or the pi_opcua_client test tool. Each tag is a variable ns=2;s=Tags.<name> that clients can \
                 read and subscribe to; writable ones can be changed while the PLC is in RUN and Enable is TRUE. \
                 Values follow the PLC every 50 ms. Raspberry Pi only (and the simulator)."
            }
            TpoType::ModbusServer => {
                "Lets Modbus TCP clients (SCADA, HMIs, other PLCs, gateways) read and write the PLC, as a Siemens \
                 MB_SERVER does: coils are the outputs %Q (coil 0 = %Q0.0), discrete inputs the inputs %I, input \
                 registers the input words %IW, and holding registers the words of HoldDB (or %MW). Requests are \
                 answered between two cycles; writes are taken in RUN while Enable is TRUE. Modbus has no login: use it \
                 on a network you trust. Raspberry Pi only (and the simulator)."
            }
            TpoType::ModbusClient => {
                "Reads and writes another Modbus TCP device (a drive, a meter, a remote I/O, another PLC), as a Siemens \
                 MB_CLIENT does. List the jobs below: each reads or writes coils or registers of the server to or from \
                 a tag or DB member. All jobs run one after the other every Interval ms (or once per rising edge of Req), \
                 while the PLC is in RUN and Enable is TRUE. Raspberry Pi only (and the simulator, which connects from \
                 this computer)."
            }
            TpoType::LogixClient => {
                "Reads and writes tags of an Allen-Bradley Logix controller (ControlLogix, CompactLogix) by name, over \
                 EtherNet/IP. List the jobs below: each reads or writes one tag, or part of an array, to or from a tag \
                 or DB member of this PLC. Nothing is configured in Studio 5000, but the tags' External Access must \
                 allow it. All jobs run one after the other every Interval ms (or once per rising edge of Req), while \
                 the PLC is in RUN and Enable is TRUE. Raspberry Pi only (and the simulator, which connects from this \
                 computer)."
            }
            TpoType::Csv => {
                "Writes records of a DB to CSV files on the device and reads them back: a log for a spreadsheet, or recipes \
                 from one. Each record is a row and each member of its data type a column. The program creates, appends \
                 to, overwrites, reads and deletes files; the work is done beside the scan, so watch Busy, Done and Error. \
                 Raspberry Pi only (and the simulator, which keeps its files on this computer)."
            }
            TpoType::RtuMaster => {
                "Reads and writes Modbus RTU slaves on an RS-485 or RS-232 line: drives, meters, remote I/O. Each job names \
                 the slave it is for, so one object serves the whole line; one that doesn't answer doesn't stop the others. \
                 The jobs run every Interval while the PLC is in RUN and Enable is TRUE. Raspberry Pi only, with a USB \
                 adapter or a transceiver that switches its direction by itself (and the simulator, with a serial port of \
                 this computer)."
            }
            TpoType::RtuSlave => {
                "Makes the PLC a Modbus RTU slave on an RS-485 or RS-232 line, for a master such as an HMI, a SCADA or \
                 another PLC. Coils are the outputs %Q, discrete inputs the inputs %I, input registers the input words %IW, \
                 and holding registers the words of a global DB, as with the Modbus TCP server. Raspberry Pi only, with a \
                 USB adapter or a transceiver that switches its direction by itself (and the simulator, with a serial port \
                 of this computer)."
            }
            TpoType::EtherNetIp => {
                "Makes the PLC a remote I/O device of an Allen-Bradley Logix controller, or of another EtherNet/IP scanner. The \
                 controller opens one I/O connection to it (in Studio 5000, a Generic Ethernet Module); then the bytes of \
                 SendDB go to it and its outputs into RecvDB, every few milliseconds (the RPI), without any program there. \
                 Raspberry Pi only (and the simulator, on this computer). To read and write a controller's tags by name \
                 instead, use TPO_LogixClient."
            }
            TpoType::Profinet => {
                "Makes the PLC a PROFINET IO device (an I-device) of another controller, such as a SIMATIC S7. The controller \
                 gets SendDB as its inputs and its outputs come into RecvDB, every few milliseconds, without any program \
                 there. The page exports the GSD file for its engineering tool. The PLC can control PROFINET devices of its \
                 own at the same time. It needs a vendor ID and a device ID of your own. Raspberry Pi only; the simulator \
                 has no PROFINET."
            }
        }
    }

    pub fn params(self) -> &'static [TpoParam] {
        match self {
            TpoType::Rfg => RFG_PARAMS,
            TpoType::RcServo => SERVO_PARAMS,
            TpoType::Stepper => STEPPER_PARAMS,
            TpoType::EncDial => DIAL_PARAMS,
            TpoType::EncPos => ENCPOS_PARAMS,
            TpoType::NeoPixel => NEO_PARAMS,
            TpoType::Serial => SERIAL_PARAMS,
            TpoType::WebServer => WEB_PARAMS,
            TpoType::OpcUa => OPCUA_PARAMS,
            TpoType::ModbusServer => MBSERVER_PARAMS,
            TpoType::ModbusClient => MBCLIENT_PARAMS,
            TpoType::LogixClient => LOGIX_PARAMS,
            TpoType::Csv => &[],
            TpoType::RtuMaster => RTU_MASTER_PARAMS,
            TpoType::RtuSlave => RTU_SLAVE_PARAMS,
            TpoType::EtherNetIp => ENIP_PARAMS,
            TpoType::Profinet => PNDEV_PARAMS,
        }
    }

    pub fn param(self, name: &str) -> Option<&'static TpoParam> {
        self.params().iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn inputs(self) -> &'static [TpoPin] {
        match self {
            TpoType::Rfg => RFG_INPUTS,
            TpoType::RcServo => SERVO_INPUTS,
            TpoType::Stepper => STEPPER_INPUTS,
            TpoType::EncDial => DIAL_INPUTS,
            TpoType::EncPos => ENCPOS_INPUTS,
            TpoType::NeoPixel => NEO_INPUTS,
            TpoType::Serial => SERIAL_INPUTS,
            TpoType::WebServer => WEB_INPUTS,
            TpoType::OpcUa => OPCUA_INPUTS,
            TpoType::ModbusServer => MBSERVER_INPUTS,
            TpoType::ModbusClient => MBCLIENT_INPUTS,
            TpoType::LogixClient => LOGIX_INPUTS,
            TpoType::Csv => CSV_INPUTS,
            TpoType::RtuMaster => RTU_MASTER_INPUTS,
            TpoType::RtuSlave => RTU_SLAVE_INPUTS,
            TpoType::EtherNetIp => ENIP_INPUTS,
            TpoType::Profinet => PNDEV_INPUTS,
        }
    }

    pub fn outputs(self) -> &'static [TpoPin] {
        match self {
            TpoType::Rfg => RFG_OUTPUTS,
            TpoType::RcServo => SERVO_OUTPUTS,
            TpoType::Stepper => STEPPER_OUTPUTS,
            TpoType::EncDial => DIAL_OUTPUTS,
            TpoType::EncPos => ENCPOS_OUTPUTS,
            TpoType::NeoPixel => NEO_OUTPUTS,
            TpoType::Serial => SERIAL_OUTPUTS,
            TpoType::WebServer => WEB_OUTPUTS,
            TpoType::OpcUa => OPCUA_OUTPUTS,
            TpoType::ModbusServer => MBSERVER_OUTPUTS,
            TpoType::ModbusClient => MBCLIENT_OUTPUTS,
            TpoType::LogixClient => LOGIX_OUTPUTS,
            TpoType::Csv => CSV_OUTPUTS,
            TpoType::RtuMaster => RTU_MASTER_OUTPUTS,
            TpoType::RtuSlave => RTU_SLAVE_OUTPUTS,
            TpoType::EtherNetIp => ENIP_OUTPUTS,
            TpoType::Profinet => PNDEV_OUTPUTS,
        }
    }

    /// Its DB holds Modbus settings: a server or serial port, and jobs.
    pub fn modbus_settings(self) -> bool {
        matches!(self, TpoType::ModbusClient | TpoType::RtuMaster | TpoType::RtuSlave)
    }

    /// The input driven by ladder power flow.
    pub fn power_input(self) -> &'static str {
        match self {
            TpoType::Rfg => "Run",
            TpoType::RcServo | TpoType::Stepper => "Move",
            TpoType::EncDial
            | TpoType::EncPos
            | TpoType::NeoPixel
            | TpoType::Serial
            | TpoType::WebServer
            | TpoType::OpcUa
            | TpoType::ModbusServer
            | TpoType::ModbusClient
            | TpoType::LogixClient
            | TpoType::RtuMaster
            | TpoType::RtuSlave
            | TpoType::EtherNetIp
            | TpoType::Profinet => "Enable",
            TpoType::Csv => "Req",
        }
    }

    /// The output that continues ladder power flow.
    pub fn power_output(self) -> &'static str {
        match self {
            TpoType::Rfg => "At_SP",
            TpoType::RcServo | TpoType::Stepper => "InPos",
            TpoType::EncDial => "Changed",
            TpoType::EncPos => "Homed",
            TpoType::NeoPixel => "Active",
            TpoType::Serial => "Valid",
            TpoType::WebServer | TpoType::OpcUa | TpoType::ModbusServer | TpoType::RtuSlave => "Active",
            TpoType::ModbusClient | TpoType::LogixClient | TpoType::EtherNetIp | TpoType::Profinet => "Connected",
            TpoType::Csv => "Done",
            TpoType::RtuMaster => "PortOpen",
        }
    }

    /// An example call in ST.
    pub fn st_example(self, instance: &str) -> String {
        match self {
            TpoType::Rfg => format!(
                "\"{instance}\"(SP := \"Speed_SP\", Run := \"Motor\", Disable := FALSE,\n    SP_Out => \"Speed_Ramped\", At_SP => \"At_Speed\");"
            ),
            TpoType::RcServo => {
                format!("\"{instance}\"(Move := TRUE, Position := \"Angle_SP\",\n    Pulse => \"Servo_1\", InPos => \"Servo_InPos\");")
            }
            TpoType::Stepper => format!(
                "\"{instance}\"(Move := \"Go\", Position := \"Pos_SP\", ActSteps := \"Stepper_pos\",\n    Target => \"Stepper_target\", Speed => \"Stepper_speed\", InPos => \"In_Position\");"
            ),
            TpoType::EncDial => format!("\"{instance}\"(Enable := TRUE, Count := \"Knob\",\n    Value => \"Setpoint\");"),
            TpoType::EncPos => format!("\"{instance}\"(Enable := TRUE, Home := \"Home_Switch\", Count := \"Encoder\",\n    Position => \"Act_Pos\", Velocity => \"Act_Speed\");"),
            TpoType::NeoPixel => format!(
                "// A green bar graph of the level, on a dim blue background:\n\"{instance}\"(Enable := TRUE, Mode := 3, Value := \"Level_pct\",\n    Color := 16#00FF00, Color2 := 16#000010);\n// Or set LEDs one by one (#i: an Int in Temp):\nFOR #i := 0 TO 7 DO\n    \"{instance}\"(Enable := TRUE, Mode := 6, Index := #i, Color := 16#FF8000, Set := TRUE);\nEND_FOR;"
            ),
            TpoType::Serial => format!(
                "// Send every second; the answer lands in RecvDB:\n\"{instance}\"(Enable := TRUE, Send := \"_Clock_1s\",\n    Valid => \"Link_OK\", BadCount => \"Link_Errors\");"
            ),
            TpoType::WebServer => format!("\"{instance}\"(Enable := TRUE, Active => \"Web_OK\");"),
            TpoType::OpcUa => format!("\"{instance}\"(Enable := TRUE, Active => \"OPCUA_OK\");"),
            TpoType::ModbusServer => format!("\"{instance}\"(Enable := TRUE, Active => \"Modbus_OK\", Written => \"New_Setpoints\");"),
            TpoType::ModbusClient => format!(
                "// Runs the jobs every Interval ms; Error and Status say why a round failed:\n\"{instance}\"(Enable := TRUE, Connected => \"Drive_Online\",\n    Error => \"Drive_Comm_Error\", Status => \"Drive_Comm_Status\");"
            ),
            TpoType::LogixClient => format!(
                "// Runs the jobs every Interval ms; FailedJob and Status say what went wrong:\n\"{instance}\"(Enable := TRUE, Connected => \"AB_Online\",\n    Error => \"AB_Comm_Error\", Status => \"AB_Comm_Status\", FailedJob => \"AB_Failed_Job\");"
            ),
            TpoType::RtuMaster => format!(
                "// Runs the jobs every Interval ms; FailedJob and Status say what went wrong:\n\"{instance}\"(Enable := TRUE, Error => \"Line_Error\",\n    Status => \"Line_Status\", FailedJob => \"Line_Failed_Job\");"
            ),
            TpoType::RtuSlave => format!("\"{instance}\"(Enable := TRUE, Active => \"RTU_OK\", Written => \"New_Setpoints\");"),
            TpoType::EtherNetIp => format!("\"{instance}\"(Enable := TRUE, Connected => \"AB_Online\", Run => \"AB_Running\");"),
            TpoType::Profinet => format!("\"{instance}\"(Enable := TRUE, Connected => \"PN_Online\", Run => \"PN_Running\");"),
            TpoType::Csv => format!(
                "// Adds the records to the file every second; Status says why it failed:\n\"{instance}\"(Req := \"_Clock_1s\", Mode := 2,\n    Error => \"Log_Error\", Status => \"Log_Status\");"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for t in TpoType::ALL {
            assert_eq!(TpoType::from_fb(t.fb_name()), Some(t));
            assert_eq!(TpoType::from_fb(&t.fb_name().to_uppercase()), Some(t));
            assert!(t.inputs().iter().any(|p| p.name == t.power_input()));
            assert!(t.outputs().iter().any(|p| p.name == t.power_output()));
        }
        assert_eq!(TpoType::from_fb("TON"), None);
    }
}
