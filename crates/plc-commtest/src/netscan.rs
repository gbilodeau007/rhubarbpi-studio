//! Finds the Ethernet devices on one network adapter, whatever subnet they are in.
//!
//! Everything is done with raw Ethernet frames, so neither the PC's IP address nor its
//! routes matter:
//! * Profinet DCP identify: every Profinet station answers with its name and address.
//! * ARP for each address of the ranges to search. Outside the PC's own subnet the request
//!   has no sender address (an ARP probe, RFC 5227), so no device stores a wrong entry.
//! * An IPv6 ping to all nodes, and listening (ARP, broadcasts, LLDP), which show devices
//!   whose address is in none of the ranges; the subnet of such an address is searched too.
//! * Names: DCP, else LLDP, mDNS or NetBIOS.
//!
//! It only asks: nothing on any device is changed.

use fieldlink_core::dcp;
use fieldlink_core::frames::{self, frame_id};
use fieldlink_core::net::{FrameLink, Mac};
use std::collections::{HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const BROADCAST: Mac = [0xFF; 6];
const LLDP_MULTICAST: Mac = [0x01, 0x80, 0xC2, 0x00, 0x00, 0x0E];
const MDNS_MAC: Mac = [0x01, 0x00, 0x5E, 0x00, 0x00, 0xFB];
const MDNS_IP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const ARP: u16 = 0x0806;
const IPV4: u16 = 0x0800;
const IPV6: u16 = 0x86DD;
const LLDP: u16 = 0x88CC;
const MDNS_PORT: u16 = 5353;
const NETBIOS_PORT: u16 = 137;
/// Requests per second: low enough not to load controllers and drives on the network.
const RATE: u32 = 500;
/// How long to listen after the last request (Profinet stations send LLDP every 5 s).
const LISTEN: Duration = Duration::from_secs(6);
/// The most addresses one scan searches.
pub const MAX_ADDRESSES: usize = 1 << 17;
/// The most subnets searched because a device there was heard.
const MAX_LEARNED: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Profinet {
    pub vendor_id: u16,
    pub device_id: u16,
    pub role: u8,
    pub station_type: String,
}

impl Profinet {
    pub fn role_text(&self) -> String {
        let roles: Vec<&str> = [(1, "IO device"), (2, "IO controller"), (4, "multidevice"), (8, "supervisor")].iter().filter(|(b, _)| self.role & b != 0).map(|(_, t)| *t).collect();
        roles.join(", ")
    }
}

/// Where a name came from; a later one wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum NameSource {
    #[default]
    None,
    NetBios,
    Mdns,
    Lldp,
    Dcp,
}

