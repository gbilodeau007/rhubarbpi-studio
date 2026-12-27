//! Requests from the IDE and responses from the device.

use alloc::string::String;
use alloc::vec::Vec;
use plc_vm::image::{ty_code, ty_from_code, ImageError, Reader, Writer};
use plc_vm::Ty;

/// Bumped when messages change incompatibly.
pub const PROTOCOL_VERSION: u16 = 2;
/// Most values one trend sample can hold.
pub const MAX_SAMPLE_POINTS: usize = 8;
/// Download chunk size; fits easily in a frame.
pub const CHUNK: usize = 2048;

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Hello,
    Status,
    /// STOP → RUN. `warm` keeps retentive data.
    Start { warm: bool },
    Stop,
    /// Starts a download of `size` bytes. The PLC keeps running the old program.
    DownloadBegin { size: u32 },
    DownloadChunk { offset: u32, data: Vec<u8> },
    /// Checks, stores and loads the downloaded image. The PLC is left in STOP.
    DownloadEnd,
    /// Removes the stored program.
    Erase,
    /// Reads VM memory (byte address).
    Read { addr: u32, len: u16 },
    /// Writes VM memory (byte address).
    Write { addr: u32, data: Vec<u8> },
    /// Ladder power-flow trace slots, one byte each.
    ReadTraces,
    /// Last instance address (bit address, u32) of each function.
    ReadInstances,
    /// Writes one typed value at a bit address (a watch table "modify").
    WriteValue { addr: u32, ty: Ty, value: u64 },
    /// Starts recording these values after every cycle (bit address, type); an empty
    /// list stops recording. Clears earlier samples.
    SampleConfig { points: Vec<(u32, Ty)> },
    /// Recorded samples numbered `from` and later.
    ReadSamples { from: u32 },
    /// Tells the device the date and time (Unix time, UTC, ms), for the date and time
    /// system tags of a device that can't get it from the network.
    SetClock { unix_ms: u64 },
    /// Restarts a Pico into its USB bootloader (the RPI-RP2 drive), to copy new
    /// firmware onto it. The answer comes first.
    Bootloader,
    /// Starts sending a new runtime program of `size` bytes (Raspberry Pi).
    FirmwareBegin { size: u32 },
    FirmwareChunk { offset: u32, data: Vec<u8> },
    /// Checks and installs the new runtime; after the answer the runtime restarts
    /// into it. The stored PLC program stays.
    FirmwareEnd,
    /// The state of each Profinet IO device of the loaded program (runtime 0.9.1 or
    /// newer; older ones answer "bad request").
    ProfinetStatus,
    /// Starts sending the project the loaded program was made from, for the device to
    /// keep (Raspberry Pi, runtime 0.14 or newer; older ones answer "bad request").
    SourceBegin { size: u32 },
    SourceChunk { offset: u32, data: Vec<u8> },
    /// Stores it with the program that has this checksum, which must be the loaded one.
    SourceEnd { program: u32 },
    /// Reads the stored project from `offset`; answered with [`Response::Source`].
    ReadSource { offset: u32 },
}

/// What a Profinet IO device is doing, as [`PnDeviceStatus::state`].
pub mod pn_state {
    pub const OFFLINE: u8 = 0;
    pub const RESOLVING: u8 = 1;
    pub const CONNECTING: u8 = 2;
    pub const PARAMETERIZING: u8 = 3;
    pub const WAITING_APP_READY: u8 = 4;
    pub const RUNNING: u8 = 5;
    pub const ERROR: u8 = 6;

    pub fn label(state: u8) -> &'static str {
        match state {
            OFFLINE => "offline",
            RESOLVING => "finding the device",
            CONNECTING => "connecting",
            PARAMETERIZING => "writing parameters",
            WAITING_APP_READY => "waiting for the device",
            RUNNING => "running",
            ERROR => "error",
            _ => "unknown",
        }
    }
}

