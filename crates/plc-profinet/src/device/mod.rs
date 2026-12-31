//! The device: answers a controller, and exchanges the data with it.
//!
//! [`Core`] is all of it without threads or sockets: it takes what comes in, with the
//! time, and gives what is to be sent. [`Device`] runs it on a network.
//!
//! One controller at a time, real-time class 1, no alarms but the one that says that
//! the data is good again after a STOP. In STOP the connection stays and the data is
//! marked bad, as with other PLCs.

mod blocks;
mod dcp;
#[cfg(test)]
mod tests;

use crate::{DAP_IDENT, DAP_SUBSLOTS, INSTANCE, RECV_SLOT, SEND_SLOT};
use blocks::{refuse, Connect, Cr, Difference, Status};
use fieldlink_core::blocks::{self as fb, bt, cmd, rta, AlarmNotification, RtaPdu};
use fieldlink_core::frames::{self, data_status, frame_id, IOXS_BAD, IOXS_GOOD};
use fieldlink_core::net::{DatagramSocket, FrameLink, Mac};
use fieldlink_core::rpc::{self, opnum, ptype, RpcHeader, RPC_PORT};
use fieldlink_core::uuid::{self, Uuid};
use plc_vm::pndev::{error, Net, Received, Want};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Longest cyclic data of an Ethernet frame.
const MAX_FRAME_DATA: usize = 1440;
/// Our end of the alarm connection. Not 1, which is the end of this PLC's own controller:
/// the other PLC may be a device of it too, and its alarms come from the same address.
const ALARM_REF: u16 = 0x0101;
/// The frame the outputs come in, of real-time class 1 and 2.
const OUTPUT_FRAME: [u16; 2] = [0xC000, 0x8000];
/// The operating system may be this late with a frame that came in time.
const LATE: Duration = Duration::from_millis(10);
/// How long the first data may take.
const NO_DATA: Duration = Duration::from_secs(3);
/// Return of submodule: its data is good again.
const RETURN_OF_SUBMODULE: u16 = 0x000B;
const READY_EVERY: Duration = Duration::from_millis(500);
const READY_TRIES: u8 = 10;
/// PNIOStatus of an alarm that ends the connection, and why.
const ABORT: Status = [0xCF, 0x81, 0xFD, 0];
const ABORT_NO_DATA: u8 = 5;
const ABORT_TIMEOUT: u8 = 6;
const ABORT_LEAVING: u8 = 0x1F;

/// The data of one direction: its module's number, and its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Module {
    pub ident: u32,
    pub len: usize,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub station_name: String,
    pub product: String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub serial: String,
    pub version: (u8, u8, u8),
    /// To the controller, and from it.
    pub send: Option<Module>,
    pub recv: Option<Module>,
}

impl Config {
    pub fn new(d: &plc_vm::pndev::Device, serial: String, version: (u8, u8, u8)) -> Config {
        let module = |a: &plc_vm::pndev::Data, send| (a.len > 0).then(|| Module { ident: a.ident(send), len: a.len as usize });
        Config {
            station_name: d.station_name.clone(),
            product: d.product.clone(),
            vendor_id: d.vendor_id,
            device_id: d.device_id,
            serial,
            version,
            send: module(&d.send, true),
            recv: module(&d.recv, false),
        }
    }

    /// The module's number and the submodules of a slot.
    fn slot(&self, slot: u16) -> Option<(u32, Vec<Submodule>)> {
        Some(match slot {
            0 => (DAP_IDENT, DAP_SUBSLOTS.iter().map(|&(n, i)| (n, i, 0, 0)).collect()),
            SEND_SLOT => self.send.map(|m| (m.ident, vec![(1, m.ident, m.len, 0)]))?,
            RECV_SLOT => self.recv.map(|m| (m.ident, vec![(1, m.ident, 0, m.len)]))?,
            _ => return None,
        })
    }
}

/// A submodule as (subslot, number, input bytes, output bytes).
type Submodule = (u16, u32, usize, usize);

/// The addresses of the network interface.
#[derive(Debug, Clone, Copy)]
pub struct Host {
    pub mac: Mac,
    pub ip: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub gateway: Ipv4Addr,
}

/// Something to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
    Frame(Vec<u8>),
    Udp(Vec<u8>, SocketAddrV4),
}

