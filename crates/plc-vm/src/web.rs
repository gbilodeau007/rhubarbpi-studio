//! The web server of the TPO_WebServer technology object.
//!
//! The device serves a page showing the tags chosen in the IDE, refreshed every
//! second, and lets the operator change the ones marked writable. The same values are
//! available as JSON for scripts and SCADA tools:
//!
//! - `GET /`: the page.
//! - `GET /api/tags`: `{"name": …, "mode": "RUN", "enabled": true, "pin": false,
//!   "tags": [{"name": …, "type": "Int", "value": 12, "writable": true}, …]}`.
//! - `POST /api/write` with a form body `tag=<name>&value=<v>&pin=<PIN>`: writes one
//!   value; answers `{"ok": true}` or `{"error": "…"}`.
//!
//! The runtimes only move bytes: they collect a request until [`request_len`] says it
//! is complete, pass it to [`crate::runtime::Runtime::web_request`] between two PLC
//! cycles, and send back the answer. So a value written from the web lands between
//! cycles, like a value written from the IDE.
//!
//! The block ([`execute`]) runs in the program: Enable turns the server on, and the
//! outputs report the network and what the server did.

use crate::ops::Ty;
use crate::stdfb::{Field, InstanceMem, Param};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

pub const FIELDS: &[Field] = &[
    ("Enable", Ty::Bool, 0, Param::In),
    ("Active", Ty::Bool, 1, Param::Out),
    ("Written", Ty::Bool, 2, Param::Out),
    ("Requests", Ty::I32, 4, Param::Out),
    ("Writes", Ty::I32, 8, Param::Out),
    ("Address", Ty::U32, 12, Param::Out),
    ("Port", Ty::I16, 16, Param::Config),
    ("PinCode", Ty::I32, 20, Param::Config),
];
// Internal. The runtime: whether the network is up, the device's IPv4 address, totals
// of requests answered and values written, wrong PINs in a row and until when writes
// are locked. The block: the totals it has seen.
const NET_UP: u32 = 24;
const IP: u32 = 28;
const RQ_TOTAL: u32 = 32;
const WR_TOTAL: u32 = 36;
const SEEN_RQ: u32 = 40;
const SEEN_WR: u32 = 44;
const BAD_PINS: u32 = 48;
const LOCKED_UNTIL: u32 = 56;
pub const SIZE: u32 = 64;

/// Wrong PINs in a row before writes are locked for [`LOCK_MS`].
pub const MAX_BAD_PINS: i32 = 5;
pub const LOCK_MS: i64 = 30_000;
/// Longest request accepted, headers and body.
pub const MAX_REQUEST: usize = 4096;
/// Most tags one web server shows.
pub const MAX_TAGS: usize = 64;

/// One value on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebTag {
    /// What the page shows: the label set in the IDE, or the operand.
    pub name: String,
    /// The data type, as the IDE names it ("Int", "Real", "Time"…).
    pub type_name: String,
    pub ty: Ty,
    /// Bit address in VM memory.
    pub addr: u32,
    pub writable: bool,
}

/// The web server of a program, as the image carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebServer {
    /// Bit address of the TPO_WebServer instance.
    pub addr: u32,
    pub port: u16,
    /// The PIN asked before a write; 0 = none.
    pub pin: u32,
    /// The Wi-Fi network to join (Pico W); empty where the device has its own network
    /// settings (Raspberry Pi).
    pub ssid: String,
    pub password: String,
    pub tags: Vec<WebTag>,
    /// A fixed IPv4 setup instead of DHCP (Pico W).
    pub fixed_ip: Option<FixedIp>,
}

/// A fixed IPv4 setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedIp {
    pub address: u32,
    pub prefix: u8,
    pub gateway: u32,
    pub dns: u32,
}

/// The block, called by the program.
pub fn execute(m: &mut impl InstanceMem, at: u32, _now: i64) {
    let enable = m.get_bool(at);
    let rq = news(m, at, RQ_TOTAL, SEEN_RQ);
    let wr = news(m, at, WR_TOTAL, SEEN_WR);
    m.set_bool(at + 1, enable && m.get_bool(at + NET_UP));
    m.set_bool(at + 2, enable && wr != 0);
    m.set_i32(at + 4, m.get_i32(at + 4).wrapping_add(rq));
    m.set_i32(at + 8, m.get_i32(at + 8).wrapping_add(wr));
    m.set_i32(at + 12, m.get_i32(at + IP));
}

