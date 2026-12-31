//! What a controller asks of a device in its connection setup, and the answers. FieldLink
//! has the controller's side of these blocks; the rest is here.

use fieldlink_core::blocks::{bt, IOCR_INPUT, IOCR_OUTPUT};
use fieldlink_core::codec::{blocks, R, W};
use fieldlink_core::net::Mac;
use fieldlink_core::uuid::Uuid;

/// PNIOStatus: ErrorCode, ErrorDecode, ErrorCode1, ErrorCode2.
pub type Status = [u8; 4];
pub const OK: Status = [0; 4];

pub const READ_REQ: u16 = 0x0009;
pub const READ_RES: u16 = 0x8009;
/// Several records in one write.
pub const MULTIPLE_WRITE: u16 = 0xE040;
pub const IM0: u16 = 0xAFF0;

/// A refusal of a connect request: which block (1 AR, 2 IOCR, 3 submodules, 4 alarms,
/// 0x40 the protocol) and which part of it.
pub const fn refuse(block: u8, part: u8) -> Status {
    [0xDB, 0x81, block, part]
}

/// One cyclic connection.
#[derive(Debug, Clone, Default)]
pub struct Cr {
    pub reference: u16,
    pub len: usize,
    pub frame_id: u16,
    pub send_clock: u16,
    pub ratio: u16,
    pub data_hold: u16,
    pub rt_class: u8,
    /// Slot, subslot and place in the frame of the data and of the states.
    pub objects: Vec<(u16, u16, u16)>,
    pub iocs: Vec<(u16, u16, u16)>,
}

#[derive(Debug, Clone, Default)]
pub struct Submodule {
    pub api: u32,
    pub slot: u16,
    pub module: u32,
    pub subslot: u16,
    pub ident: u32,
    pub input: usize,
    pub output: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Connect {
    pub ar_type: u16,
    pub ar_uuid: Uuid,
    pub session: u16,
    pub mac: Mac,
    pub properties: u32,
    /// How long the controller may take for its next step, in 100 ms.
    pub activity_timeout: u16,
    pub name: String,
    pub input: Option<Cr>,
    pub output: Option<Cr>,
    pub expected: Vec<Submodule>,
    pub alarm_ref: u16,
    /// Repeat time of an alarm, in 100 ms, and how often.
    pub alarm_timeout: u16,
    pub alarm_retries: u16,
}

/// A connect request; None: it is damaged.
pub fn parse_connect(args: &[u8]) -> Option<Connect> {
    let mut c = Connect::default();
    let mut ar = false;
    for b in blocks(args).ok()? {
        let mut r = R::new(b.content);
        match b.block_type {
            bt::AR_REQ => parse_ar(&mut r, &mut c).map(|()| ar = true)?,
            bt::IOCR_REQ => {
                let (kind, cr) = parse_iocr(&mut r)?;
                match kind {
                    IOCR_INPUT => c.input = Some(cr),
                    IOCR_OUTPUT => c.output = Some(cr),
                    _ => {}
                }
            }
            bt::EXPECTED_SUB_REQ => parse_expected(&mut r, &mut c.expected)?,
            bt::ALARM_CR_REQ => {
                r.skip(2 + 2 + 4).ok()?;
                c.alarm_timeout = r.u16().ok()?;
                c.alarm_retries = r.u16().ok()?;
                c.alarm_ref = r.u16().ok()?;
            }
            _ => {}
        }
    }
    ar.then_some(c)
}

fn parse_ar(r: &mut R, c: &mut Connect) -> Option<()> {
    c.ar_type = r.u16().ok()?;
    c.ar_uuid = r.uuid().ok()?;
    c.session = r.u16().ok()?;
    c.mac = r.mac().ok()?;
    r.uuid().ok()?;
    c.properties = r.u32().ok()?;
    c.activity_timeout = r.u16().ok()?;
    r.u16().ok()?;
    let n = r.u16().ok()? as usize;
    c.name = String::from_utf8_lossy(r.take(n).ok()?).into_owned();
    Some(())
}

fn parse_iocr(r: &mut R) -> Option<(u16, Cr)> {
    let kind = r.u16().ok()?;
    let mut c = Cr { reference: r.u16().ok()?, ..Cr::default() };
    r.u16().ok()?;
    c.rt_class = (r.u32().ok()? & 0x0F) as u8;
    c.len = r.u16().ok()? as usize;
    c.frame_id = r.u16().ok()?;
    c.send_clock = r.u16().ok()?;
    c.ratio = r.u16().ok()?;
    // Phase, sequence, send offset, watchdog factor.
    r.skip(2 + 2 + 4 + 2).ok()?;
    c.data_hold = r.u16().ok()?;
    // Tag, multicast address.
    r.skip(2 + 6).ok()?;
    let entries = |r: &mut R| -> Option<Vec<(u16, u16, u16)>> {
        let n = r.u16().ok()?;
        (0..n).map(|_| Some((r.u16().ok()?, r.u16().ok()?, r.u16().ok()?))).collect()
    };
    for _ in 0..r.u16().ok()? {
        r.u32().ok()?;
        c.objects.extend(entries(r)?);
        c.iocs.extend(entries(r)?);
    }
    Some((kind, c))
}

fn parse_expected(r: &mut R, out: &mut Vec<Submodule>) -> Option<()> {
    for _ in 0..r.u16().ok()? {
        let api = r.u32().ok()?;
        let slot = r.u16().ok()?;
        let module = r.u32().ok()?;
        r.u16().ok()?;
        for _ in 0..r.u16().ok()? {
            let mut s = Submodule { api, slot, module, subslot: r.u16().ok()?, ident: r.u32().ok()?, ..Submodule::default() };
            let both = r.u16().ok()? & 3 == 3;
            for _ in 0..1 + both as usize {
                let (dir, len) = (r.u16().ok()?, r.u16().ok()? as usize);
                r.skip(2).ok()?;
                if dir == 1 { s.input = len } else { s.output = len }
            }
            out.push(s);
        }
    }
    Some(())
}

/// A module that isn't what the controller expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub api: u32,
    pub slot: u16,
    /// What is there: 0 when nothing is.
    pub ident: u32,
    /// The submodule that is wrong in a module that is right, and what is there.
    pub sub: Option<(u16, u32)>,
}