/// Where a connection is in its setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The controller sends its parameters.
    Parameters,
    /// We tell it that we are ready.
    Ready { activity: Uuid, next: Instant, tries: u8 },
    /// Data is exchanged.
    Data,
}

/// An alarm on its way to the controller.
struct Alarm {
    pdu: RtaPdu,
    next: Instant,
    tries: u16,
}

/// The connection with a controller.
struct Ar {
    req: Connect,
    input: Cr,
    output: Cr,
    output_frame: u16,
    ip: Ipv4Addr,
    phase: Phase,
    /// The controller's last step in the setup.
    heard: Instant,
    /// The slots with the modules the controller expects.
    right: Vec<u16>,
    period: Duration,
    next_send: Instant,
    counter: u16,
    /// The last output data: when, its counter, and whether it was good.
    last_rx: Option<(Instant, u16)>,
    run: bool,
    /// Whether the data was good in the last frame.
    good: bool,
    alarms: Vec<(u16, u32)>,
    alarm: Option<Alarm>,
    alarm_seq: u16,
    alarm_rx: u16,
    alarm_number: u16,
}

pub struct Core {
    cfg: Config,
    host: Host,
    /// Enable is TRUE.
    on: bool,
    /// The data to send, while the PLC is in RUN.
    data: Option<Vec<u8>>,
    ar: Option<Ar>,
    /// The last request and its answer, for when it is asked again.
    answered: Option<(Uuid, u32, Vec<u8>)>,
    delayed: Vec<(Instant, Vec<u8>)>,
    received: Received,
    error: i16,
    opened: i32,
    log: Vec<String>,
    /// The last note, not to repeat it.
    noted: String,
}

fn period(c: &Cr) -> Duration {
    Duration::from_nanos(c.send_clock as u64 * c.ratio as u64 * 31_250)
}

impl Core {
    pub fn new(cfg: Config, host: Host) -> Core {
        Core { cfg, host, on: false, data: None, ar: None, answered: None, delayed: Vec::new(), received: Received::Nothing, error: 0, opened: 0, log: Vec::new(), noted: String::new() }
    }

    /// The state for the block. Only once data flows, both ways as configured, is it connected.
    pub fn net(&self) -> Net {
        let ar = self.ar.as_ref().filter(|a| a.phase == Phase::Data && self.all_right(a));
        Net {
            up: self.on,
            connected: ar.is_some(),
            run: ar.is_some_and(|a| a.run),
            error: self.error,
            peer: ar.map_or(0, |a| u32::from(a.ip)),
            opened: self.opened,
        }
    }

    pub fn take_received(&mut self) -> Received {
        std::mem::take(&mut self.received)
    }

    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// What the PLC wants, between two cycles.
    pub fn want(&mut self, w: Want, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        match w {
            Want::Off => {
                if self.on {
                    out = self.end(Some(ABORT_LEAVING));
                    self.on = false;
                    self.data = None;
                }
            }
            Want::Stop => {
                self.data = None;
                out = self.good_again(now);
            }
            Want::Run(v) => {
                self.on = true;
                self.data = Some(v);
                out = self.good_again(now);
            }
        }
        out
    }

    fn all_right(&self, a: &Ar) -> bool {
        [(self.cfg.send, SEND_SLOT), (self.cfg.recv, RECV_SLOT)].iter().all(|(m, s)| m.is_none() || a.right.contains(s))
    }

    /// Ends the connection; the controller is told why, if it doesn't know.
    fn end(&mut self, why: Option<u8>) -> Vec<Out> {
        let Some(a) = self.ar.take() else { return Vec::new() };
        self.received = Received::Lost;
        let Some(code) = why else { return Vec::new() };
        let mut data = ABORT;
        data[3] = code;
        let pdu = RtaPdu { dst_ref: a.req.alarm_ref, src_ref: ALARM_REF, pdu_type: rta::ERR, add_flags: 0x01, send_seq: a.alarm_seq, ack_seq: a.alarm_rx, data: data.to_vec() };
        vec![Out::Frame(frames::build(&a.req.mac, &self.host.mac, frame_id::ALARM_LOW, &pdu.encode()))]
    }

    fn note(&mut self, code: i16, what: String) {
        if code != error::NONE {
            self.error = code;
        }
        if self.noted != what {
            self.noted.clone_from(&what);
            self.log.push(what);
        }
    }

    // ----- frames ---------------------------------------------------------