impl NameSource {
    pub fn text(self) -> &'static str {
        match self {
            NameSource::None => "",
            NameSource::NetBios => "NetBIOS name",
            NameSource::Mdns => "mDNS name",
            NameSource::Lldp => "LLDP name",
            NameSource::Dcp => "Profinet name of station",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Device {
    pub mac: Mac,
    pub ips: Vec<Ipv4Addr>,
    pub name: String,
    pub name_source: NameSource,
    /// Set when it answered as a Profinet station.
    pub profinet: Option<Profinet>,
}

#[derive(Debug, Default)]
pub struct Progress {
    pub devices: Vec<Device>,
    pub sent: usize,
    pub total: usize,
    pub listening: bool,
    pub done: bool,
    pub error: Option<String>,
    /// Subnets searched because a device there was heard.
    pub learned: Vec<Ipv4Addr>,
}

pub struct Scan {
    progress: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
}

impl Scan {
    /// Starts a scan; `own` is the adapter's IPv4 address and prefix length.
    pub fn start(link: Arc<dyn FrameLink>, own: Option<(Ipv4Addr, u8)>, ranges: Vec<Ipv4Addr>) -> Scan {
        let scan = Scan { progress: Arc::default(), stop: Arc::default() };
        let (progress, stop) = (scan.progress.clone(), scan.stop.clone());
        std::thread::spawn(move || {
            let result = Worker::new(&*link, own, &progress, ranges).run(&stop);
            let mut p = lock(&progress);
            p.error = result.err().map(|e| e.to_string());
            p.done = true;
        });
        scan
    }

    pub fn progress(&self) -> MutexGuard<'_, Progress> {
        lock(&self.progress)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.stop();
    }
}

fn lock(p: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn in_subnet(ip: Ipv4Addr, own: (Ipv4Addr, u8)) -> bool {
    let mask = u32::MAX.checked_shl(32 - u32::from(own.1.min(32))).unwrap_or(0);
    u32::from(ip) & mask == u32::from(own.0) & mask
}

/// The host addresses of a subnet (all of them for /31 and /32).
fn hosts(ip: Ipv4Addr, prefix: u8) -> impl Iterator<Item = Ipv4Addr> {
    let size = 1u64 << (32 - u32::from(prefix.min(32)));
    let first = u64::from(u32::from(ip)) & !(size - 1);
    let edge = u64::from(size > 2);
    (first + edge..first + size - edge).map(|a| Ipv4Addr::from(a as u32))
}

/// Reads "192.168.0.0/24, 10.0.0.1-10.0.0.50, 172.16.5.9" into addresses.
pub fn parse_ranges(text: &str) -> Result<Vec<Ipv4Addr>, String> {
    let mut out = Vec::new();
    for part in text.split([',', ';', ' ', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let bad = || format!("\"{part}\" is not a subnet (192.168.0.0/24), a range (10.0.0.1-10.0.0.50) or an address");
        let ip = |s: &str| s.trim().parse::<Ipv4Addr>().map_err(|_| bad());
        let too_many = || format!("\"{part}\" has too many addresses: search at most {MAX_ADDRESSES} at a time (a /16 is 65536)");
        if let Some((a, p)) = part.split_once('/') {
            let (a, p) = (ip(a)?, p.trim().parse::<u8>().ok().filter(|p| *p <= 32).ok_or_else(bad)?);
            if p < 15 {
                return Err(too_many());
            }
            out.extend(hosts(a, p));
        } else if let Some((a, b)) = part.split_once('-') {
            let (a, b) = (u32::from(ip(a)?), u32::from(ip(b)?));
            if b < a {
                return Err(bad());
            }
            if (b - a) as usize >= MAX_ADDRESSES {
                return Err(too_many());
            }
            out.extend((a..=b).map(Ipv4Addr::from));
        } else {
            out.push(ip(part)?);
        }
        if out.len() > MAX_ADDRESSES {
            return Err(too_many());
        }
    }
    Ok(out)
}

/// The addresses of the adapter's own subnet, or of the /22 around it if it is larger.
pub fn own_range(own: (Ipv4Addr, u8)) -> Vec<Ipv4Addr> {
    hosts(own.0, own.1.max(22)).collect()
}

fn ethernet(dst: &Mac, src: &Mac, ethertype: u16, payload: &[u8]) -> Vec<u8> {
    let mut f = [&dst[..], &src[..], &ethertype.to_be_bytes(), payload].concat();
    f.resize(f.len().max(60), 0);
    f
}

fn arp_request(src: &Mac, sender: Ipv4Addr, target: Ipv4Addr) -> Vec<u8> {
    let p = [&[0, 1, 8, 0, 6, 4, 0, 1], &src[..], &sender.octets(), &[0; 6], &target.octets()].concat();
    ethernet(&BROADCAST, src, ARP, &p)
}

fn checksum(parts: &[&[u8]]) -> u16 {
    let data = parts.concat();
    let mut sum: u32 = data.chunks(2).map(|c| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0))).sum();
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

fn udp(dst: &Mac, src: &Mac, from: (Ipv4Addr, u16), to: (Ipv4Addr, u16), data: &[u8]) -> Vec<u8> {
    let len = (8 + data.len()) as u16;
    let ttl = if to.0 == MDNS_IP { 255 } else { 64 };
    let mut ip = [&[0x45, 0], &(20 + len).to_be_bytes()[..], &[0, 0, 0, 0, ttl, 17, 0, 0], &from.0.octets(), &to.0.octets()].concat();
    let sum = checksum(&[&ip]);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    // UDP checksum 0: not used (allowed for IPv4).
    let head = [from.1.to_be_bytes(), to.1.to_be_bytes(), len.to_be_bytes(), [0, 0]].concat();
    ethernet(dst, src, IPV4, &[&ip, &head, data].concat())
}

/// An IPv6 ping to all nodes from the link-local address made of the MAC. The nodes that
/// answer show their MAC, at the latest when they ask for ours.
fn ping_all_nodes(src: &Mac) -> Vec<u8> {
    let from = [&[0xFE, 0x80, 0, 0, 0, 0, 0, 0, src[0] ^ 2, src[1], src[2], 0xFF, 0xFE], &src[3..]].concat();
    let mut to = [0u8; 16];
    (to[0], to[1], to[15]) = (0xFF, 0x02, 1);
    let mut icmp = [128, 0, 0, 0, 0x52, 0x50, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    let sum = checksum(&[&from, &to, &[0, 0, 0, icmp.len() as u8, 0, 0, 0, 58], &icmp]);
    icmp[2..4].copy_from_slice(&sum.to_be_bytes());
    let p = [&[0x60, 0, 0, 0, 0, icmp.len() as u8, 58, 255], &from[..], &to, &icmp].concat();
    ethernet(&[0x33, 0x33, 0, 0, 0, 1], src, IPV6, &p)
}

fn dns_query(name: &[&str], kind: u16) -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&kind.to_be_bytes());
    q.extend_from_slice(&[0, 1]);
    q
}

/// "What is the name of this address?"
fn mdns_reverse_query(ip: Ipv4Addr) -> Vec<u8> {
    let [a, b, c, d] = ip.octets().map(|o| o.to_string());
    dns_query(&[&d, &c, &b, &a, "in-addr", "arpa"], 12)
}

/// A NetBIOS node status request ("*").
fn netbios_query() -> Vec<u8> {
    let name = format!("CK{}", "A".repeat(30));
    let mut q = dns_query(&[&name], 0x21);
    q[1] = 1;
    q
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn ip_at(b: &[u8], at: usize) -> Option<Ipv4Addr> {
    let b: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
    Some(b.into())
}

fn mac_at(b: &[u8], at: usize) -> Option<Mac> {
    b.get(at..at + 6)?.try_into().ok()
}

/// A DNS name at `at` (following compression pointers) and where the next field starts.
fn dns_name(m: &[u8], mut at: usize) -> Option<(String, usize)> {
    let (mut labels, mut next) = (Vec::new(), None);
    // Each step reads a label or follows a pointer; the limit ends pointer loops.
    for _ in 0..64 {
        let n = usize::from(*m.get(at)?);
        if n == 0 {
            return Some((labels.join("."), next.unwrap_or(at + 1)));
        } else if n >= 0xC0 {
            next = next.or(Some(at + 2));
            at = (n & 0x3F) << 8 | usize::from(*m.get(at + 1)?);
        } else {
            labels.push(String::from_utf8_lossy(m.get(at + 1..at + 1 + n)?).into_owned());
            at += 1 + n;
        }
    }
    None
}

/// The host names in a DNS response, each with its IPv4 address.
fn dns_hosts(m: &[u8]) -> Vec<(Ipv4Addr, String)> {
    let mut out = Vec::new();
    let mut read = || {
        if be16(m, 2)? & 0x8000 == 0 {
            return None; // a query
        }
        let mut at = 12;
        for _ in 0..be16(m, 4)? {
            at = dns_name(m, at)?.1 + 4;
        }
        for _ in 0..u32::from(be16(m, 6)?) + u32::from(be16(m, 8)?) + u32::from(be16(m, 10)?) {
            let (name, a) = dns_name(m, at)?;
            let (kind, len) = (be16(m, a)?, usize::from(be16(m, a + 8)?));
            let data = a + 10;
            match kind {
                1 if len == 4 => out.push((ip_at(m, data)?, name)),
                12 => {
                    let mut octets: Vec<&str> = name.strip_suffix(".in-addr.arpa").unwrap_or("").split('.').collect();
                    octets.reverse();
                    if let Ok(ip) = octets.join(".").parse() {
                        out.push((ip, dns_name(m, data)?.0));
                    }
                }
                _ => {}
            }
            at = data + len;
        }
        Some(())
    };
    read();
    out.retain(|(_, n)| !n.is_empty());
    for (_, n) in &mut out {
        if let Some(short) = n.strip_suffix(".local") {
            *n = short.to_string();
        }
    }
    out
}

/// The computer name in a NetBIOS node status response.
fn netbios_name(m: &[u8]) -> Option<String> {
    if be16(m, 2)? & 0x8000 == 0 || be16(m, 6)? == 0 {
        return None;
    }
    let (_, at) = dns_name(m, 12)?;
    if be16(m, at)? != 0x21 {
        return None;
    }
    let names = m.get(at + 10..)?;
    // 18 bytes each: 15 of name, its type (0 = computer) and flags (bit 15 = group).
    names.get(1..)?.as_chunks::<18>().0.iter().take(names[0].into()).find(|n| n[15] == 0 && n[16] & 0x80 == 0).map(|n| String::from_utf8_lossy(&n[..15]).trim().to_string()).filter(|n| !n.is_empty())
}

#[derive(Debug, Default, PartialEq)]
struct LldpInfo {
    /// The device's own MAC: a frame comes from the MAC of one of its ports.
    chassis: Option<Mac>,
    name: String,
    ip: Option<Ipv4Addr>,
}

fn parse_lldp(mut p: &[u8]) -> LldpInfo {
    let mut info = LldpInfo::default();
    while let Some(head) = be16(p, 0) {
        let (kind, len) = (head >> 9, usize::from(head & 0x1FF));
        let Some(v) = p.get(2..2 + len).filter(|_| kind != 0) else { break };
        match kind {
            1 if v.first() == Some(&4) => info.chassis = info.chassis.or(mac_at(v, 1)),
            5 => info.name = String::from_utf8_lossy(v).trim_matches(['\0', ' ']).to_string(),
            // Management address: length, then 1 = IPv4.
            8 if v.starts_with(&[5, 1]) => info.ip = info.ip.or(ip_at(v, 2)),
            // Profinet's own TLV: the chassis MAC.
            127 if v.starts_with(&[0x00, 0x0E, 0xCF, 5]) => info.chassis = mac_at(v, 4),
            _ => {}
        }
        p = &p[2 + len..];
    }
    info
}

struct Worker<'a> {
    link: &'a dyn FrameLink,
    mac: Mac,
    own: Option<(Ipv4Addr, u8)>,
    progress: &'a Mutex<Progress>,
    /// Addresses to ask for, and those of the second round.
    queue: VecDeque<Ipv4Addr>,
    again: Vec<Ipv4Addr>,
    asked: HashSet<Ipv4Addr>,
    /// Name requests to send.
    names: VecDeque<Vec<u8>>,
}

impl<'a> Worker<'a> {
    fn new(link: &'a dyn FrameLink, own: Option<(Ipv4Addr, u8)>, progress: &'a Mutex<Progress>, ranges: Vec<Ipv4Addr>) -> Self {
        let mut w = Worker { link, mac: link.mac(), own, progress, queue: VecDeque::new(), again: Vec::new(), asked: HashSet::new(), names: VecDeque::new() };
        w.search(ranges);
        w
    }