/// How much a runtime total grew since the block last looked.
fn news(m: &mut impl InstanceMem, at: u32, total: u32, seen: u32) -> i32 {
    let t = m.get_i32(at + total);
    let d = t.wrapping_sub(m.get_i32(at + seen));
    m.set_i32(at + seen, t);
    d
}

/// Tells the block about the network: whether the device is reachable, and its IPv4
/// address (as a number, 192.168.1.5 = 16#C0A80105; 0 when unknown).
pub fn network(m: &mut impl InstanceMem, w: &WebServer, up: bool, ip: u32) {
    let at = w.addr / 8;
    m.set_bool(at + NET_UP, up);
    m.set_i32(at + IP, ip as i32);
}

/// The length of the first complete request in `buf`, if it holds one. A request
/// that can never complete (too long, or a bad Content-Length) counts as complete,
/// so it gets an error answer.
pub fn request_len(buf: &[u8]) -> Option<usize> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        return (buf.len() >= MAX_REQUEST).then_some(buf.len());
    };
    let head = core::str::from_utf8(&buf[..end]).unwrap_or("");
    let body = head
        .split("\r\n")
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .map_or(Some(0), |(_, v)| v.trim().parse::<usize>().ok());
    let Some(body) = body else { return Some(buf.len()) };
    let total = end + 4 + body;
    if total > MAX_REQUEST {
        Some(buf.len())
    } else {
        (buf.len() >= total).then_some(total)
    }
}

/// What the server needs to know about the PLC to answer.
pub struct Plc<'a> {
    pub mem: &'a mut [u8],
    /// The project name, shown as the page title.
    pub name: &'a str,
    pub running: bool,
    /// Milliseconds, for the PIN lock-out.
    pub now: i64,
}

/// Answers one HTTP request.
pub fn handle(w: &WebServer, plc: Plc, req: &[u8]) -> Vec<u8> {
    let Plc { mem, name, running, now } = plc;
    let mut m = Mem(mem);
    let at = w.addr / 8;
    m.set_i32(at + RQ_TOTAL, m.get_i32(at + RQ_TOTAL).wrapping_add(1));
    let enabled = m.get_bool(at);

    let text = core::str::from_utf8(req).unwrap_or("");
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text, ""));
    let mut words = head.split("\r\n").next().unwrap_or("").split(' ');
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let path = target.split('?').next().unwrap_or("");

    match (method, path) {
        (_, _) if head.len() >= MAX_REQUEST || req.len() >= MAX_REQUEST => answer(413, "text/plain", "Request too large"),
        ("GET" | "HEAD", "/" | "/index.html") => answer(200, "text/html; charset=utf-8", PAGE),
        ("GET", "/api/tags") => answer(200, "application/json", &tags_json(w, &m, name, running, enabled)),
        ("POST", "/api/write") => {
            let (code, msg) = match write(w, &mut m, running, enabled, now, body) {
                Ok(()) => (200, String::from("{\"ok\":true}")),
                Err((code, e)) => (code, format!("{{\"error\":{}}}", json_str(&e))),
            };
            answer(code, "application/json", &msg)
        }
        ("GET", "/favicon.ico") => answer(404, "text/plain", ""),
        ("GET" | "HEAD" | "POST", _) => answer(404, "text/plain", "Not found"),
        _ => answer(405, "text/plain", "Method not allowed"),
    }
}

/// A full response, closing the connection.
fn answer(code: u16, ty: &str, body: &str) -> Vec<u8> {
    let reason = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        _ => "Service Unavailable",
    };
    let mut out = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

fn tags_json(w: &WebServer, m: &Mem, name: &str, running: bool, enabled: bool) -> String {
    let mut s = String::with_capacity(64 + 64 * w.tags.len());
    let _ = write!(
        s,
        "{{\"name\":{},\"mode\":\"{}\",\"enabled\":{enabled},\"pin\":{},\"tags\":[",
        json_str(name),
        if running { "RUN" } else { "STOP" },
        w.pin != 0
    );
    for (i, t) in w.tags.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(
            s,
            "{{\"name\":{},\"type\":{},\"value\":{},\"writable\":{}}}",
            json_str(&t.name),
            json_str(&t.type_name),
            value_json(t, m.0),
            t.writable
        );
    }
    s.push_str("]}");
    s
}