    pub fn on_frame(&mut self, buf: &[u8], now: Instant) -> Vec<Out> {
        let Some(rt) = frames::parse(buf).filter(|f| self.on && f.src != self.host.mac) else { return Vec::new() };
        match rt.frame_id {
            frame_id::DCP_IDENTIFY_REQ | frame_id::DCP_GET_SET => {
                let me = dcp::Me { host: &self.host, name: &self.cfg.station_name, product: &self.cfg.product, vendor_id: self.cfg.vendor_id, device_id: self.cfg.device_id };
                let a = me.on_frame(&rt);
                for (code, what) in a.notes {
                    self.note(code, what);
                }
                match a.frame {
                    Some((Duration::ZERO, f)) => return vec![Out::Frame(f)],
                    Some((after, f)) if self.delayed.len() < 32 => self.delayed.push((now + after, f)),
                    _ => {}
                }
            }
            frame_id::ALARM_HIGH | frame_id::ALARM_LOW => return self.on_alarm(&rt),
            id => {
                if let Some(a) = &mut self.ar
                    && a.output_frame == id
                    && a.req.mac == rt.src
                    && rt.dst == self.host.mac
                {
                    Self::on_data(a, rt.payload, now, &mut self.received);
                }
            }
        }
        Vec::new()
    }

    fn on_data(a: &mut Ar, payload: &[u8], now: Instant, received: &mut Received) {
        let Some((sdu, counter, status, _)) = frames::split_cyclic(payload, a.output.len) else { return };
        if status & data_status::DATA_VALID == 0 {
            return;
        }
        // Not newer than the last one: it came late, or twice.
        if a.last_rx.is_some_and(|(_, last)| { let d = counter.wrapping_sub(last); d == 0 || d > 0xF000 }) {
            return;
        }
        a.last_rx = Some((now, counter));
        let expected = a.req.expected.iter().find(|s| s.slot == RECV_SLOT && s.subslot == 1).filter(|_| a.right.contains(&RECV_SLOT));
        let place = expected.and_then(|e| a.output.objects.iter().find(|o| (o.0, o.1) == (RECV_SLOT, 1)).map(|o| (o.2 as usize, e.output)));
        let running = status & data_status::PROVIDER_RUN != 0;
        let run = match place {
            Some((at, len)) => {
                let good = running && sdu[at + len] & IOXS_GOOD != 0;
                if good && a.phase == Phase::Data {
                    *received = Received::Data(sdu[at..at + len].to_vec());
                }
                good
            }
            // Nothing comes from it but its state.
            None => running,
        };
        if a.run && !run {
            *received = Received::Lost;
        }
        a.run = run && a.phase == Phase::Data;
    }