    fn search(&mut self, ips: impl IntoIterator<Item = Ipv4Addr>) {
        for ip in ips {
            if self.own.is_none_or(|o| o.0 != ip) && self.asked.insert(ip) {
                self.queue.push_back(ip);
                self.again.push(ip);
            }
        }
        lock(self.progress).total = 2 * self.asked.len();
    }

    /// The requests every device answers at once.
    fn ask_all(&self, round: u32) -> std::io::Result<()> {
        self.link.send(&dcp::identify_request(&self.mac, 0x5250_0000 + round, None))?;
        self.link.send(&ping_all_nodes(&self.mac))?;
        if let Some((ip, _)) = self.own {
            let q = dns_query(&["_services", "_dns-sd", "_udp", "local"], 12);
            self.link.send(&udp(&MDNS_MAC, &self.mac, (ip, MDNS_PORT), (MDNS_IP, MDNS_PORT), &q))?;
        }
        Ok(())
    }

    fn run(mut self, stop: &AtomicBool) -> std::io::Result<()> {
        let gap = Duration::from_secs(1) / RATE;
        let mut next_send = Instant::now();
        let (mut round, mut next_round) = (0, Instant::now());
        let mut quiet_since = None;
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if round < 3 && now >= next_round {
                self.ask_all(round)?;
                round += 1;
                next_round = now + Duration::from_millis(1500);
            }
            // After a delay, do not catch up with a burst.
            next_send = next_send.max(now.checked_sub(gap * 10).unwrap_or(now));
            while next_send <= now {
                if let Some(f) = self.names.pop_front() {
                    self.link.send(&f)?;
                } else if let Some(ip) = self.queue.pop_front() {
                    // Our address only where it belongs: elsewhere devices would store it.
                    let sender = self.own.filter(|o| in_subnet(ip, *o)).map_or(Ipv4Addr::UNSPECIFIED, |o| o.0);
                    self.link.send(&arp_request(&self.mac, sender, ip))?;
                    lock(self.progress).sent += 1;
                } else {
                    break;
                }
                next_send += gap;
            }
            if self.queue.is_empty() && !self.again.is_empty() {
                // The second round, for requests or answers that were lost.
                let again = std::mem::take(&mut self.again);
                let mut p = lock(self.progress);
                let known: HashSet<Ipv4Addr> = p.devices.iter().flat_map(|d| d.ips.iter().copied()).collect();
                self.queue = again.into_iter().filter(|ip| !known.contains(ip)).collect();
                p.total = p.sent + self.queue.len();
            }
            if self.queue.is_empty() && self.names.is_empty() && round == 3 {
                if quiet_since.get_or_insert(now).elapsed() >= LISTEN {
                    break;
                }
            } else {
                quiet_since = None;
            }
            lock(self.progress).listening = quiet_since.is_some();
            // Take what has arrived, but keep sending on a busy network.
            let until = now + Duration::from_millis(20);
            let mut wait = Duration::from_millis(2);
            while let Some(f) = self.link.recv(wait)? {
                self.received(&f);
                if Instant::now() >= until {
                    break;
                }
                wait = Duration::ZERO;
            }
        }
        Ok(())
    }