pub struct ConnectAnswer<'a> {
    pub mac: Mac,
    pub input_frame: u16,
    pub output_frame: u16,
    pub alarm_ref: u16,
    pub differences: &'a [Difference],
}

pub fn connect_response(c: &Connect, a: &ConnectAnswer) -> Vec<u8> {
    let mut w = W::new();
    w.block(bt::AR_RES, |w| {
        w.u16(c.ar_type).uuid(&c.ar_uuid).u16(c.session).bytes(&a.mac).u16(0x8892);
    });
    for (kind, cr, frame) in [(IOCR_INPUT, &c.input, a.input_frame), (IOCR_OUTPUT, &c.output, a.output_frame)] {
        w.block(bt::IOCR_RES, |w| {
            w.u16(kind).u16(cr.as_ref().map_or(0, |c| c.reference)).u16(frame);
        });
    }
    w.block(bt::ALARM_CR_RES, |w| {
        w.u16(1).u16(a.alarm_ref).u16(200);
    });
    if !a.differences.is_empty() {
        let mut apis: Vec<u32> = a.differences.iter().map(|d| d.api).collect();
        apis.sort_unstable();
        apis.dedup();
        w.block(bt::MODULE_DIFF, |w| {
            w.u16(apis.len() as u16);
            for api in apis {
                let list: Vec<_> = a.differences.iter().filter(|d| d.api == api).collect();
                w.u32(api).u16(list.len() as u16);
                for d in list {
                    w.u16(d.slot).u32(d.ident);
                    match d.sub {
                        // The right module, with a wrong (2) or missing (3) submodule.
                        Some((n, ident)) => w.u16(2).u16(1).u16(n).u32(ident).u16(0x8000 | ((if ident == 0 { 3 } else { 2 }) << 11)),
                        None => w.u16((d.ident != 0) as u16).u16(0),
                    };
                }
            }
        });
    }
    w.buf
}

/// A record to read.
pub struct Read {
    pub seq: u16,
    pub ar_uuid: Uuid,
    pub api: u32,
    pub slot: u16,
    pub subslot: u16,
    pub index: u16,
    pub len: u32,
}

pub fn parse_read(args: &[u8]) -> Option<Read> {
    let b = blocks(args).ok()?.into_iter().next().filter(|b| b.block_type == READ_REQ)?;
    let mut r = R::new(b.content);
    let mut q = Read { seq: r.u16().ok()?, ar_uuid: r.uuid().ok()?, api: r.u32().ok()?, slot: r.u16().ok()?, subslot: r.u16().ok()?, index: 0, len: 0 };
    r.skip(2).ok()?;
    q.index = r.u16().ok()?;
    q.len = r.u32().ok()?;
    Some(q)
}

pub fn read_response(q: &Read, data: &[u8]) -> Vec<u8> {
    let mut w = W::new();
    w.block(READ_RES, |w| {
        w.u16(q.seq).uuid(&q.ar_uuid).u32(q.api).u16(q.slot).u16(q.subslot).zeros(2).u16(q.index).u32(data.len() as u32).zeros(4 + 20);
    });
    w.bytes(data);
    w.buf
}

/// I&M0: what the device is.
pub struct Identity<'a> {
    pub vendor_id: u16,
    pub order: &'a str,
    pub serial: &'a str,
    pub version: (u8, u8, u8),
}

pub fn im0(i: &Identity) -> Vec<u8> {
    let text = |s: &str, n: usize| {
        let mut v: Vec<u8> = s.bytes().filter(|b| (0x20..0x7F).contains(b)).take(n).collect();
        v.resize(n, b' ');
        v
    };
    let mut w = W::new();
    w.block(0x0020, |w| {
        w.u16(i.vendor_id).bytes(&text(i.order, 20)).bytes(&text(i.serial, 16)).u16(1);
        w.u8(b'V').u8(i.version.0).u8(i.version.1).u8(i.version.2);
        // Revision counter, profile and its type, version of I&M, only I&M0.
        w.u16(0).u16(0).u16(0).u16(0x0101).u16(0);
    });
    w.buf
}
