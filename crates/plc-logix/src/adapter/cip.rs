//! What the adapter answers: encapsulation commands, the Identity and Assembly objects,
//! and the Connection Manager, which opens and closes the I/O connection. No sockets
//! here, so all of it can be tested with bytes.

use plc_vm::enip::{Net, Received, Settings};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

/// UDP port of cyclic data.
pub const IO_PORT: u16 = 2222;
/// Shortest and longest packet interval taken.
const RPI_US: std::ops::RangeInclusive<u32> = 2_000..=3_200_000;
/// A new connection gets this long for its first packet, when its timeout is shorter.
const FIRST_PACKET: Duration = Duration::from_secs(10);
/// The output point of a connection that only takes our data, as Logix modules use it.
const INPUT_ONLY: u16 = 198;
/// Most connections: the owner, and others that only listen.
const MAX_CONNECTIONS: usize = 5;

/// Who the device says it is. The vendor is a setting: see `Settings`.
#[derive(Debug, Clone)]
pub struct Identity {
    pub serial: u32,
    pub name: String,
    /// Major and minor.
    pub revision: (u8, u8),
}

/// A communications adapter.
const DEVICE_TYPE: u16 = 12;
const PRODUCT_CODE: u16 = 1;

/// The controller ended its session: close the TCP connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HangUp;

/// What tells connections apart: serial number, originator's vendor and serial number.
type Triad = [u8; 8];

/// An open I/O connection.
#[derive(Debug, Clone)]
pub struct Io {
    triad: Triad,
    /// Its id in the packets from the controller, and in ours.
    pub from_id: u32,
    pub to_id: u32,
    pub controller: Ipv4Addr,
    /// Where our packets go.
    pub to: SocketAddrV4,
    /// It may write; others only listen.
    pub owner: bool,
    /// Its packets start with the Run/Idle word.
    header: bool,
    pub interval: Duration,
    timeout: Duration,
    pub deadline: Instant,
    pub next_send: Instant,
    /// Counters of our packets.
    sequence: u32,
    /// Counter of the last packet taken.
    last: Option<u32>,
    run: bool,
}

pub struct Adapter {
    pub identity: Identity,
    /// UDP port we get data on.
    pub io_port: u16,
    /// Bytes from the controller.
    recv_len: usize,
    /// The PLC takes part: in RUN with Enable. Its settings and its data.
    plc: Option<(Settings, Vec<u8>)>,
    pub connections: Vec<Io>,
    received: Received,
    /// The controller's data as last received.
    recv_image: Vec<u8>,
    error: u32,
    opened: i32,
    next_id: u32,
    sessions: u32,
}

/// Reads little-endian values from a message.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

/// A path: what it names.
#[derive(Debug, Default, PartialEq, Eq)]
struct Path {
    class: Option<u16>,
    instance: Option<u16>,
    attribute: Option<u16>,
    /// Connection points: from the controller, to the controller.
    points: Vec<u16>,
    /// Vendor, device type, product code, major revision (bit 7: a compatible one will do), minor.
    key: Option<(u16, u16, u16, u8, u8)>,
    /// Bytes of configuration data.
    config: usize,
}