    /// Records a device, and what is known of it now.
    fn device(&mut self, mac: Mac, ip: Option<Ipv4Addr>, f: impl FnOnce(&mut Device)) {
        if mac[0] & 1 != 0 || mac == [0; 6] || mac == self.mac {
            return;
        }
        let ip = ip.filter(|ip| !ip.is_unspecified() && !ip.is_broadcast() && !ip.is_multicast() && !ip.is_loopback());
        let mut new_ip = None;
        {
            let mut p = lock(self.progress);
            let at = p.devices.iter().position(|d| d.mac == mac).unwrap_or_else(|| {
                p.devices.push(Device { mac, ..Default::default() });
                p.devices.len() - 1
            });
            let d = &mut p.devices[at];
            if let Some(ip) = ip
                && !d.ips.contains(&ip)
            {
                d.ips.push(ip);
                new_ip = Some(ip);
            }
            f(d);
        }
        if let Some(ip) = new_ip {
            self.address_found(mac, ip);
        }
    }

    /// Asks a new address for its name, and searches its subnet if that is a new one.
    fn address_found(&mut self, mac: Mac, ip: Ipv4Addr) {
        if let Some((own, _)) = self.own {
            self.names.push_back(udp(&MDNS_MAC, &self.mac, (own, MDNS_PORT), (MDNS_IP, MDNS_PORT), &mdns_reverse_query(ip)));
        }
        // A NetBIOS answer comes back to our address, so only from our subnet.
        if let Some(own) = self.own.filter(|o| in_subnet(ip, *o)) {
            self.names.push_back(udp(&mac, &self.mac, (own.0, NETBIOS_PORT), (ip, NETBIOS_PORT), &netbios_query()));
        }
        if ip.is_private() && !self.asked.contains(&ip) && self.own.is_none_or(|o| !in_subnet(ip, o)) {
            let net = hosts(ip, 24).next().map_or(ip, |h| Ipv4Addr::from(u32::from(h) - 1));
            {
                let mut p = lock(self.progress);
                if p.learned.len() >= MAX_LEARNED || p.learned.contains(&net) {
                    return;
                }
                p.learned.push(net);
            }
            self.search(hosts(ip, 24));
        }
    }

