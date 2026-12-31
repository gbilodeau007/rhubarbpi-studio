//! DCP: how a device is found by its name of station and told its IP address.
//!
//! Both are the project's and the Raspberry Pi's here, so a request to change them is
//! refused, and the same value is taken as done.

use super::Host;
use fieldlink_core::dcp::{self, opt, sub, DcpPdu};
use fieldlink_core::frames::{self, frame_id, RtFrame};
use plc_vm::pndev::error;
use std::net::Ipv4Addr;
use std::time::Duration;

/// "Set not possible by local reasons".
const NOT_POSSIBLE: u8 = 5;
const NOT_SUPPORTED: u8 = 1;
const ALIAS: u8 = 0x08;

/// What a DCP request says of the device.
pub struct Me<'a> {
    pub host: &'a Host,
    pub name: &'a str,
    pub product: &'a str,
    pub vendor_id: u16,
    pub device_id: u16,
}

/// What comes of a request.
#[derive(Default)]
pub struct Answer {
    /// A frame to send after a while.
    pub frame: Option<(Duration, Vec<u8>)>,
    /// Something to tell the user, and the error it means.
    pub notes: Vec<(i16, String)>,
}

impl Me<'_> {
    fn ids(&self) -> [u8; 4] {
        let (v, d) = (self.vendor_id.to_be_bytes(), self.device_id.to_be_bytes());
        [v[0], v[1], d[0], d[1]]
    }

    fn ip(&self) -> [u8; 12] {
        let mut b = [0; 12];
        for (to, a) in b.as_chunks_mut::<4>().0.iter_mut().zip([self.host.ip, self.host.netmask, self.host.gateway]) {
            to.copy_from_slice(&a.octets());
        }
        b
    }

    /// The value of an option, with the block information it starts with; None: not known.
    fn value(&self, option: u8, suboption: u8) -> Option<(u16, Vec<u8>)> {
        Some(match (option, suboption) {
            (opt::IP, sub::IP_MAC) => (0, self.host.mac.to_vec()),
            // An IP address is set.
            (opt::IP, sub::IP_PARAM) => (1, self.ip().to_vec()),
            (opt::DEVICE, sub::DEV_VENDOR) => (0, self.product.as_bytes().to_vec()),
            (opt::DEVICE, sub::DEV_NAME) => (0, self.name.as_bytes().to_vec()),
            (opt::DEVICE, sub::DEV_ID) => (0, self.ids().to_vec()),
            // An IO device.
            (opt::DEVICE, sub::DEV_ROLE) => (0, vec![1, 0]),
            (opt::DEVICE, sub::DEV_INSTANCE) => (0, crate::INSTANCE.to_be_bytes().to_vec()),
            (opt::DEVICE, sub::DEV_OPTIONS) => (0, OPTIONS.iter().flat_map(|&(o, s)| [o, s]).collect()),
            _ => return None,
        })
    }

    fn matches(&self, p: &DcpPdu) -> bool {
        !p.blocks.is_empty()
            && p.blocks.iter().all(|b| match (b.option, b.suboption) {
                (opt::ALL, _) => true,
                (opt::DEVICE, ALIAS) => false,
                (o, s) => self.value(o, s).is_some_and(|(_, v)| v == b.data),
            })
    }

    pub fn on_frame(&self, rt: &RtFrame) -> Answer {
        let mut a = Answer::default();
        match rt.frame_id {
            frame_id::DCP_IDENTIFY_REQ => {
                let Some(p) = dcp::parse(rt).filter(|p| p.service_id == dcp::SVC_IDENTIFY && p.service_type == dcp::TYPE_REQUEST && self.matches(p)) else { return a };
                let mut blocks = Vec::new();
                for &(o, s) in OPTIONS.iter().filter(|(o, s)| (*o, *s) != (opt::IP, sub::IP_MAC)) {
                    if let Some((info, v)) = self.value(o, s) {
                        put(&mut blocks, o, s, info, &v);
                    }
                }
                // So that a thousand devices don't answer at once.
                let steps = u16::from_be_bytes([self.host.mac[4], self.host.mac[5]]) % p.response_delay.max(1);
                a.frame = Some((Duration::from_millis(10 * steps as u64), self.reply(&p, frame_id::DCP_IDENTIFY_RES, dcp::SVC_IDENTIFY, &blocks)));
            }
            frame_id::DCP_GET_SET if rt.dst == self.host.mac && rt.payload.get(1) == Some(&dcp::TYPE_REQUEST) => match rt.payload[0] {
                dcp::SVC_GET => {
                    let n = rt.payload.get(8..10).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize);
                    let mut blocks = Vec::new();
                    for q in rt.payload.get(10..10 + n).unwrap_or_default().as_chunks::<2>().0 {
                        match self.value(q[0], q[1]) {
                            Some((info, v)) => put(&mut blocks, q[0], q[1], info, &v),
                            None => put_result(&mut blocks, q[0], q[1], NOT_SUPPORTED),
                        }
                    }
                    if let Some(p) = header(rt) {
                        a.frame = Some((Duration::ZERO, self.reply(&p, frame_id::DCP_GET_SET, dcp::SVC_GET, &blocks)));
                    }
                }
                dcp::SVC_SET => {
                    let Some(p) = dcp::parse(rt) else { return a };
                    let mut blocks = Vec::new();
                    for b in &p.blocks {
                        let result = self.set(b.option, b.suboption, b.data.get(2..).unwrap_or_default(), &mut a.notes);
                        put_result(&mut blocks, b.option, b.suboption, result);
                    }
                    a.frame = Some((Duration::ZERO, self.reply(&p, frame_id::DCP_GET_SET, dcp::SVC_SET, &blocks)));
                }
                _ => {}
            },
            _ => {}
        }
        a
    }

    fn set(&self, option: u8, suboption: u8, v: &[u8], notes: &mut Vec<(i16, String)>) -> u8 {
        match (option, suboption) {
            (opt::DEVICE, sub::DEV_NAME) if v == self.name.as_bytes() => 0,
            (opt::DEVICE, sub::DEV_NAME) => {
                notes.push((error::NAME, format!("refused the name '{}': set the name of station in the project", String::from_utf8_lossy(v))));
                NOT_POSSIBLE
            }
            (opt::IP, sub::IP_PARAM) if v.len() >= 12 => {
                let ip = Ipv4Addr::new(v[0], v[1], v[2], v[3]);
                if ip == self.host.ip {
                    return 0;
                }
                notes.push((
                    error::ADDRESS,
                    format!("the controller wants to give it the IP address {ip}, but the Raspberry Pi has {}: set {} in the controller's project, or change the Pi's address", self.host.ip, self.host.ip),
                ));
                NOT_POSSIBLE
            }
            (opt::CONTROL, sub::CTRL_SIGNAL) => {
                notes.push((error::NONE, "asked to flash its light: a Raspberry Pi has none for this".into()));
                0
            }
            (opt::CONTROL, sub::CTRL_START | sub::CTRL_STOP) => 0,
            (opt::CONTROL, _) => NOT_POSSIBLE,
            _ => NOT_SUPPORTED,
        }
    }

    fn reply(&self, p: &DcpPdu, frame: u16, service: u8, blocks: &[u8]) -> Vec<u8> {
        let mut b = vec![service, dcp::TYPE_RESPONSE_OK];
        b.extend_from_slice(&p.xid.to_be_bytes());
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(&(blocks.len() as u16).to_be_bytes());
        b.extend_from_slice(blocks);
        frames::build(&p.src, &self.host.mac, frame, &b)
    }
}