/// A tag's value as JSON: true/false, a number, or null when it can't be read.
fn value_json(t: &WebTag, mem: &[u8]) -> String {
    let Ok(v) = crate::vm::read_value(mem, t.ty, t.addr) else { return "null".into() };
    match t.ty {
        Ty::Bool => String::from(if v != 0 { "true" } else { "false" }),
        Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 => format!("{}", v as i64),
        Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 => format!("{v}"),
        Ty::F32 => {
            let f = f64::from_bits(v) as f32;
            if f.is_finite() { format!("{f}") } else { "null".into() }
        }
        Ty::F64 => {
            let f = f64::from_bits(v);
            if f.is_finite() { format!("{f}") } else { "null".into() }
        }
    }
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            // Keeps a name from closing a <script> if the JSON is ever inlined.
            '<' => o.push_str("\\u003c"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Handles a write; Err is the HTTP status and the reason.
fn write(w: &WebServer, m: &mut Mem, running: bool, enabled: bool, now: i64, body: &str) -> Result<(), (u16, String)> {
    let at = w.addr / 8;
    if !enabled {
        return Err((409, "The web server is switched off by the program (Enable is FALSE).".into()));
    }
    if !running {
        return Err((409, "The PLC is in STOP.".into()));
    }
    let (mut tag, mut value, mut pin) = (None, None, None);
    for pair in body.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = url_decode(v);
        match k {
            "tag" => tag = Some(v),
            "value" => value = Some(v),
            "pin" => pin = Some(v),
            _ => {}
        }
    }
    if w.pin != 0 {
        let until = m.get_i64(at + LOCKED_UNTIL);
        if now < until {
            return Err((429, format!("Too many wrong PINs: wait {} s.", (until - now + 999) / 1000)));
        }
        let ok = pin.as_deref().and_then(|p| p.trim().parse::<u32>().ok()) == Some(w.pin);
        if !ok {
            let bad = m.get_i32(at + BAD_PINS) + 1;
            if bad >= MAX_BAD_PINS {
                m.set_i32(at + BAD_PINS, 0);
                m.set_i64(at + LOCKED_UNTIL, now + LOCK_MS);
            } else {
                m.set_i32(at + BAD_PINS, bad);
            }
            return Err((403, "Wrong PIN.".into()));
        }
        m.set_i32(at + BAD_PINS, 0);
    }
    let tag = tag.ok_or((400, String::from("No tag given.")))?;
    let t = w.tags.iter().find(|t| t.name.eq_ignore_ascii_case(tag.trim())).ok_or_else(|| (404, format!("No tag {tag} on this page.")))?;
    if !t.writable {
        return Err((403, format!("{} is read-only.", t.name)));
    }
    let v = parse_value(t.ty, value.as_deref().unwrap_or("")).map_err(|e| (400, format!("{}: {e}", t.name)))?;
    crate::vm::write_value(m.0, t.ty, t.addr, v).map_err(|_| (400, String::from("Bad address.")))?;
    m.set_i32(at + WR_TOTAL, m.get_i32(at + WR_TOTAL).wrapping_add(1));
    Ok(())
}

/// A value typed on the page, as a stack slot of type `ty`.
pub fn parse_value(ty: Ty, text: &str) -> Result<u64, String> {
    let s = text.trim();
    if s.is_empty() {
        return Err("no value given".into());
    }
    let int = |s: &str| -> Option<i128> {
        let (neg, d) = match s.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, s.strip_prefix('+').unwrap_or(s)),
        };
        let d: String = d.chars().filter(|c| *c != '_').collect();
        let up = d.to_ascii_uppercase();
        let v = if let Some(h) = up.strip_prefix("16#").or_else(|| up.strip_prefix("0X")) {
            i128::from_str_radix(h, 16).ok()?
        } else if let Some(b) = up.strip_prefix("2#") {
            i128::from_str_radix(b, 2).ok()?
        } else {
            d.parse::<i128>().ok()?
        };
        Some(if neg { -v } else { v })
    };
    let range = |lo: i128, hi: i128| -> Result<u64, String> {
        let v = int(s).ok_or_else(|| format!("'{s}' is not a whole number"))?;
        if v < lo || v > hi {
            return Err(format!("{v} is outside {lo}..{hi}"));
        }
        Ok(v as i64 as u64)
    };
    match ty {
        Ty::Bool => match s.to_ascii_lowercase().as_str() {
            "1" | "true" | "on" => Ok(1),
            "0" | "false" | "off" => Ok(0),
            _ => Err(format!("'{s}' is not TRUE or FALSE")),
        },
        Ty::I8 => range(i8::MIN as i128, i8::MAX as i128),
        Ty::I16 => range(i16::MIN as i128, i16::MAX as i128),
        Ty::I32 => range(i32::MIN as i128, i32::MAX as i128),
        Ty::I64 => range(i64::MIN as i128, i64::MAX as i128),
        Ty::U8 => range(0, u8::MAX as i128),
        Ty::U16 => range(0, u16::MAX as i128),
        Ty::U32 => range(0, u32::MAX as i128),
        Ty::U64 => {
            let v = int(s).ok_or_else(|| format!("'{s}' is not a whole number"))?;
            if v < 0 || v > u64::MAX as i128 {
                return Err(format!("{v} is outside 0..{}", u64::MAX));
            }
            Ok(v as u64)
        }
        Ty::F32 | Ty::F64 => {
            let f: f64 = s.parse().map_err(|_| format!("'{s}' is not a number"))?;
            if !f.is_finite() || (ty == Ty::F32 && f.abs() > f32::MAX as f64) {
                return Err(format!("'{s}' is out of range"));
            }
            Ok(f.to_bits())
        }
    }
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let hex = core::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Byte access to the whole VM memory, for the instance's fields.
struct Mem<'a>(&'a mut [u8]);