/// One Profinet IO device, in the order of the program's configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct PnDeviceStatus {
    pub station_name: String,
    /// A [`pn_state`] value.
    pub state: u8,
    /// Why it is in error or offline (empty when not known).
    pub detail: String,
    /// Whether every input submodule's data is marked good (only meaningful running).
    pub inputs_good: bool,
    /// Cyclic frames received and sent since the connection was made.
    pub rx_frames: u32,
    pub tx_frames: u32,
}

/// Values recorded at the end of one PLC cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// Device clock, ms.
    pub t_ms: u32,
    pub values: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Samples {
    /// Number of the first sample returned; more than the `from` asked for when
    /// older samples were already dropped.
    pub first: u32,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProgramInfo {
    pub name: String,
    /// Checksum of the image; tells whether the device runs the same build.
    pub id: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    pub protocol: u16,
    /// e.g. "RhubarbPi Studio runtime 0.1.0 for Raspberry Pi"
    pub runtime: String,
    /// 0 = Raspberry Pi, 1 = Pico.
    pub family: u8,
    pub max_image: u32,
    pub max_mem: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlcState {
    NoProgram,
    Stop,
    Run,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FaultInfo {
    pub text: String,
    pub pc: u32,
    pub func: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub state: PlcState,
    pub program: Option<ProgramInfo>,
    pub fault: Option<FaultInfo>,
    pub cycle_count: u64,
    pub overruns: u64,
    /// Duration of the last cycle and the longest since start, in µs.
    pub cycle_us: u32,
    pub max_cycle_us: u32,
    pub uptime_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    Ok,
    Error(String),
    Info(DeviceInfo),
    Status(Status),
    Data(Vec<u8>),
    Samples(Samples),
    /// Profinet IO devices (empty when the program has none).
    Profinet(Vec<PnDeviceStatus>),
    /// A piece of the stored project, its full size (0: none is stored) and the checksum
    /// of the program it belongs to.
    Source { program: u32, size: u32, data: Vec<u8> },
}

fn opt_str(w: &mut Writer, s: Option<&str>) {
    match s {
        Some(s) => {
            w.u8(1);
            w.str(s);
        }
        None => w.u8(0),
    }
}

impl Request {
    pub fn encode(&self, seq: u16) -> Vec<u8> {
        let mut w = Writer::new();
        w.u16(seq);
        match self {
            Request::Hello => w.u8(0),
            Request::Status => w.u8(1),
            Request::Start { warm } => {
                w.u8(2);
                w.u8(*warm as u8);
            }
            Request::Stop => w.u8(3),
            Request::DownloadBegin { size } => {
                w.u8(4);
                w.u32(*size);
            }
            Request::DownloadChunk { offset, data } => {
                w.u8(5);
                w.u32(*offset);
                w.bytes(data);
            }
            Request::DownloadEnd => w.u8(6),
            Request::Erase => w.u8(7),
            Request::Read { addr, len } => {
                w.u8(8);
                w.u32(*addr);
                w.u16(*len);
            }
            Request::Write { addr, data } => {
                w.u8(9);
                w.u32(*addr);
                w.bytes(data);
            }
            Request::ReadTraces => w.u8(10),
            Request::ReadInstances => w.u8(11),
            Request::WriteValue { addr, ty, value } => {
                w.u8(12);
                w.u32(*addr);
                w.u8(ty_code(*ty));
                w.u64(*value);
            }
            Request::SampleConfig { points } => {
                w.u8(13);
                w.u8(points.len() as u8);
                for (a, t) in points {
                    w.u32(*a);
                    w.u8(ty_code(*t));
                }
            }
            Request::ReadSamples { from } => {
                w.u8(14);
                w.u32(*from);
            }
            Request::SetClock { unix_ms } => {
                w.u8(15);
                w.u64(*unix_ms);
            }
            Request::Bootloader => w.u8(16),
            Request::FirmwareBegin { size } => {
                w.u8(17);
                w.u32(*size);
            }
            Request::FirmwareChunk { offset, data } => {
                w.u8(18);
                w.u32(*offset);
                w.bytes(data);
            }
            Request::FirmwareEnd => w.u8(19),
            Request::ProfinetStatus => w.u8(20),
            Request::SourceBegin { size } => {
                w.u8(21);
                w.u32(*size);
            }
            Request::SourceChunk { offset, data } => {
                w.u8(22);
                w.u32(*offset);
                w.bytes(data);
            }
            Request::SourceEnd { program } => {
                w.u8(23);
                w.u32(*program);
            }
            Request::ReadSource { offset } => {
                w.u8(24);
                w.u32(*offset);
            }
        }
        w.buf
    }

    pub fn decode(data: &[u8]) -> Result<(u16, Request), ImageError> {
        let mut r = Reader::new(data);
        let seq = r.u16()?;
        let req = match r.u8()? {
            0 => Request::Hello,
            1 => Request::Status,
            2 => Request::Start { warm: r.u8()? != 0 },
            3 => Request::Stop,
            4 => Request::DownloadBegin { size: r.u32()? },
            5 => Request::DownloadChunk { offset: r.u32()?, data: r.bytes()?.to_vec() },
            6 => Request::DownloadEnd,
            7 => Request::Erase,
            8 => Request::Read { addr: r.u32()?, len: r.u16()? },
            9 => Request::Write { addr: r.u32()?, data: r.bytes()?.to_vec() },
            10 => Request::ReadTraces,
            11 => Request::ReadInstances,
            12 => Request::WriteValue { addr: r.u32()?, ty: ty_from_code(r.u8()?).ok_or(ImageError::BadValue("type"))?, value: r.u64()? },
            13 => {
                let n = r.u8()? as usize;
                if n > MAX_SAMPLE_POINTS {
                    return Err(ImageError::BadValue("sample points"));
                }
                let mut points = Vec::with_capacity(n);
                for _ in 0..n {
                    points.push((r.u32()?, ty_from_code(r.u8()?).ok_or(ImageError::BadValue("type"))?));
                }
                Request::SampleConfig { points }
            }
            14 => Request::ReadSamples { from: r.u32()? },
            15 => Request::SetClock { unix_ms: r.u64()? },
            16 => Request::Bootloader,
            17 => Request::FirmwareBegin { size: r.u32()? },
            18 => Request::FirmwareChunk { offset: r.u32()?, data: r.bytes()?.to_vec() },
            19 => Request::FirmwareEnd,
            20 => Request::ProfinetStatus,
            21 => Request::SourceBegin { size: r.u32()? },
            22 => Request::SourceChunk { offset: r.u32()?, data: r.bytes()?.to_vec() },
            23 => Request::SourceEnd { program: r.u32()? },
            24 => Request::ReadSource { offset: r.u32()? },
            _ => return Err(ImageError::BadValue("request")),
        };
        Ok((seq, req))
    }
}

impl Response {
    pub fn encode(&self, seq: u16) -> Vec<u8> {
        let mut w = Writer::new();
        w.u16(seq);
        match self {
            Response::Ok => w.u8(0),
            Response::Error(e) => {
                w.u8(1);
                w.str(e);
            }
            Response::Info(i) => {
                w.u8(2);
                w.u16(i.protocol);
                w.str(&i.runtime);
                w.u8(i.family);
                w.u32(i.max_image);
                w.u32(i.max_mem);
            }
            Response::Status(s) => {
                w.u8(3);
                w.u8(match s.state {
                    PlcState::NoProgram => 0,
                    PlcState::Stop => 1,
                    PlcState::Run => 2,
                });
                match &s.program {
                    Some(p) => {
                        w.u8(1);
                        w.str(&p.name);
                        w.u32(p.id);
                    }
                    None => w.u8(0),
                }
                opt_str(&mut w, s.fault.as_ref().map(|f| f.text.as_str()));
                if let Some(f) = &s.fault {
                    w.u32(f.pc);
                    w.u16(f.func);
                }
                w.u64(s.cycle_count);
                w.u64(s.overruns);
                w.u32(s.cycle_us);
                w.u32(s.max_cycle_us);
                w.u64(s.uptime_ms);
            }
            Response::Data(d) => {
                w.u8(4);
                w.bytes(d);
            }
            Response::Samples(s) => {
                w.u8(5);
                w.u32(s.first);
                w.u16(s.samples.len() as u16);
                w.u8(s.samples.first().map_or(0, |x| x.values.len()) as u8);
                for x in &s.samples {
                    w.u32(x.t_ms);
                    for v in &x.values {
                        w.u64(*v);
                    }
                }
            }
            Response::Profinet(list) => {
                w.u8(6);
                w.u8(list.len() as u8);
                for d in list {
                    w.str(&d.station_name);
                    w.u8(d.state);
                    w.str(&d.detail);
                    w.u8(d.inputs_good as u8);
                    w.u32(d.rx_frames);
                    w.u32(d.tx_frames);
                }
            }
            Response::Source { program, size, data } => {
                w.u8(7);
                w.u32(*program);
                w.u32(*size);
                w.bytes(data);
            }
        }
        w.buf
    }

    pub fn decode(data: &[u8]) -> Result<(u16, Response), ImageError> {
        let mut r = Reader::new(data);
        let seq = r.u16()?;
        let resp = match r.u8()? {
            0 => Response::Ok,
            1 => Response::Error(r.str()?),
            2 => Response::Info(DeviceInfo { protocol: r.u16()?, runtime: r.str()?, family: r.u8()?, max_image: r.u32()?, max_mem: r.u32()? }),
            3 => {
                let state = match r.u8()? {
                    0 => PlcState::NoProgram,
                    1 => PlcState::Stop,
                    2 => PlcState::Run,
                    _ => return Err(ImageError::BadValue("state")),
                };
                let program = if r.u8()? == 1 { Some(ProgramInfo { name: r.str()?, id: r.u32()? }) } else { None };
                let fault = if r.u8()? == 1 { Some(FaultInfo { text: r.str()?, pc: r.u32()?, func: r.u16()? }) } else { None };
                Response::Status(Status {
                    state,
                    program,
                    fault,
                    cycle_count: r.u64()?,
                    overruns: r.u64()?,
                    cycle_us: r.u32()?,
                    max_cycle_us: r.u32()?,
                    uptime_ms: r.u64()?,
                })
            }
            4 => Response::Data(r.bytes()?.to_vec()),
            5 => {
                let first = r.u32()?;
                let (n, width) = (r.u16()? as usize, r.u8()? as usize);
                let mut samples = Vec::with_capacity(n);
                for _ in 0..n {
                    let t_ms = r.u32()?;
                    let mut values = Vec::with_capacity(width);
                    for _ in 0..width {
                        values.push(r.u64()?);
                    }
                    samples.push(Sample { t_ms, values });
                }
                Response::Samples(Samples { first, samples })
            }
            6 => {
                let n = r.u8()? as usize;
                let mut list = Vec::with_capacity(n);
                for _ in 0..n {
                    list.push(PnDeviceStatus {
                        station_name: r.str()?,
                        state: r.u8()?,
                        detail: r.str()?,
                        inputs_good: r.u8()? != 0,
                        rx_frames: r.u32()?,
                        tx_frames: r.u32()?,
                    });
                }
                Response::Profinet(list)
            }
            7 => Response::Source { program: r.u32()?, size: r.u32()?, data: r.bytes()?.to_vec() },
            _ => return Err(ImageError::BadValue("response")),
        };
        Ok((seq, resp))
    }
}