const OPTIONS: [(u8, u8); 8] = [
    (opt::IP, sub::IP_MAC),
    (opt::DEVICE, sub::DEV_VENDOR),
    (opt::DEVICE, sub::DEV_NAME),
    (opt::DEVICE, sub::DEV_ID),
    (opt::DEVICE, sub::DEV_ROLE),
    (opt::DEVICE, sub::DEV_OPTIONS),
    (opt::DEVICE, sub::DEV_INSTANCE),
    (opt::IP, sub::IP_PARAM),
];

/// The header of a request whose blocks are only options.
fn header(rt: &RtFrame) -> Option<DcpPdu> {
    let x = rt.payload.get(2..6)?;
    Some(DcpPdu { src: rt.src, dst: rt.dst, frame_id: rt.frame_id, service_id: rt.payload[0], service_type: rt.payload[1], xid: u32::from_be_bytes([x[0], x[1], x[2], x[3]]), response_delay: 0, blocks: Vec::new() })
}

fn put(out: &mut Vec<u8>, option: u8, suboption: u8, info: u16, v: &[u8]) {
    out.extend_from_slice(&[option, suboption]);
    out.extend_from_slice(&(v.len() as u16 + 2).to_be_bytes());
    out.extend_from_slice(&info.to_be_bytes());
    out.extend_from_slice(v);
    if v.len() % 2 == 1 {
        out.push(0);
    }
}

fn put_result(out: &mut Vec<u8>, option: u8, suboption: u8, result: u8) {
    out.extend_from_slice(&[opt::CONTROL, sub::CTRL_RESPONSE, 0, 3, option, suboption, result, 0]);
}