impl Mem<'_> {
    fn raw(&self, byte: u32, n: u32) -> u64 {
        (0..n).rev().fold(0u64, |a, i| a << 8 | *self.0.get((byte + i) as usize).unwrap_or(&0) as u64)
    }
    fn put(&mut self, byte: u32, n: u32, v: u64) {
        for i in 0..n {
            if let Some(b) = self.0.get_mut((byte + i) as usize) {
                *b = (v >> (8 * i)) as u8;
            }
        }
    }
}

impl InstanceMem for Mem<'_> {
    fn get_bool(&self, byte: u32) -> bool {
        self.raw(byte, 1) & 1 != 0
    }
    fn set_bool(&mut self, byte: u32, v: bool) {
        self.put(byte, 1, v as u64);
    }
    fn get_i32(&self, byte: u32) -> i32 {
        self.raw(byte, 4) as i32
    }
    fn set_i32(&mut self, byte: u32, v: i32) {
        self.put(byte, 4, v as u32 as u64);
    }
    fn get_i16(&self, byte: u32) -> i16 {
        self.raw(byte, 2) as i16
    }
    fn set_i16(&mut self, byte: u32, v: i16) {
        self.put(byte, 2, v as u16 as u64);
    }
    fn get_i64(&self, byte: u32) -> i64 {
        self.raw(byte, 8) as i64
    }
    fn set_i64(&mut self, byte: u32, v: i64) {
        self.put(byte, 8, v as u64);
    }
}