    fn name(d: &mut Device, name: &str, source: NameSource) {
        if !name.is_empty() && source >= d.name_source {
            d.name = name.to_string();
            d.name_source = source;
        }
    }

    fn received(&mut self, f: &[u8]) {
        let (Some(dst), Some(src), Some(mut ethertype)) = (mac_at(f, 0), mac_at(f, 6), be16(f, 12)) else { return };
        if src == self.mac {
            return;
        }
        let mut at = 14;
        if ethertype == frames::ETHERTYPE_VLAN {
            let Some(inner) = be16(f, 16) else { return };
            (ethertype, at) = (inner, 18);
        }
        let p = &f[at..];
        match ethertype {
            frames::ETHERTYPE_RT => self.received_profinet(f),
            LLDP if dst == LLDP_MULTICAST => {
                let info = parse_lldp(p);
                self.device(info.chassis.unwrap_or(src), info.ip, |d| Self::name(d, &info.name, NameSource::Lldp));
            }
            // Requests and answers both show their sender. The sender inside the ARP data
            // counts: a Wi-Fi bridge puts its own MAC on the frame.
            ARP => {
                if let (Some(mac), Some(ip)) = (mac_at(p, 8), ip_at(p, 14))
                    && p.starts_with(&[0, 1, 8, 0, 6, 4])
                {
                    self.device(mac, Some(ip), |_| {});
                }
            }
            IPV4 => self.received_ipv4(dst, src, p),
            IPV6 => self.device(src, None, |_| {}),
            _ => {}
        }
    }