fn parse_path(p: &[u8]) -> Option<Path> {
    let mut r = Reader(p);
    let mut out = Path::default();
    while !r.0.is_empty() {
        let s = r.u8()?;
        match s {
            0x34 => {
                if r.u8()? != 4 {
                    return None;
                }
                out.key = Some((r.u16()?, r.u16()?, r.u16()?, r.u8()?, r.u8()?));
            }
            0x80 => {
                let words = r.u8()? as usize;
                r.take(2 * words)?;
                out.config += 2 * words;
            }
            0x20..=0x33 if s & 3 <= 1 => {
                let v = if s & 3 == 0 {
                    r.u8()? as u16
                } else {
                    r.u8()?;
                    r.u16()?
                };
                match s & 0xFC {
                    0x20 => out.class = Some(v),
                    0x24 => out.instance = Some(v),
                    0x2C => out.points.push(v),
                    0x30 => out.attribute = Some(v),
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// General status codes.
const CONNECTION_FAILURE: u8 = 1;
const PATH_SEGMENT_ERROR: u8 = 4;
const PATH_UNKNOWN: u8 = 5;
const SERVICE_NOT_SUPPORTED: u8 = 8;
const NOT_SETTABLE: u8 = 0x0E;
const NOT_ENOUGH_DATA: u8 = 0x13;
const ATTRIBUTE_NOT_SUPPORTED: u8 = 0x14;

/// Extended status codes of a refused connection.
pub mod refused {
    pub const DUPLICATE: u16 = 0x0100;
    pub const TRANSPORT_CLASS: u16 = 0x0103;
    pub const OWNED: u16 = 0x0106;
    pub const NOT_FOUND: u16 = 0x0107;
    pub const CONNECTION_TYPE: u16 = 0x0108;
    pub const NOT_READY: u16 = 0x0110;
    pub const RPI: u16 = 0x0111;
    pub const TOO_MANY: u16 = 0x0113;
    pub const VENDOR_OR_PRODUCT: u16 = 0x0114;
    pub const DEVICE_TYPE: u16 = 0x0115;
    pub const REVISION: u16 = 0x0116;
    pub const CONFIG_SIZE: u16 = 0x0126;
    pub const FROM_SIZE: u16 = 0x0127;
    pub const TO_SIZE: u16 = 0x0128;
    pub const FROM_INSTANCE: u16 = 0x012A;
    pub const TO_INSTANCE: u16 = 0x012B;
}

fn reply(service: u8, status: u8, data: &[u8]) -> Vec<u8> {
    let mut a = vec![service | 0x80, 0, status, 0];
    a.extend_from_slice(data);
    a
}

/// A socket address, as items carry it: big endian.
fn socket_item(kind: u16, a: SocketAddrV4) -> Vec<u8> {
    let mut d = Vec::new();
    d.extend_from_slice(&kind.to_le_bytes());
    d.extend_from_slice(&16u16.to_le_bytes());
    d.extend_from_slice(&socket_address(a));
    d
}

fn socket_address(a: SocketAddrV4) -> [u8; 16] {
    let mut d = [0; 16];
    d[1] = 2;
    d[2..4].copy_from_slice(&a.port().to_be_bytes());
    d[4..8].copy_from_slice(&a.ip().octets());
    d
}

/// One direction of a connection, from its parameter word.
struct Direction {
    size: usize,
    /// 1 multicast, 2 point to point.
    kind: u8,
}

/// The peers of a request: the controller, and the address it reached us at.
#[derive(Debug, Clone, Copy)]
pub struct Peers {
    pub controller: Ipv4Addr,
    pub own: Ipv4Addr,
}

impl Adapter {
    pub fn new(identity: Identity, recv_bytes: usize, io_port: u16) -> Adapter {
        // Ids of connections from before a restart must not be taken for new ones.
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u32);
        Adapter {
            identity,
            io_port,
            recv_len: recv_bytes,
            plc: None,
            connections: Vec::new(),
            received: Received::Nothing,
            recv_image: vec![0; recv_bytes],
            error: 0,
            opened: 0,
            next_id: seed << 8,
            sessions: 0,
        }
    }

    /// The state for the block, and what came since the last call.
    pub fn take(&mut self) -> (Net, Received) {
        let owner = self.connections.iter().find(|c| c.owner).or(self.connections.first());
        let net = Net {
            up: true,
            connected: owner.is_some(),
            run: owner.is_some_and(|c| c.run),
            error: self.error,
            peer: owner.map_or(0, |c| c.controller.into()),
            opened: self.opened,
        };
        (net, std::mem::take(&mut self.received))
    }

    /// The PLC's settings and data; None: it is in STOP or disabled. Then the connections
    /// end, for the controller to see that the data is no longer alive.
    pub fn put(&mut self, plc: Option<(Settings, Vec<u8>)>) {
        let changed = match (&plc, &self.plc) {
            (Some((a, _)), Some((b, _))) => a != b,
            (None, _) => true,
            _ => false,
        };
        if changed && !self.connections.is_empty() {
            self.connections.clear();
            self.lost();
        }
        self.plc = plc;
    }

    fn lost(&mut self) {
        self.received = Received::Lost;
        self.recv_image.fill(0);
    }

    fn vendor(&self) -> u16 {
        self.plc.as_ref().map_or(0, |p| p.0.vendor)
    }

    fn drop_connection(&mut self, i: usize) {
        if self.connections.remove(i).owner {
            self.lost();
        }
    }

    // ---- Encapsulation ----------------------------------------------------------

    /// Answers one encapsulation message. `session` is that of its TCP connection, 0
    /// until registered. None: no answer; Err: hang up.
    pub fn message(&mut self, m: &[u8], session: &mut u32, peers: Peers, now: Instant) -> Result<Option<Vec<u8>>, HangUp> {
        let command = u16::from_le_bytes([m[0], m[1]]);
        let data = &m[24..];
        let theirs = u32::from_le_bytes(m[4..8].try_into().unwrap());
        let answer = |session: u32, status: u32, data: &[u8]| {
            let mut a = m[..24].to_vec();
            a[2..4].copy_from_slice(&(data.len() as u16).to_le_bytes());
            a[4..8].copy_from_slice(&session.to_le_bytes());
            a[8..12].copy_from_slice(&status.to_le_bytes());
            a.extend_from_slice(data);
            Ok(Some(a))
        };
        match command {
            0x00 => Ok(None),
            0x04 => {
                // One service: communications, over TCP and with UDP data.
                let mut d = vec![1, 0, 0, 1, 20, 0, 1, 0, 0x20, 1];
                d.extend_from_slice(b"Communications\0\0");
                answer(theirs, 0, &d)
            }
            0x63 => answer(theirs, 0, &self.list_identity(peers.own)),
            0x64 => answer(theirs, 0, &[0, 0]),
            0x65 if data.len() != 4 => answer(theirs, 0x65, &[]),
            0x65 if data[..2] != [1, 0] || data[2..] != [0, 0] => answer(theirs, 0x69, &[1, 0, 0, 0]),
            0x65 if *session != 0 => answer(theirs, 1, &[]),
            0x65 => {
                self.sessions = self.sessions.wrapping_add(1).max(1);
                *session = self.sessions;
                answer(*session, 0, data)
            }
            0x66 => Err(HangUp),
            0x6F if *session == 0 || theirs != *session => answer(theirs, 0x64, &[]),
            0x6F => match self.unconnected(data, peers, now) {
                Some(d) => answer(theirs, 0, &d),
                None => answer(theirs, 3, &[]),
            },
            _ => answer(theirs, 1, &[]),
        }
    }

    fn identity(&self) -> Vec<u8> {
        let mut d = Vec::new();
        for v in [self.vendor(), DEVICE_TYPE, PRODUCT_CODE] {
            d.extend_from_slice(&v.to_le_bytes());
        }
        d.extend_from_slice(&[self.identity.revision.0, self.identity.revision.1]);
        d.extend_from_slice(&self.status_word().to_le_bytes());
        d.extend_from_slice(&self.identity.serial.to_le_bytes());
        d.push(self.identity.name.len() as u8);
        d.extend_from_slice(self.identity.name.as_bytes());
        d
    }

    fn status_word(&self) -> u16 {
        let owned = self.connections.iter().any(|c| c.owner);
        // A connection in Run, one that is idle, or none.
        let state = if self.connections.iter().any(|c| c.run) { 6 } else if self.connections.is_empty() { 3 } else { 7 };
        owned as u16 | state << 4
    }

    fn list_identity(&self, own: Ipv4Addr) -> Vec<u8> {
        let mut item = vec![1, 0];
        item.extend_from_slice(&socket_address(SocketAddrV4::new(own, 44818)));
        item.extend_from_slice(&self.identity());
        // State: operational.
        item.push(3);
        let mut d = vec![1, 0, 0x0C, 0];
        d.extend_from_slice(&(item.len() as u16).to_le_bytes());
        d.extend_from_slice(&item);
        d
    }

    /// The items of a SendRRData, answered.
    fn unconnected(&mut self, data: &[u8], peers: Peers, now: Instant) -> Option<Vec<u8>> {
        let mut r = Reader(data);
        r.take(6)?;
        let mut cip = None;
        // Where the controller wants our packets, if it says so.
        let mut to_port = IO_PORT;
        for _ in 0..r.u16()? {
            let (kind, len) = (r.u16()?, r.u16()? as usize);
            let item = r.take(len)?;
            match kind {
                0xB2 => cip = Some(item),
                // The address in it is not used: our packets only go to who asked.
                0x8001 if len == 16 => to_port = u16::from_be_bytes([item[2], item[3]]),
                _ => {}
            }
        }
        let (answer, extra) = self.request(cip?, peers, to_port, now)?;
        let mut d = vec![0; 6];
        d.extend_from_slice(&(2 + extra.len() as u16).to_le_bytes());
        d.extend_from_slice(&[0, 0, 0, 0, 0xB2, 0]);
        d.extend_from_slice(&(answer.len() as u16).to_le_bytes());
        d.extend_from_slice(&answer);
        d.extend(extra.into_iter().flatten());
        Some(d)
    }

    // ---- Objects ------------------------------------------------------------------

    /// Answers a CIP request; also gives items to add beside the answer.
    fn request(&mut self, m: &[u8], peers: Peers, to_port: u16, now: Instant) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
        let mut r = Reader(m);
        let service = r.u8()?;
        let words = r.u8()? as usize;
        let path = r.take(2 * words)?;
        let plain = |a: Vec<u8>| Some((a, Vec::new()));
        let Some(path) = parse_path(path) else { return plain(reply(service, PATH_SEGMENT_ERROR, &[])) };
        let instance = path.instance.unwrap_or(0);
        match (path.class, service) {
            (Some(6), 0x54 | 0x5B) if instance == 1 => return self.forward_open(service, r.0, peers, to_port, now),
            (Some(6), 0x4E) if instance == 1 => return plain(self.forward_close(r.0).unwrap_or_else(|| reply(service, NOT_ENOUGH_DATA, &[]))),
            (Some(1), 0x01) if instance == 1 => return plain(reply(service, 0, &self.identity())),
            (Some(1), 0x0E) if instance == 1 => {
                let id = self.identity();
                let part = match path.attribute {
                    Some(1) => &id[..2],
                    Some(2) => &id[2..4],
                    Some(3) => &id[4..6],
                    Some(4) => &id[6..8],
                    Some(5) => &id[8..10],
                    Some(6) => &id[10..14],
                    Some(7) => &id[14..],
                    _ => return plain(reply(service, ATTRIBUTE_NOT_SUPPORTED, &[])),
                };
                return plain(reply(service, 0, part));
            }
            (Some(4), 0x0E | 0x10) => {
                let image = match &self.plc {
                    Some((s, d)) if s.send_inst == instance => d,
                    Some((s, _)) if s.recv_inst == instance => &self.recv_image,
                    _ => return plain(reply(service, PATH_UNKNOWN, &[])),
                };
                return plain(match (service, path.attribute) {
                    // Written by the I/O connection only.
                    (0x10, _) => reply(service, NOT_SETTABLE, &[]),
                    (_, Some(3)) => reply(service, 0, image),
                    (_, Some(4)) => reply(service, 0, &(image.len() as u16).to_le_bytes()),
                    _ => reply(service, ATTRIBUTE_NOT_SUPPORTED, &[]),
                });
            }
            _ => {}
        }
        let known = matches!(path.class, Some(1 | 4 | 6));
        plain(reply(service, if known { SERVICE_NOT_SUPPORTED } else { PATH_UNKNOWN }, &[]))
    }

    /// Opens an I/O connection.
    fn forward_open(&mut self, service: u8, m: &[u8], peers: Peers, to_port: u16, now: Instant) -> Option<(Vec<u8>, Vec<Vec<u8>>)> {
        let large = service == 0x5B;
        let mut r = Reader(m);
        let mut parse = || {
            r.take(2)?; // Priority and timeout of the request itself.
            let (_from_id, to_id) = (r.u32()?, r.u32()?);
            let triad: Triad = r.take(8)?.try_into().ok()?;
            let multiplier = r.u8()?;
            r.take(3)?;
            let mut direction = || {
                let rpi = r.u32()?;
                let d = if large {
                    let p = r.u32()?;
                    Direction { size: (p & 0xFFFF) as usize, kind: (p >> 29 & 3) as u8 }
                } else {
                    let p = r.u16()?;
                    Direction { size: (p & 0x1FF) as usize, kind: (p >> 13 & 3) as u8 }
                };
                Some((rpi, d))
            };
            let (from, to) = (direction()?, direction()?);
            let trigger = r.u8()?;
            let words = r.u8()? as usize;
            Some((to_id, triad, multiplier, from, to, trigger, r.take(2 * words)?))
        };
        let Some((to_id, triad, multiplier, (from_rpi, from), (to_rpi, to), trigger, path)) = parse() else {
            return Some((reply(service, NOT_ENOUGH_DATA, &[]), Vec::new()));
        };
        let opened = parse_path(path).ok_or(refused::TO_INSTANCE).and_then(|path| {
            if trigger & 0x0F != 1 {
                return Err(refused::TRANSPORT_CLASS);
            }
            if from.kind != 2 || !matches!(to.kind, 1 | 2) {
                return Err(refused::CONNECTION_TYPE);
            }
            let (header, owner) = self.check(&path, from.size, to.size)?;
            if self.connections.iter().any(|c| c.triad == triad) {
                return Err(refused::DUPLICATE);
            }
            if owner && self.connections.iter().any(|c| c.owner) {
                return Err(refused::OWNED);
            }
            if self.connections.len() >= MAX_CONNECTIONS {
                return Err(refused::TOO_MANY);
            }
            if !RPI_US.contains(&from_rpi) || !RPI_US.contains(&to_rpi) || multiplier > 7 {
                return Err(refused::RPI);
            }
            Ok((header, owner))
        });
        let (header, owner) = match opened {
            Ok(o) => o,
            Err(ext) => {
                self.error = ext as u32;
                let mut a = vec![service | 0x80, 0, CONNECTION_FAILURE, 1];
                a.extend_from_slice(&ext.to_le_bytes());
                a.extend_from_slice(&triad);
                a.extend_from_slice(&[0, 0]);
                return Some((a, Vec::new()));
            }
        };
        self.next_id = self.next_id.wrapping_add(1);
        let from_id = self.next_id;
        let multicast = to.kind == 1;
        // We name a multicast connection, the controller one of its own.
        let to_id = if multicast {
            self.next_id = self.next_id.wrapping_add(1);
            self.next_id
        } else {
            to_id
        };
        let to = if multicast {
            // The device's share of the EtherNet/IP range, from its host number.
            let host = (u32::from(peers.own) & 0x3FF).wrapping_sub(1) & 0x3FF;
            SocketAddrV4::new((0xEFC0_0100 + 32 * host).into(), IO_PORT)
        } else {
            SocketAddrV4::new(peers.controller, to_port)
        };
        let timeout = Duration::from_micros(from_rpi as u64 * (4 << multiplier));
        self.connections.push(Io {
            triad,
            from_id,
            to_id,
            controller: peers.controller,
            to,
            owner,
            header,
            interval: Duration::from_micros(to_rpi as u64),
            timeout,
            deadline: now + timeout.max(FIRST_PACKET),
            next_send: now,
            sequence: 0,
            last: None,
            run: false,
        });
        self.opened = self.opened.wrapping_add(1);
        self.error = 0;
        let mut a = reply(service, 0, &from_id.to_le_bytes());
        a.extend_from_slice(&to_id.to_le_bytes());
        a.extend_from_slice(&triad);
        a.extend_from_slice(&from_rpi.to_le_bytes());
        a.extend_from_slice(&to_rpi.to_le_bytes());
        a.extend_from_slice(&[0, 0]);
        let mut items = Vec::new();
        if self.io_port != IO_PORT {
            items.push(socket_item(0x8000, SocketAddrV4::new(peers.own, self.io_port)));
        }
        if multicast {
            items.push(socket_item(0x8001, to));
        }
        Some((a, items))
    }

    /// Checks what a connection asks for: whether its packets have the Run/Idle word, and
    /// whether it is the owner.
    fn check(&self, path: &Path, from: usize, to: usize) -> Result<(bool, bool), u16> {
        let Some((settings, data)) = &self.plc else { return Err(refused::NOT_READY) };
        if let Some((vendor, ty, product, major, minor)) = path.key {
            if (vendor != 0 && vendor != settings.vendor) || (product != 0 && product != PRODUCT_CODE) {
                return Err(refused::VENDOR_OR_PRODUCT);
            }
            if ty != 0 && ty != DEVICE_TYPE {
                return Err(refused::DEVICE_TYPE);
            }
            let (own_major, own_minor) = self.identity.revision;
            let (compatible, major) = (major & 0x80 != 0, major & 0x7F);
            if (major != 0 && major != own_major) || (minor != 0 && if compatible { minor > own_minor } else { minor != own_minor }) {
                return Err(refused::REVISION);
            }
        }
        let &[out, input] = path.points.as_slice() else { return Err(refused::TO_INSTANCE) };
        if path.class != Some(4) || input != settings.send_inst {
            return Err(refused::TO_INSTANCE);
        }
        let owner = out == settings.recv_inst;
        if !owner && out != INPUT_ONLY {
            return Err(refused::FROM_INSTANCE);
        }
        if path.config != 0 {
            return Err(refused::CONFIG_SIZE);
        }
        // Each packet starts with a 2-byte counter.
        if to != 2 + data.len() {
            return Err(refused::TO_SIZE);
        }
        match from {
            // The Run/Idle word must be there. Without it a connection would look the same as
            // one with 4 bytes less data, and the data would land 4 bytes off.
            f if owner && f == 2 + 4 + self.recv_len => Ok((true, true)),
            // Nothing but the counter, with that word or without.
            2 | 6 if !owner => Ok((from == 6, false)),
            _ => Err(refused::FROM_SIZE),
        }
    }

    fn forward_close(&mut self, m: &[u8]) -> Option<Vec<u8>> {
        let triad: Triad = m.get(2..10)?.try_into().ok()?;
        let found = self.connections.iter().position(|c| c.triad == triad);
        let mut a = match found {
            Some(_) => reply(0x4E, 0, &[]),
            None => vec![0xCE, 0, CONNECTION_FAILURE, 1, refused::NOT_FOUND as u8, 1],
        };
        if let Some(i) = found {
            self.drop_connection(i);
        }
        a.extend_from_slice(&triad);
        a.extend_from_slice(&[0, 0]);
        Some(a)
    }

    // ---- Cyclic data ----------------------------------------------------------------

    /// A packet from a controller.
    pub fn packet(&mut self, m: &[u8], from: Ipv4Addr, now: Instant) -> Option<()> {
        let mut r = Reader(m);
        // An address item with the connection and a counter, then the data.
        if (r.u16()?, r.u16()?, r.u16()?) != (2, 0x8002, 8) {
            return None;
        }
        let (id, count) = (r.u32()?, r.u32()?);
        if r.u16()? != 0xB1 {
            return None;
        }
        let len = r.u16()? as usize;
        let mut d = Reader(r.take(len)?);
        d.u16()?;
        let recv_len = self.recv_len;
        let c = self.connections.iter_mut().find(|c| c.from_id == id && c.controller == from)?;
        let was = c.run;
        let run = !c.header || d.u32()? & 1 != 0;
        if d.0.len() != if c.owner { recv_len } else { 0 } {
            return None;
        }
        // An older packet that came late.
        if c.last.is_some_and(|l| count.wrapping_sub(l) as i32 <= 0) {
            return None;
        }
        c.last = Some(count);
        c.run = run;
        c.deadline = now + c.timeout;
        if c.owner {
            if run {
                self.recv_image = d.0.to_vec();
                self.received = Received::Data(d.0.to_vec());
            } else if was {
                self.lost();
            }
        }
        Some(())
    }

    /// Ends the connections whose controller went silent. True: there were some.
    pub fn expire(&mut self, now: Instant) -> bool {
        let n = self.connections.len();
        while let Some(i) = self.connections.iter().position(|c| c.deadline <= now) {
            self.drop_connection(i);
        }
        n != self.connections.len()
    }

    /// The packets that are due.
    pub fn due(&mut self, now: Instant) -> Vec<(SocketAddrV4, Vec<u8>)> {
        let Some((_, data)) = &self.plc else { return Vec::new() };
        let mut out = Vec::new();
        for c in self.connections.iter_mut().filter(|c| c.next_send <= now) {
            c.next_send += c.interval;
            if c.next_send < now {
                // Far behind: not all at once.
                c.next_send = now + c.interval;
            }
            c.sequence = c.sequence.wrapping_add(1);
            let mut p = vec![2, 0, 2, 0x80, 8, 0];
            p.extend_from_slice(&c.to_id.to_le_bytes());
            p.extend_from_slice(&c.sequence.to_le_bytes());
            p.extend_from_slice(&[0xB1, 0]);
            p.extend_from_slice(&(2 + data.len() as u16).to_le_bytes());
            p.extend_from_slice(&(c.sequence as u16).to_le_bytes());
            p.extend_from_slice(data);
            out.push((c.to, p));
        }
        out
    }

    /// When the next packet is due.
    pub fn next_due(&self) -> Option<Instant> {
        self.connections.iter().map(|c| c.next_send).min()
    }
}

/// A short text for a refused connection.
pub fn refused_text(e: u32) -> &'static str {
    use refused::*;
    match e as u16 {
        DUPLICATE => "the connection is open already",
        TRANSPORT_CLASS => "only cyclic I/O connections (class 1) are taken",
        OWNED => "another controller owns the outputs",
        CONNECTION_TYPE => "connection type not supported",
        NOT_READY => "the PLC is in STOP, or Enable is FALSE",
        RPI => "the RPI must be 2 ms to 3.2 s",
        TOO_MANY => "too many connections",
        VENDOR_OR_PRODUCT | DEVICE_TYPE | REVISION => "the module's electronic key asks for another device: turn it off",
        CONFIG_SIZE => "the configuration size must be 0",
        FROM_SIZE => "wrong output size",
        TO_SIZE => "wrong input size",
        FROM_INSTANCE => "wrong output assembly instance",
        TO_INSTANCE => "wrong input assembly instance",
        _ => "refused",
    }
}