/// The page. It loads the values from /api/tags every second and writes with
/// /api/write; nothing in it depends on the program.
pub const PAGE: &str = r##"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>RhubarbPi PLC</title>
<style>
:root{--bg:#f6f7f9;--card:#fff;--text:#1d2430;--muted:#6b7480;--line:#e2e5ea;--accent:#2f6fde;--on:#1f9d55;--off:#9aa3ad;--err:#c0392b}
@media (prefers-color-scheme:dark){:root{--bg:#15181d;--card:#1e2229;--text:#e6e9ee;--muted:#949cab;--line:#2d333c;--accent:#6b9cf0;--on:#3ccf7a;--off:#5d6673;--err:#f0776a}}
*{box-sizing:border-box}body{margin:0;font:15px/1.4 system-ui,-apple-system,"Segoe UI",sans-serif;background:var(--bg);color:var(--text)}
header{padding:14px 18px;display:flex;flex-wrap:wrap;gap:8px 16px;align-items:baseline;border-bottom:1px solid var(--line);background:var(--card)}
h1{font-size:18px;margin:0}#state{font-size:13px;color:var(--muted)}#state b{color:var(--text)}
main{max-width:760px;margin:0 auto;padding:14px}
table{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:8px;overflow:hidden}
th,td{padding:9px 12px;text-align:left;border-bottom:1px solid var(--line);vertical-align:middle}
th{font-size:12px;font-weight:600;color:var(--muted);text-transform:uppercase;letter-spacing:.03em}
tr:last-child td{border-bottom:0}.ty{color:var(--muted);font-size:12px}
.v{font:600 15px ui-monospace,Menlo,Consolas,monospace;font-variant-numeric:tabular-nums}
.t{color:var(--on)}.f{color:var(--off)}
.set{display:flex;gap:6px;flex-wrap:wrap}input{font:inherit;padding:5px 8px;border:1px solid var(--line);border-radius:6px;background:var(--bg);color:var(--text);width:110px}
button{font:inherit;padding:5px 12px;border:1px solid var(--accent);border-radius:6px;background:var(--accent);color:#fff;cursor:pointer}
button.alt{background:transparent;color:var(--accent)}button:disabled{opacity:.45;cursor:default}
#pinrow{margin:0 0 12px;display:none;gap:8px;align-items:center}#msg{min-height:22px;margin:10px 2px;font-size:14px}.err{color:var(--err)}
footer{color:var(--muted);font-size:12px;text-align:center;padding:16px}
</style></head><body>
<header><h1 id="title">PLC</h1><span id="state">connecting…</span></header>
<main>
<div id="pinrow"><label for="pin">PIN for changes</label><input id="pin" type="password" inputmode="numeric" autocomplete="off"></div>
<table><thead><tr><th>Tag</th><th>Value</th><th id="seth">Change</th></tr></thead><tbody id="rows"></tbody></table>
<div id="msg"></div>
</main>
<footer>RhubarbPi Studio web server</footer>
<script>
const $=id=>document.getElementById(id);let shape="",info=null,busy=false;
const HEX={Byte:2,Word:4,DWord:8,LWord:16};
function fmt(t){if(t.value===null)return"?";if(t.type==="Bool")return t.value?"TRUE":"FALSE";
 if(HEX[t.type])return"16#"+BigInt(t.value).toString(16).toUpperCase().padStart(HEX[t.type],"0");
 if(t.type==="Date")return"D#"+new Date(Date.UTC(1990,0,1)+t.value*864e5).toISOString().slice(0,10);
 if(t.type==="Time_Of_Day")return"TOD#"+new Date(t.value).toISOString().slice(11,23);return String(t.value)}
function raw(t,v){v=v.trim();let m;if(t.type==="Date"&&(m=/^(?:D|DATE)#(\d+)-(\d+)-(\d+)$/i.exec(v)))return String(Math.round((Date.UTC(+m[1],m[2]-1,+m[3])-Date.UTC(1990,0,1))/864e5));
 if(t.type==="Time_Of_Day"&&(m=/^(?:TOD|TIME_OF_DAY)#(\d+):(\d+)(?::([\d.]+))?$/i.exec(v)))return String(Math.round(((+m[1])*3600+(+m[2])*60+(+(m[3]||0)))*1000));return v}
function cell(t){const c=document.createElement("td");if(!t.writable)return c;const d=document.createElement("div");d.className="set";
 if(t.type==="Bool"){for(const v of["TRUE","FALSE"]){const b=document.createElement("button");b.textContent=v;b.className=v==="FALSE"?"alt":"";b.onclick=()=>send(t.name,v);d.append(b)}}
 else{const i=document.createElement("input");i.placeholder=t.type;i.onkeydown=e=>{if(e.key==="Enter")send(t.name,raw(t,i.value))};const b=document.createElement("button");b.textContent="Set";b.onclick=()=>send(t.name,raw(t,i.value));d.append(i,b)}
 c.append(d);return c}
function build(d){const tb=$("rows");tb.textContent="";for(const t of d.tags){const r=document.createElement("tr");
 const n=document.createElement("td");n.innerHTML='<div></div><div class="ty"></div>';n.firstChild.textContent=t.name;n.lastChild.textContent=t.type+(t.writable?"":" · read-only");
 const v=document.createElement("td");v.className="v";r.append(n,v,cell(t));tb.append(r)}
 $("seth").style.display=d.tags.some(t=>t.writable)?"":"none";$("pinrow").style.display=d.pin&&d.tags.some(t=>t.writable)?"flex":"none"}
function show(d){const s=JSON.stringify(d.tags.map(t=>[t.name,t.type,t.writable]))+d.pin;if(s!==shape){shape=s;build(d)}
 document.title=d.name;$("title").textContent=d.name;
 $("state").innerHTML="PLC <b></b>"+(d.enabled?"":" · <span class=err>web server off (Enable)</span>");$("state").querySelector("b").textContent=d.mode;
 const rows=$("rows").rows;d.tags.forEach((t,i)=>{const c=rows[i].cells[1];c.textContent=fmt(t);c.className="v"+(t.type==="Bool"?(t.value?" t":" f"):"")});
 for(const b of document.querySelectorAll("tbody button"))b.disabled=!(d.enabled&&d.mode==="RUN")}
async function load(){if(busy)return;busy=true;try{const r=await fetch("/api/tags",{cache:"no-store"});info=await r.json();show(info)}
 catch(e){$("state").innerHTML="<span class=err>no connection</span>"}finally{busy=false}}
async function send(tag,value){const b=new URLSearchParams({tag,value,pin:$("pin").value});const m=$("msg");m.className="";m.textContent="…";
 try{const r=await fetch("/api/write",{method:"POST",body:b});const d=await r.json();if(d.ok){m.textContent=tag+" := "+value}else{m.className="err";m.textContent=d.error}}
 catch(e){m.className="err";m.textContent="No connection"}load()}
load();setInterval(load,1000);
</script></body></html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn server() -> WebServer {
        WebServer {
            addr: 8 * 100,
            port: 80,
            pin: 0,
            ssid: String::new(),
            password: String::new(),
            fixed_ip: None,
            tags: vec![
                WebTag { name: "Motor".into(), type_name: "Bool".into(), ty: Ty::Bool, addr: 8 * 10 + 3, writable: true },
                WebTag { name: "Speed".into(), type_name: "Int".into(), ty: Ty::I16, addr: 8 * 12, writable: true },
                WebTag { name: "Level".into(), type_name: "Real".into(), ty: Ty::F32, addr: 8 * 16, writable: false },
            ],
        }
    }

    fn call(w: &WebServer, mem: &mut [u8], running: bool, now: i64, req: &str) -> (u16, String) {
        let out = handle(w, Plc { mem, name: "Demo \"1\"", running, now }, req.as_bytes());
        let s = String::from_utf8(out).unwrap();
        let code = s[9..12].parse().unwrap();
        let body = s.split_once("\r\n\r\n").unwrap().1.into();
        (code, body)
    }

    fn post(body: &str) -> String {
        format!("POST /api/write HTTP/1.1\r\nHost: x\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn request_length() {
        assert_eq!(request_len(b"GET / HTTP/1.1\r\nHost: a\r\n"), None);
        assert_eq!(request_len(b"GET / HTTP/1.1\r\nHost: a\r\n\r\n"), Some(27));
        let p = post("tag=Motor&value=1");
        assert_eq!(request_len(&p.as_bytes()[..p.len() - 1]), None);
        assert_eq!(request_len(p.as_bytes()), Some(p.len()));
        let bad = b"POST / HTTP/1.1\r\nContent-Length: x\r\n\r\n";
        assert_eq!(request_len(bad), Some(bad.len()));
        assert!(request_len(&[b'a'; MAX_REQUEST]).is_some());
    }

    #[test]
    fn values_as_json() {
        let w = server();
        let mut mem = vec![0u8; 256];
        mem[10] = 1 << 3;
        mem[12..14].copy_from_slice(&(-42i16).to_le_bytes());
        mem[16..20].copy_from_slice(&1.5f32.to_le_bytes());
        mem[100] = 1; // Enable
        let (code, body) = call(&w, &mut mem, true, 0, "GET /api/tags HTTP/1.1\r\n\r\n");
        assert_eq!(code, 200);
        assert_eq!(
            body,
            r#"{"name":"Demo \"1\"","mode":"RUN","enabled":true,"pin":false,"tags":[{"name":"Motor","type":"Bool","value":true,"writable":true},{"name":"Speed","type":"Int","value":-42,"writable":true},{"name":"Level","type":"Real","value":1.5,"writable":false}]}"#
        );
        let (code, body) = call(&w, &mut mem, true, 0, "GET /?x=1 HTTP/1.1\r\n\r\n");
        assert_eq!(code, 200);
        assert!(body.starts_with("<!DOCTYPE html>"));
        assert_eq!(call(&w, &mut mem, true, 0, "GET /nope HTTP/1.1\r\n\r\n").0, 404);
        assert_eq!(call(&w, &mut mem, true, 0, "DELETE / HTTP/1.1\r\n\r\n").0, 405);
        // Four requests counted for the block.
        assert_eq!(i32::from_le_bytes(mem[132..136].try_into().unwrap()), 4);
    }

    #[test]
    fn writes() {
        let w = server();
        let mut mem = vec![0u8; 256];
        // Disabled, then in STOP: refused.
        assert_eq!(call(&w, &mut mem, true, 0, &post("tag=Motor&value=TRUE")).0, 409);
        mem[100] = 1;
        assert_eq!(call(&w, &mut mem, false, 0, &post("tag=Motor&value=TRUE")).0, 409);
        assert_eq!(call(&w, &mut mem, true, 0, &post("tag=motor&value=TRUE")), (200, "{\"ok\":true}".into()));
        assert_eq!(mem[10], 1 << 3);
        assert_eq!(call(&w, &mut mem, true, 0, &post("tag=Speed&value=%2D1200")).0, 200);
        assert_eq!(i16::from_le_bytes([mem[12], mem[13]]), -1200);
        let (code, body) = call(&w, &mut mem, true, 0, &post("tag=Speed&value=40000"));
        assert_eq!(code, 400);
        assert!(body.contains("outside -32768..32767"), "{body}");
        assert_eq!(call(&w, &mut mem, true, 0, &post("tag=Level&value=3")).0, 403);
        assert_eq!(call(&w, &mut mem, true, 0, &post("tag=Nothing&value=3")).0, 404);
        // Two good writes, counted for the block, which reports them.
        assert_eq!(i32::from_le_bytes(mem[136..140].try_into().unwrap()), 2);
        let mut m = Mem(&mut mem);
        execute(&mut m, 100, 0);
        assert!(m.get_bool(102));
        assert_eq!(m.get_i32(108), 2);
        execute(&mut m, 100, 0);
        assert!(!m.get_bool(102));
        assert_eq!(m.get_i32(108), 2);
    }

    #[test]
    fn pin_and_lock_out() {
        let mut w = server();
        w.pin = 1234;
        let mut mem = vec![0u8; 256];
        mem[100] = 1;
        assert_eq!(call(&w, &mut mem, true, 0, &post("tag=Motor&value=1")).0, 403);
        assert_eq!(call(&w, &mut mem, true, 0, &post("tag=Motor&value=1&pin=1234")).0, 200);
        for _ in 0..MAX_BAD_PINS {
            assert_eq!(call(&w, &mut mem, true, 1000, &post("tag=Motor&value=0&pin=1")).0, 403);
        }
        // Locked, even with the right PIN, until the time is up.
        assert_eq!(call(&w, &mut mem, true, 2000, &post("tag=Motor&value=0&pin=1234")).0, 429);
        assert_eq!(mem[10], 1 << 3);
        assert_eq!(call(&w, &mut mem, true, 1000 + LOCK_MS, &post("tag=Motor&value=0&pin=1234")).0, 200);
        assert_eq!(mem[10], 0);
    }

    #[test]
    fn network_status() {
        let w = server();
        let mut mem = vec![0u8; 256];
        let mut m = Mem(&mut mem);
        network(&mut m, &w, true, 0xC0A8_0105);
        execute(&mut m, 100, 0);
        assert!(!m.get_bool(101), "not enabled");
        m.set_bool(100, true);
        execute(&mut m, 100, 0);
        assert!(m.get_bool(101));
        assert_eq!(m.get_i32(112) as u32, 0xC0A8_0105);
    }

    #[test]
    fn parsing() {
        assert_eq!(parse_value(Ty::Bool, " on "), Ok(1));
        assert!(parse_value(Ty::Bool, "2").is_err());
        assert_eq!(parse_value(Ty::U16, "16#FFFF"), Ok(0xFFFF));
        assert_eq!(parse_value(Ty::I32, "-5"), Ok(-5i64 as u64));
        assert!(parse_value(Ty::U8, "-1").is_err());
        assert_eq!(parse_value(Ty::F32, "2.5").map(f64::from_bits), Ok(2.5));
        assert!(parse_value(Ty::F32, "1e60").is_err());
        assert_eq!(url_decode("a%20b+c%"), "a b c%");
    }
}
