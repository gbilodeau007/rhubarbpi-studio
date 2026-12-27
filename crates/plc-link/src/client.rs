//! The IDE side: requests over any byte stream (TCP socket or serial port).

use crate::frame::{encode, Decoder};
use crate::msg::*;
use std::io::{self, Read, Write};
use std::format;
use std::string::{String, ToString};
use std::time::{Duration, Instant};
use std::vec::Vec;

pub struct Client<T: Read + Write> {
    io: T,
    seq: u16,
    dec: Decoder,
    /// How long to wait for an answer.
    pub timeout: Duration,
}

fn other(msg: impl Into<String>) -> io::Error {
    io::Error::other(msg.into())
}

impl<T: Read + Write> Client<T> {
    /// The stream should have a short read timeout (reads may return `TimedOut` or
    /// `WouldBlock`); the client retries until `timeout`.
    pub fn new(io: T) -> Self {
        Client { io, seq: 0, dec: Decoder::new(), timeout: Duration::from_secs(3) }
    }

    pub fn io_mut(&mut self) -> &mut T {
        &mut self.io
    }

    pub fn call(&mut self, req: &Request) -> io::Result<Response> {
        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        self.io.write_all(&encode(&req.encode(seq)))?;
        self.io.flush()?;
        let deadline = Instant::now() + self.timeout;
        let mut buf = [0u8; 512];
        loop {
            if Instant::now() > deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the device did not answer"));
            }
            let n = match self.io.read(&mut buf) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the device closed the connection")),
                Ok(n) => n,
                Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => continue,
                Err(e) => return Err(e),
            };
            for &b in &buf[..n] {
                if let Some(payload) = self.dec.push(b) {
                    match Response::decode(&payload) {
                        Ok((s, r)) if s == seq => return Ok(r),
                        Ok(_) => {} // a late answer to an earlier request
                        Err(e) => return Err(other(format!("bad answer: {e}"))),
                    }
                }
            }
        }
    }

    /// A call whose only good answer is `Ok`.
    pub fn ok(&mut self, req: &Request) -> io::Result<()> {
        match self.call(req)? {
            Response::Ok => Ok(()),
            Response::Error(e) => Err(other(e)),
            r => Err(other(format!("unexpected answer {r:?}"))),
        }
    }

    pub fn hello(&mut self) -> io::Result<DeviceInfo> {
        match self.call(&Request::Hello)? {
            Response::Info(i) if i.protocol == PROTOCOL_VERSION => Ok(i),
            Response::Info(i) => Err(other(format!("the device speaks protocol {}, the IDE {}; update the runtime", i.protocol, PROTOCOL_VERSION))),
            r => Err(other(format!("unexpected answer {r:?}"))),
        }
    }

    pub fn status(&mut self) -> io::Result<Status> {
        match self.call(&Request::Status)? {
            Response::Status(s) => Ok(s),
            Response::Error(e) => Err(other(e)),
            r => Err(other(format!("unexpected answer {r:?}"))),
        }
    }

    pub fn data(&mut self, req: &Request) -> io::Result<Vec<u8>> {
        match self.call(req)? {
            Response::Data(d) => Ok(d),
            Response::Error(e) => Err(other(e)),
            r => Err(other(format!("unexpected answer {r:?}"))),
        }
    }

    /// The Profinet IO devices' states. The inner error is the device's answer when
    /// its runtime does not report them (older than 0.9.1); only ask runtimes 0.4.0 or
    /// newer, as older ones don't answer requests they don't know.
    pub fn profinet_status(&mut self) -> io::Result<Result<Vec<PnDeviceStatus>, String>> {
        match self.call(&Request::ProfinetStatus)? {
            Response::Profinet(list) => Ok(Ok(list)),
            Response::Error(e) => Ok(Err(e)),
            r => Err(other(format!("unexpected answer {r:?}"))),
        }
    }

    /// Sends an image; the device checks, stores and loads it, and stays in STOP.
    pub fn download(&mut self, image: &[u8], mut progress: impl FnMut(usize, usize)) -> io::Result<()> {
        self.ok(&Request::DownloadBegin { size: image.len() as u32 })?;
        for (i, chunk) in image.chunks(CHUNK).enumerate() {
            self.ok(&Request::DownloadChunk { offset: (i * CHUNK) as u32, data: chunk.to_vec() })?;
            progress((i * CHUNK + chunk.len()).min(image.len()), image.len());
        }
        let t = self.timeout;
        // Writing flash on a Pico can take a moment.
        self.timeout = t.max(Duration::from_secs(10));
        let r = self.ok(&Request::DownloadEnd);
        self.timeout = t;
        r.map_err(|e| other(e.to_string()))
    }

    /// Gives the device the project its loaded program was made from, to keep. The inner
    /// error is the device's answer when it doesn't: a Pico, or a runtime older than 0.15.
    /// Only ask runtimes 0.4.0 or newer, as with [`Client::profinet_status`].
    pub fn store_source(&mut self, program: u32, source: &[u8]) -> io::Result<Result<(), String>> {
        let mut step = |req: Request| match self.call(&req)? {
            Response::Ok => Ok(Ok(())),
            Response::Error(e) => Ok(Err(e)),
            r => Err(other(format!("unexpected answer {r:?}"))),
        };
        if let Err(e) = step(Request::SourceBegin { size: source.len() as u32 })? {
            return Ok(Err(e));
        }
        for (i, chunk) in source.chunks(CHUNK).enumerate() {
            if let Err(e) = step(Request::SourceChunk { offset: (i * CHUNK) as u32, data: chunk.to_vec() })? {
                return Ok(Err(e));
            }
        }
        step(Request::SourceEnd { program })
    }

    /// Reads the project stored on the device; None if it has none for its program.
    pub fn read_source(&mut self, mut progress: impl FnMut(usize, usize)) -> io::Result<Option<Vec<u8>>> {
        let mut source: Vec<u8> = Vec::new();
        let mut first = None;
        loop {
            match self.call(&Request::ReadSource { offset: source.len() as u32 })? {
                Response::Source { size: 0, .. } if first.is_none() => return Ok(None),
                Response::Source { program, size, data } => {
                    if *first.get_or_insert((program, size)) != (program, size) || data.is_empty() {
                        return Err(other("the program on the device changed meanwhile; try again"));
                    }
                    source.extend(data);
                    progress(source.len(), size as usize);
                    if source.len() >= size as usize {
                        return Ok(Some(source));
                    }
                }
                Response::Error(e) => return Err(other(e)),
                r => return Err(other(format!("unexpected answer {r:?}"))),
            }
        }
    }

    /// Sends a new runtime program (Raspberry Pi). The device checks and installs it,
    /// then restarts into it once it has answered.
    pub fn firmware(&mut self, program: &[u8], mut progress: impl FnMut(usize, usize)) -> io::Result<()> {
        self.ok(&Request::FirmwareBegin { size: program.len() as u32 })?;
        for (i, chunk) in program.chunks(CHUNK).enumerate() {
            self.ok(&Request::FirmwareChunk { offset: (i * CHUNK) as u32, data: chunk.to_vec() })?;
            progress((i * CHUNK + chunk.len()).min(program.len()), program.len());
        }
        let t = self.timeout;
        // Writing a few MB to an SD card can take a while.
        self.timeout = t.max(Duration::from_secs(30));
        let r = self.ok(&Request::FirmwareEnd);
        self.timeout = t;
        r.map_err(|e| other(e.to_string()))
    }
}