    fn on_alarm(&mut self, rt: &frames::RtFrame) -> Vec<Out> {
        let Some(a) = self.ar.as_mut().filter(|a| a.req.mac == rt.src && rt.dst == self.host.mac) else { return Vec::new() };
        let Some(pdu) = RtaPdu::parse(rt.payload).ok().filter(|p| p.dst_ref == ALARM_REF) else { return Vec::new() };
        match pdu.pdu_type & 0x0F {
            // Data: the controller has taken our alarm. (It sends none of its own.)
            0x01 => {
                a.alarm_rx = pdu.send_seq;
                a.alarm = None;
                let ack = RtaPdu { dst_ref: a.req.alarm_ref, src_ref: ALARM_REF, pdu_type: rta::ACK, add_flags: 0x01, send_seq: a.alarm_seq, ack_seq: pdu.send_seq, data: Vec::new() };
                vec![Out::Frame(frames::build(&rt.src, &self.host.mac, rt.frame_id, &ack.encode()))]
            }
            0x04 => {
                let why: String = pdu.data.iter().map(|b| format!("{b:02X}")).collect();
                self.end(None);
                self.note(error::LOST, format!("the controller ended the connection ({why})"));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// After a STOP: tells the controller that the data is good again.
    fn good_again(&mut self, now: Instant) -> Vec<Out> {
        let on = self.data.is_some();
        let Some(a) = self.ar.as_mut().filter(|a| a.phase == Phase::Data) else { return Vec::new() };
        if !on {
            a.alarms.clear();
        } else if !a.good {
            for (slot, m) in [(SEND_SLOT, self.cfg.send), (RECV_SLOT, self.cfg.recv)] {
                if let Some(m) = m.filter(|_| a.right.contains(&slot)) {
                    a.alarms.push((slot, m.ident));
                }
            }
        }
        a.good = on;
        self.alarms(now)
    }

    /// Sends the next alarm, or the last one again.
    fn alarms(&mut self, now: Instant) -> Vec<Out> {
        let Some(a) = &mut self.ar else { return Vec::new() };
        if a.alarm.is_none() && !a.alarms.is_empty() {
            let (slot, ident) = a.alarms.remove(0);
            let n = AlarmNotification {
                high: false,
                alarm_type: RETURN_OF_SUBMODULE,
                api: 0,
                slot,
                subslot: 1,
                module_ident: ident,
                submodule_ident: ident,
                specifier: a.alarm_number & fb::spec::SEQUENCE_MASK,
                usi: None,
                data: Vec::new(),
            };
            a.alarm_number = a.alarm_number.wrapping_add(1);
            a.alarm_seq = a.alarm_seq.wrapping_add(1) & 0x7FFF;
            let pdu = RtaPdu { dst_ref: a.req.alarm_ref, src_ref: ALARM_REF, pdu_type: rta::DATA, add_flags: 0x11, send_seq: a.alarm_seq, ack_seq: a.alarm_rx, data: n.encode() };
            a.alarm = Some(Alarm { pdu, next: now, tries: 0 });
        }
        let Some(p) = a.alarm.as_mut().filter(|p| now >= p.next) else { return Vec::new() };
        if p.tries > a.req.alarm_retries.clamp(1, 15) {
            a.alarm = None;
            self.log.push("the controller didn't take the message that the data is good again".into());
            return Vec::new();
        }
        p.tries += 1;
        p.next = now + Duration::from_millis(100 * a.req.alarm_timeout.clamp(1, 100) as u64);
        vec![Out::Frame(frames::build(&a.req.mac, &self.host.mac, frame_id::ALARM_LOW, &p.pdu.encode()))]
    }

    // ----- connection setup -----------------------------------------------

    pub fn on_udp(&mut self, packet: &[u8], src: SocketAddrV4, now: Instant) -> Vec<Out> {
        let Ok((h, body)) = RpcHeader::decode(packet) else { return Vec::new() };
        if !self.on {
            return Vec::new();
        }
        match h.ptype {
            ptype::REQUEST => self.on_request(&h, body, src, now),
            ptype::PING => vec![Out::Udp(RpcHeader::response_to(&h, ptype::NOCALL).encode(&[]), src)],
            ptype::RESPONSE | ptype::FAULT | ptype::REJECT => self.on_ready_answer(&h, body, now),
            _ => Vec::new(),
        }
    }

    /// Whether a request is for this device: any instance of it.
    fn is_me(&self, object: &Uuid) -> bool {
        let mut me = uuid::object_uuid(INSTANCE, self.cfg.device_id, self.cfg.vendor_id);
        me.0[10..12].copy_from_slice(&object.0[10..12]);
        *object == me
    }

    fn on_request(&mut self, h: &RpcHeader, body: &[u8], src: SocketAddrV4, now: Instant) -> Vec<Out> {
        // One packet holds all there is to ask of this device.
        const FRAGMENT: u8 = 0x04;
        if h.interface != uuid::DEVICE_INTERFACE || !self.is_me(&h.object) || h.flags1 & FRAGMENT != 0 {
            let code = rpc::nca::UNKNOWN_INTERFACE;
            let code = if h.little_endian() { code.to_le_bytes() } else { code.to_be_bytes() };
            return vec![Out::Udp(RpcHeader::response_to(h, ptype::REJECT).encode(&code), src)];
        }
        if let Some((a, s, answer)) = &self.answered
            && (*a, *s) == (h.activity, h.seq)
        {
            return vec![Out::Udp(answer.clone(), src)];
        }
        let Ok((max, args)) = rpc::parse_ndr_request(body, h.little_endian()) else { return Vec::new() };
        let (status, answer) = match h.opnum {
            opnum::CONNECT => match self.connect(args, *src.ip(), now) {
                Ok(v) => (blocks::OK, v),
                Err((code, status, what)) => {
                    self.note(code, format!("refused {}: {what}", src.ip()));
                    (status, Vec::new())
                }
            },
            opnum::WRITE => self.write(args, now),
            opnum::CONTROL => self.control(args, now),
            opnum::RELEASE => self.release(args),
            // Read, also without a connection.
            opnum::READ | 5 => self.read(args),
            _ => {
                let code = rpc::nca::OP_RANGE_ERROR;
                let code = if h.little_endian() { code.to_le_bytes() } else { code.to_be_bytes() };
                return vec![Out::Udp(RpcHeader::response_to(h, ptype::REJECT).encode(&code), src)];
            }
        };
        let packet = RpcHeader::response_to(h, ptype::RESPONSE).encode(&rpc::ndr_response(status, max, &answer, h.little_endian()));
        self.answered = Some((h.activity, h.seq, packet.clone()));
        vec![Out::Udp(packet, src)]
    }

    fn connect(&mut self, args: &[u8], ip: Ipv4Addr, now: Instant) -> Result<Vec<u8>, (i16, Status, String)> {
        let no = |block, part, what: &str| Err((error::REFUSED, refuse(block, part), what.to_string()));
        let Some(c) = blocks::parse_connect(args) else { return no(0x40, 0, "its request is damaged") };
        if c.ar_type != fb::AR_TYPE_IOCAR_SINGLE {
            return no(1, 4, "it asks for a kind of connection other than an IO controller's");
        }
        if c.properties & 0x4000_0000 != 0 {
            return no(1, 9, "it asks for the \"advanced\" startup");
        }
        if let Some(a) = &self.ar
            && a.req.mac != c.mac
        {
            return no(0x40, 4, &format!("{} is connected already", a.ip));
        }
        let (Some(input), Some(output)) = (c.input.clone(), c.output.clone()) else { return no(0x40, 2, "a cyclic connection is missing") };
        for (cr, is_input) in [(&input, true), (&output, false)] {
            if !matches!(cr.rt_class, 1 | 2) {
                return no(2, 7, "it asks for real-time class 3 (IRT); the device has class 1");
            }
            if period(cr) < Duration::from_millis(1) || period(cr) > Duration::from_millis(512) || cr.data_hold == 0 {
                return no(2, 11, &format!("the update time {} ms is not 1 to 512 ms", period(cr).as_secs_f32() * 1000.0));
            }
            let len = |slot, sub| c.expected.iter().find(|e| (e.slot, e.subslot) == (slot, sub)).map_or(0, |e| if is_input { e.input } else { e.output });
            let end = cr.objects.iter().map(|&(s, n, at)| at as usize + len(s, n) + 1).chain(cr.iocs.iter().map(|i| i.2 as usize + 1)).max().unwrap_or(0);
            if cr.len > MAX_FRAME_DATA || end > cr.len {
                return no(2, 8, "the places of the data don't fit the frame");
            }
        }
        // The modules it expects and the ones there are.
        let mut differences: Vec<Difference> = Vec::new();
        let mut right = Vec::new();
        for e in &c.expected {
            let actual = self.cfg.slot(e.slot).filter(|_| e.api == 0);
            let d = match &actual {
                Some((module, subs)) if *module == e.module => match subs.iter().find(|s| s.0 == e.subslot) {
                    Some(s) if (s.1, s.2, s.3) == (e.ident, e.input, e.output) => {
                        right.push(e.slot);
                        continue;
                    }
                    s => Difference { api: e.api, slot: e.slot, ident: *module, sub: Some((e.subslot, s.map_or(0, |s| s.1))) },
                },
                other => Difference { api: e.api, slot: e.slot, ident: other.as_ref().map_or(0, |o| o.0), sub: None },
            };
            // One entry tells of a module that is wrong as a whole.
            if d.sub.is_some() || !differences.iter().any(|x| (x.api, x.slot) == (d.api, d.slot)) {
                differences.push(d);
            }
        }
        right.retain(|s| !differences.iter().any(|d| d.slot == *s));
        let output_frame = match output.frame_id {
            0xFFFF => OUTPUT_FRAME[output.rt_class as usize - 1],
            id => id,
        };
        let answer = blocks::connect_response(&c, &blocks::ConnectAnswer { mac: self.host.mac, input_frame: input.frame_id, output_frame, alarm_ref: ALARM_REF, differences: &differences });
        // The same controller again: it has lost the old connection.
        self.end(None);
        let ar = Ar {
            period: period(&input),
            input,
            output,
            output_frame,
            ip,
            phase: Phase::Parameters,
            heard: now,
            right,
            next_send: now,
            counter: 0,
            last_rx: None,
            run: false,
            good: false,
            alarms: Vec::new(),
            alarm: None,
            alarm_seq: 0xFFFF,
            alarm_rx: 0xFFFE,
            alarm_number: 0,
            req: c,
        };
        if !self.all_right(&ar) {
            self.note(error::MODULES, format!("the controller {ip} expects other data than SendDB and RecvDB have: export the GSD file again and use it in the controller's project"));
        }
        self.ar = Some(ar);
        Ok(answer)
    }

    /// The connection a request is about.
    fn ar_of(&mut self, id: &Uuid, now: Instant) -> Option<&mut Ar> {
        let a = self.ar.as_mut().filter(|a| a.req.ar_uuid == *id)?;
        a.heard = now;
        Some(a)
    }

    fn write(&mut self, args: &[u8], now: Instant) -> (Status, Vec<u8>) {
        const DAMAGED: Status = [0xDF, 0x81, 0x40, 0];
        let Ok(w) = fb::parse_write_request(args) else { return (DAMAGED, Vec::new()) };
        if self.ar_of(&w.ar_uuid, now).is_none() {
            return ([0xDF, 0x81, 0x40, 5], Vec::new());
        }
        // The port and the interface are the operating system's: their settings are taken
        // and do nothing. The modules have no parameters.
        let result = |w: &fb::WriteReq| if w.slot == 0 && matches!(w.subslot, 0x8000 | 0x8001) { blocks::OK } else { [0xDF, 0x80, 0xB0, 0] };
        if w.index != blocks::MULTIPLE_WRITE {
            let s = result(&w);
            return (s, fb::write_response(&w, s));
        }
        let mut answer = fb::write_response(&w, blocks::OK);
        let mut rest = &w.data[..];
        while rest.len() >= 64 {
            let Ok(one) = fb::parse_write_request(rest) else { return (DAMAGED, Vec::new()) };
            answer.extend(fb::write_response(&one, result(&one)));
            // Each record starts at a multiple of 4 bytes.
            rest = rest.get((64 + one.data.len()).next_multiple_of(4)..).unwrap_or_default();
        }
        (blocks::OK, answer)
    }

    fn read(&mut self, args: &[u8]) -> (Status, Vec<u8>) {
        let Some(q) = blocks::parse_read(args) else { return ([0xDE, 0x81, 0x40, 0], Vec::new()) };
        let known = q.slot == 0 || self.cfg.slot(q.slot).is_some();
        if q.index != blocks::IM0 || q.api != 0 || !known {
            return ([0xDE, 0x80, 0xB0, 0], blocks::read_response(&q, &[]));
        }
        let im0 = blocks::im0(&blocks::Identity { vendor_id: self.cfg.vendor_id, order: &self.cfg.product, serial: &self.cfg.serial, version: self.cfg.version });
        (blocks::OK, blocks::read_response(&q, if (q.len as usize) < im0.len() { &[] } else { &im0 }))
    }

    fn control(&mut self, args: &[u8], now: Instant) -> (Status, Vec<u8>) {
        let Ok(c) = fb::parse_control(args) else { return ([0xDD, 0x81, 0x40, 0], Vec::new()) };
        let Some(a) = self.ar_of(&c.ar_uuid, now) else { return ([0xDD, 0x81, 0x40, 5], Vec::new()) };
        if c.block_type != bt::PRM_END_REQ || a.phase == Phase::Data {
            return ([0xDD, 0x81, 0x40, 1], Vec::new());
        }
        // Right after this answer, but not before it.
        a.phase = Phase::Ready { activity: Uuid::random(), next: now + Duration::from_millis(5), tries: 0 };
        (blocks::OK, fb::control_block(bt::PRM_END_RES, &c.ar_uuid, c.session_key, cmd::DONE))
    }

    fn release(&mut self, args: &[u8]) -> (Status, Vec<u8>) {
        let Ok(c) = fb::parse_control(args) else { return ([0xDC, 0x81, 0x40, 0], Vec::new()) };
        if self.ar.as_ref().is_none_or(|a| a.req.ar_uuid != c.ar_uuid) {
            return ([0xDC, 0x81, 0x40, 5], Vec::new());
        }
        self.end(None);
        self.log.push("the controller ended the connection".into());
        self.noted.clear();
        (blocks::OK, fb::control_block(bt::RELEASE_RES, &c.ar_uuid, c.session_key, cmd::DONE))
    }

    /// The controller's answer to "application ready".
    fn on_ready_answer(&mut self, h: &RpcHeader, body: &[u8], now: Instant) -> Vec<Out> {
        let good = self.data.is_some();
        let Some(a) = &mut self.ar else { return Vec::new() };
        let Phase::Ready { activity, .. } = a.phase else { return Vec::new() };
        if activity != h.activity {
            return Vec::new();
        }
        if h.ptype != ptype::RESPONSE || !rpc::parse_ndr_response(body, h.little_endian()).is_ok_and(|(s, _)| s == blocks::OK) {
            self.note(error::REFUSED, "the controller refused to start the data exchange".into());
            return self.end(Some(ABORT_TIMEOUT));
        }
        a.phase = Phase::Data;
        a.good = good;
        // The watchdog starts now.
        if let Some((at, _)) = &mut a.last_rx {
            *at = now;
        }
        a.heard = now;
        self.opened = self.opened.wrapping_add(1);
        let (name, ip, ms) = (a.req.name.clone(), a.ip, a.period.as_secs_f32() * 1000.0);
        if self.ar.as_ref().is_some_and(|a| self.all_right(a)) {
            self.error = error::NONE;
            self.noted.clear();
            self.log.push(format!("connected to the controller {name} ({ip}), every {ms} ms"));
        }
        Vec::new()
    }

    // ----- time -----------------------------------------------------------

    /// What is due now, and when to come back.
    pub fn poll(&mut self, now: Instant) -> (Vec<Out>, Instant) {
        let mut out = Vec::new();
        self.delayed.retain(|(at, f)| {
            let due = now >= *at;
            if due {
                out.push(Out::Frame(f.clone()));
            }
            !due
        });
        out.extend(self.alarms(now));
        if let Some((code, why)) = self.overdue(now) {
            let ip = self.ar.as_ref().map(|a| a.ip);
            out.extend(self.end(Some(code)));
            self.note(error::LOST, format!("lost the controller{}: {why}", ip.map(|i| format!(" {i}")).unwrap_or_default()));
        }
        let mut next = self.delayed.iter().map(|d| d.0).min().unwrap_or(now + Duration::from_millis(5)).min(now + Duration::from_millis(5));
        let object = uuid::object_uuid(INSTANCE, self.cfg.device_id, self.cfg.vendor_id);
        if let Some(a) = &mut self.ar {
            if let Phase::Ready { activity, next: at, tries } = &mut a.phase {
                if now >= *at {
                    let args = fb::control_block(bt::APP_READY_REQ, &a.req.ar_uuid, a.req.session, cmd::APPLICATION_READY);
                    let h = RpcHeader::request(object, uuid::CONTROLLER_INTERFACE, *activity, 0, opnum::CONTROL);
                    out.push(Out::Udp(h.encode(&rpc::ndr_request(&args, true)), SocketAddrV4::new(a.ip, RPC_PORT)));
                    *tries += 1;
                    *at = now + READY_EVERY;
                }
                next = next.min(*at);
            }
            if now >= a.next_send {
                // Late by whole periods: the counter goes on as the time does.
                let missed = (now - a.next_send).as_nanos() / a.period.as_nanos();
                let step = a.input.send_clock as u32 * a.input.ratio as u32 * (missed as u32 + 1);
                a.counter = a.counter.wrapping_add(step as u16);
                a.next_send += a.period * (missed as u32 + 1);
                out.push(Out::Frame(Self::data_frame(&self.cfg, &self.host, a, self.data.as_deref())));
            }
            next = next.min(a.next_send);
        }
        (out, next)
    }

    /// Why the connection has to end, if it has.
    fn overdue(&self, now: Instant) -> Option<(u8, &'static str)> {
        let a = self.ar.as_ref()?;
        let setup = Duration::from_millis(100 * a.req.activity_timeout.clamp(10, 1000) as u64);
        match (a.phase, a.last_rx) {
            (Phase::Data, Some((at, _))) if now.saturating_duration_since(at) > period(&a.output) * a.output.data_hold as u32 + LATE => Some((ABORT_NO_DATA, "no data came from it in time")),
            (Phase::Ready { tries, next, .. }, _) if tries >= READY_TRIES && now >= next => Some((ABORT_TIMEOUT, "it didn't answer that the device is ready (is UDP port 34964 open in its firewall?)")),
            (Phase::Data, None) if now.saturating_duration_since(a.heard) > NO_DATA => Some((ABORT_NO_DATA, "no data came from it")),
            (Phase::Data, _) => None,
            _ if now.saturating_duration_since(a.heard) > setup => Some((ABORT_TIMEOUT, "the connection setup stopped halfway")),
            _ => None,
        }
    }

    /// The data to the controller, with the state of each submodule.
    fn data_frame(cfg: &Config, host: &Host, a: &Ar, data: Option<&[u8]>) -> Vec<u8> {
        let mut sdu = vec![0; a.input.len];
        let state = |good: bool| if good { IOXS_GOOD } else { IOXS_BAD };
        for &(slot, sub, at) in &a.input.objects {
            let at = at as usize;
            let right = a.right.contains(&slot);
            let len = a.req.expected.iter().find(|e| (e.slot, e.subslot) == (slot, sub)).map_or(0, |e| e.input);
            sdu[at + len] = match (slot, cfg.send) {
                (SEND_SLOT, Some(m)) => {
                    let data = data.filter(|d| right && d.len() == m.len && len == m.len);
                    if let Some(d) = data {
                        sdu[at..at + len].copy_from_slice(d);
                    }
                    state(data.is_some())
                }
                // In STOP nothing takes the outputs.
                (RECV_SLOT, _) => state(right && data.is_some()),
                _ => state(right),
            };
        }
        for &(slot, _, at) in &a.input.iocs {
            sdu[at as usize] = state(a.right.contains(&slot) && (slot == 0 || data.is_some()));
        }
        frames::build_cyclic(&a.req.mac, &host.mac, a.input.frame_id, &sdu, a.counter, data_status::GOOD)
    }
}

/// The device on a network.
pub struct Device {
    core: Arc<Mutex<Core>>,
    net: Arc<Io>,
    running: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

struct Io {
    link: Arc<dyn FrameLink>,
    udp: Box<dyn DatagramSocket>,
}

impl Io {
    fn send(&self, out: Vec<Out>) {
        for o in out {
            // What gets lost is sent again, or missed by the watchdog.
            let _ = match o {
                Out::Frame(f) => self.link.send(&f),
                Out::Udp(p, to) => self.udp.send_to(&p, to),
            };
        }
    }
}

fn lock(core: &Mutex<Core>) -> std::sync::MutexGuard<'_, Core> {
    core.lock().unwrap_or_else(|e| e.into_inner())
}

impl Device {
    pub fn start(cfg: Config, host: Host, link: Arc<dyn FrameLink>, udp: Box<dyn DatagramSocket>) -> Result<Device, String> {
        let core = Arc::new(Mutex::new(Core::new(cfg, host)));
        let net = Arc::new(Io { link, udp });
        let running = Arc::new(AtomicBool::new(true));
        let mut threads = Vec::new();
        type Work = fn(&Mutex<Core>, &Io);
        let work: [(&str, Work); 3] = [
            ("pn-frames", |core, net| match net.link.recv(Duration::from_millis(20)) {
                Ok(Some(f)) => {
                    let out = lock(core).on_frame(&f, Instant::now());
                    net.send(out);
                }
                Ok(None) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }),
            ("pn-setup", |core, net| match net.udp.recv_from(Duration::from_millis(50)) {
                Ok(Some((p, src))) => {
                    let out = lock(core).on_udp(&p, src, Instant::now());
                    net.send(out);
                }
                Ok(None) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }),
            ("pn-cyclic", |core, net| {
                let (out, next) = lock(core).poll(Instant::now());
                net.send(out);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }),
        ];
        for (name, f) in work {
            let (c, n, r) = (core.clone(), net.clone(), running.clone());
            let t = std::thread::Builder::new().name(name.into()).spawn(move || {
                while r.load(Ordering::Relaxed) {
                    f(&c, &n);
                }
            });
            threads.push(t.map_err(|e| format!("cannot start a thread: {e}"))?);
        }
        Ok(Device { core, net, running, threads })
    }

    /// The state for the block, and what came since the last call.
    pub fn received(&self) -> (Net, Received) {
        let mut c = lock(&self.core);
        (c.net(), c.take_received())
    }

    pub fn want(&self, w: Want) {
        let out = lock(&self.core).want(w, Instant::now());
        self.net.send(out);
    }

    /// Messages since the last call.
    pub fn log(&self) -> Vec<String> {
        lock(&self.core).take_log()
    }
}

impl Drop for Device {
    /// Tells the controller that the device leaves.
    fn drop(&mut self) {
        self.want(Want::Off);
        self.running.store(false, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}