    fn received_profinet(&mut self, f: &[u8]) {
        let Some(rt) = frames::parse(f) else { return };
        let answer = rt.frame_id == frame_id::DCP_IDENTIFY_RES || rt.frame_id == frame_id::DCP_HELLO;
        let Some(pdu) = dcp::parse(&rt).filter(|_| answer) else { return };
        let s = dcp::device_from_identify(&pdu);
        self.device(s.mac, Some(s.ip), |d| {
            Self::name(d, &s.name, NameSource::Dcp);
            // Hello has fewer fields: it does not replace an identify answer.
            if d.profinet.is_none() || rt.frame_id == frame_id::DCP_IDENTIFY_RES {
                d.profinet = Some(Profinet { vendor_id: s.vendor_id, device_id: s.device_id, role: s.role, station_type: s.type_of_station.trim_matches(['\0', ' ']).to_string() });
            }
        });
    }

    fn received_ipv4(&mut self, dst: Mac, src: Mac, p: &[u8]) {
        let (Some(from), Some(to)) = (ip_at(p, 12), ip_at(p, 16)) else { return };
        // The source address belongs to the source MAC only if no router was in between:
        // sure for a broadcast or link-local multicast, not for other traffic.
        let local = dst == BROADCAST || (dst[0] & 1 != 0 && to.octets()[..3] == [224, 0, 0]);
        self.device(src, local.then_some(from), |_| {});
        let head = usize::from(p[0] & 0x0F) * 4;
        if p[9] != 17 || be16(p, 6).is_none_or(|v| v & 0x1FFF != 0) {
            return;
        }
        let Some(data) = p.get(head + 8..) else { return };
        match be16(p, head) {
            Some(MDNS_PORT) => {
                for (ip, name) in dns_hosts(data) {
                    let known = lock(self.progress).devices.iter().find(|d| d.ips.contains(&ip)).map(|d| d.mac);
                    if let Some(mac) = known {
                        self.device(mac, None, |d| Self::name(d, &name, NameSource::Mdns));
                    }
                }
            }
            Some(NETBIOS_PORT) => {
                if let Some(name) = netbios_name(data) {
                    self.device(src, None, |d| Self::name(d, &name, NameSource::NetBios));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fieldlink_core::net::memory::MemoryHub;
    use fieldlink_core::rpc::RPC_PORT;
    use fieldlink_core::sim::{SimConfig, SimDevice};
    use std::net::SocketAddrV4;

    const PC: Mac = [2, 0, 0, 0, 0, 1];

    #[test]
    fn ranges() {
        assert_eq!(parse_ranges("192.168.0.0/24").unwrap().len(), 254);
        assert_eq!(parse_ranges("10.0.0.1-10.0.0.3, 172.16.5.9").unwrap(), ["10.0.0.1", "10.0.0.2", "10.0.0.3", "172.16.5.9"].map(|s| s.parse::<Ipv4Addr>().unwrap()));
        assert_eq!(parse_ranges("10.1.2.3/32").unwrap().len(), 1);
        assert_eq!(parse_ranges("255.255.255.0/24").unwrap().len(), 254);
        assert!(parse_ranges(" ").unwrap().is_empty());
        for bad in ["10.0.0.0/8", "0.0.0.0/0", "10.0.0.0/33", "10.0.0.9-10.0.0.1", "0.0.0.0-255.255.255.255", "plc"] {
            assert!(parse_ranges(bad).is_err(), "{bad}");
        }
        assert_eq!(own_range(("10.9.8.7".parse().unwrap(), 8)).len(), 1022);
        assert!(in_subnet([10, 0, 1, 2].into(), ([10, 0, 9, 9].into(), 16)));
        assert!(!in_subnet([10, 1, 1, 2].into(), ([10, 0, 9, 9].into(), 16)));
    }

    #[test]
    fn names_from_answers() {
        // mDNS: a PTR answer whose name points back into the question, and an A record.
        let mut m = mdns_reverse_query([10, 0, 0, 96].into());
        (m[2], m[7]) = (0x84, 2);
        m.extend([0xC0, 12, 0, 12, 0, 1, 0, 0, 0, 9, 0, 14, 6]);
        m.extend(b"GamePi\x05local\0");
        m.extend(b"\x03hmi\x05local\0\0\x01\0\x01\0\0\0\x09\0\x04\x0a\0\0\x05");
        assert_eq!(dns_hosts(&m), [([10, 0, 0, 96].into(), "GamePi".to_string()), ([10, 0, 0, 5].into(), "hmi".to_string())]);
        // A name that points at itself ends, and a cut message gives nothing.
        assert_eq!(dns_name(&[0xC0, 0], 0), None);
        for n in 0..m.len() {
            dns_hosts(&m[..n]);
            netbios_name(&m[..n]);
        }

        let mut n = netbios_query();
        n.truncate(12 + 34);
        (n[2], n[5], n[7]) = (0x84, 0, 1);
        n.extend([0, 0x21, 0, 1, 0, 0, 0, 0, 0, 37, 2]);
        n.extend(b"WORKGROUP      \x00\x84\x00ENG-PC         \x00\x04\x00");
        assert_eq!(netbios_name(&n).as_deref(), Some("ENG-PC"));
    }

    #[test]
    fn lldp_gives_the_device_mac_not_the_port_mac() {
        let mut p = vec![2, 7, 7];
        p.extend(b"port-1");
        p.extend(b"\x0a\x05sw-01\x10\x0c\x05\x01\xc0\xa8\x05\x02\x02\0\0\0\x01\0");
        p.extend([0xFE, 10, 0x00, 0x0E, 0xCF, 5, 0x28, 0x63, 0x36, 1, 2, 3, 0, 0]);
        assert_eq!(parse_lldp(&p), LldpInfo { chassis: Some([0x28, 0x63, 0x36, 1, 2, 3]), name: "sw-01".into(), ip: Some([192, 168, 5, 2].into()) });
    }

    /// A device that answers ARP for one address, like any IP stack.
    fn arp_host(hub: &Arc<MemoryHub>, mac: Mac, ip: Ipv4Addr) {
        let port = hub.port(mac);
        std::thread::spawn(move || {
            while let Ok(f) = port.recv(Duration::from_secs(20)) {
                let Some(f) = f else { break };
                if be16(&f, 12) == Some(ARP) && ip_at(&f, 38) == Some(ip) {
                    let mut a = arp_request(&mac, ip, ip_at(&f, 28).unwrap());
                    a[21] = 2;
                    a[..6].copy_from_slice(&f[6..12]);
                    a[32..38].copy_from_slice(&f[6..12]);
                    port.send(&a).unwrap();
                }
            }
        });
    }

    #[test]
    fn finds_devices_in_any_subnet_and_marks_profinet() {
        let hub = MemoryHub::new();
        let watch = hub.port([2, 0, 0, 0, 0, 0x99]);
        let sim_mac = [2, 0, 0, 0, 0x10, 1];
        let sim = SimDevice::spawn(
            hub.port(sim_mac),
            hub.udp_socket(SocketAddrV4::new([172, 20, 5, 10].into(), RPC_PORT)),
            SimConfig { station_name: "io-1".into(), ip: [172, 20, 5, 10].into(), netmask: [255, 255, 255, 0].into(), vendor_id: 0x2A, device_id: 7, type_name: "sim".into(), instance: 1, report_instance: true },
        );
        arp_host(&hub, [2, 0, 0, 0, 0, 5], [192, 168, 1, 5].into()); // the PC's subnet
        arp_host(&hub, [2, 0, 0, 0, 0, 6], [10, 7, 7, 7].into()); // a range typed in
        arp_host(&hub, [2, 0, 0, 0, 0, 7], [172, 20, 5, 77].into()); // the subnet of the Profinet device
        let own = ([192, 168, 1, 1].into(), 24);
        let mut ips = own_range(own);
        ips.extend(parse_ranges("10.7.7.0/28").unwrap());
        let scan = Scan::start(hub.port(PC), Some(own), ips);
        let start = Instant::now();
        while !scan.progress().done {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(50));
        }
        sim.stop();
        let p = scan.progress();
        assert_eq!(p.error, None);
        assert_eq!(p.learned, [Ipv4Addr::new(172, 20, 5, 0)]);
        assert_eq!(p.sent, p.total);
        let find = |ip: [u8; 4]| p.devices.iter().find(|d| d.ips == [Ipv4Addr::from(ip)]).unwrap_or_else(|| panic!("{ip:?} in {:?}", p.devices));
        assert_eq!(p.devices.len(), 4, "{:?}", p.devices);
        let pn = find([172, 20, 5, 10]);
        assert_eq!((pn.mac, pn.name.as_str(), pn.name_source), (sim_mac, "io-1", NameSource::Dcp));
        assert_eq!(pn.profinet.as_ref().map(|x| (x.vendor_id, x.device_id)), Some((0x2A, 7)));
        for ip in [[192, 168, 1, 5], [10, 7, 7, 7], [172, 20, 5, 77]] {
            assert_eq!(find(ip).profinet, None);
        }
        // Requests carry the PC's address in its own subnet only.
        while let Ok(Some(f)) = watch.recv(Duration::from_millis(10)) {
            if be16(&f, 12) == Some(ARP) && f[6..12] == PC {
                let target = ip_at(&f, 38).unwrap();
                let expected = if in_subnet(target, own) { own.0 } else { Ipv4Addr::UNSPECIFIED };
                assert_eq!(ip_at(&f, 28), Some(expected), "{target}");
            }
        }
    }
}
