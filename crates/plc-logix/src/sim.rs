//! A simulated Logix controller, for the tests and the `logix_sim` example. It has a
//! few tags and answers what the client sends, strictly: a wrong length, path or type
//! gets the error a controller gives. It was written from the same understanding of the
//! protocol as the client, so it can't show a misunderstanding: only a real one can.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

/// A tag: its CIP type, element size, and values. BOOL arrays are DWORDs (0xD3).
#[derive(Debug, Clone)]
pub struct Tag {
    pub ty: u16,
    pub size: usize,
    pub data: Vec<u8>,
    pub read_only: bool,
}

impl Tag {
    pub fn new(ty: u16, size: usize, n: usize) -> Tag {
        Tag { ty, size, data: vec![0; size * n], read_only: false }
    }
}

/// Tags by full name, with members and programs written out, in lower case.
pub type Tags = Arc<Mutex<BTreeMap<String, Tag>>>;

/// Serves the tags of a controller in `slot` until the process ends or a client is
/// dropped by `kick`.
pub fn serve(listener: TcpListener, slot: u8, tags: Tags, streams: Arc<Mutex<Vec<TcpStream>>>) {
    for s in listener.incoming().flatten() {
        if let Ok(c) = s.try_clone() {
            streams.lock().unwrap().push(c);
        }
        let tags = tags.clone();
        std::thread::spawn(move || connection(s, slot, &tags));
    }
}

fn connection(mut s: TcpStream, slot: u8, tags: &Tags) -> Option<()> {
    let mut registered = false;
    loop {
        let mut h = [0u8; 24];
        s.read_exact(&mut h).ok()?;
        let mut data = vec![0; u16::from_le_bytes([h[2], h[3]]) as usize];
        s.read_exact(&mut data).ok()?;
        let session = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
        let (status, reply) = match u16::from_le_bytes([h[0], h[1]]) {
            0x65 if data == [1, 0, 0, 0] && session == 0 => {
                registered = true;
                h[4..8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
                (0u32, data)
            }
            0x66 => return None,
            0x6F if registered && session == 0x1234_5678 => {
                // Interface 0, timeout, 2 items: null address, unconnected data.
                let len = u16::from_le_bytes([data[14], data[15]]) as usize;
                assert_eq!((&data[..4], &data[6..14], data.len()), (&[0; 4][..], &[2, 0, 0, 0, 0, 0, 0xB2, 0][..], 16 + len));
                assert!(len <= 504, "too long for an unconnected message");
                let a = unconnected(&data[16..], slot, &mut tags.lock().unwrap());
                let mut d = vec![0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0xB2, 0];
                d.extend((a.len() as u16).to_le_bytes());
                d.extend(a);
                (0, d)
            }
            0x6F => (0x64, vec![]),
            _ => (1, vec![]),
        };
        h[2..4].copy_from_slice(&(reply.len() as u16).to_le_bytes());
        h[8..12].copy_from_slice(&status.to_le_bytes());
        s.write_all(&[&h[..], &reply].concat()).ok()?;
    }
}

/// An Unconnected Send to a slot.
fn unconnected(m: &[u8], slot: u8, tags: &mut BTreeMap<String, Tag>) -> Vec<u8> {
    if !m.starts_with(&[0x52, 2, 0x20, 6, 0x24, 1]) {
        return tag_service(m, tags);
    }
    let len = u16::from_le_bytes([m[8], m[9]]) as usize;
    let route = &m[10 + len.next_multiple_of(2)..];
    match route {
        [1, 0, 1, s] if *s == slot => tag_service(&m[10..10 + len], tags),
        [1, 0, 1, _] => vec![0xD2, 0, 1, 1, 0x12, 3],
        _ => vec![0xD2, 0, 4, 0],
    }
}

fn tag_service(m: &[u8], tags: &mut BTreeMap<String, Tag>) -> Vec<u8> {
    let service = m[0];
    let error = |status: u8, ext: Option<u16>| {
        let mut a = vec![service | 0x80, 0, status, ext.is_some() as u8];
        a.extend(ext.into_iter().flat_map(u16::to_le_bytes));
        a
    };
    let (path, body) = m[2..].split_at(2 * m[1] as usize);
    let Some((name, index)) = decode_path(path) else { return error(4, None) };
    let Some(tag) = tags.get_mut(&name) else { return error(5, None) };
    let word = |at: usize| u16::from_le_bytes([body[at], body[at + 1]]);
    let range = |n: usize| {
        let r = tag.size * index..tag.size * (index + n);
        (n > 0 && r.end <= tag.data.len()).then_some(r)
    };
    let mut out = vec![service | 0x80, 0, 0, 0];
    match service {
        0x4C if body.len() == 2 => {
            let Some(r) = range(word(0) as usize) else { return error(0xFF, Some(0x2105)) };
            out.extend(tag.ty.to_le_bytes());
            out.extend(&tag.data[r]);
        }
        0x4D | 0x4E if tag.read_only => return error(0x0F, None),
        0x4D if body.len() >= 4 => {
            if word(0) != tag.ty {
                return error(0xFF, Some(0x2107));
            }
            let Some(r) = range(word(2) as usize) else { return error(0xFF, Some(0x2105)) };
            if body.len() - 4 != r.len() {
                return error(0x13, None);
            }
            tag.data[r].copy_from_slice(&body[4..]);
        }
        0x4E if body.len() == 2 + 2 * tag.size && word(0) as usize == tag.size => {
            let Some(r) = range(1) else { return error(0xFF, Some(0x2105)) };
            let (or, and) = body[2..].split_at(tag.size);
            for (i, b) in tag.data[r].iter_mut().enumerate() {
                *b = (*b | or[i]) & and[i];
            }
        }
        0x4C..=0x4E => return error(0x13, None),
        _ => return error(8, None),
    }
    out
}

/// The full name in a path, in lower case, and the last index. Indexes before the last
/// name are written out in the name.
fn decode_path(mut p: &[u8]) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut index = Vec::new();
    while !p.is_empty() {
        let n = match p[0] {
            0x91 => {
                let len = *p.get(1)? as usize;
                if !index.is_empty() {
                    name += &format!("{index:?}");
                    index.clear();
                }
                if !name.is_empty() {
                    name.push('.');
                }
                name += &std::str::from_utf8(p.get(2..2 + len)?).ok()?.to_lowercase();
                2 + len.next_multiple_of(2)
            }
            0x28 => {
                index.push(*p.get(1)? as usize);
                2
            }
            0x29 => {
                index.push(u16::from_le_bytes(p.get(2..4)?.try_into().ok()?) as usize);
                4
            }
            0x2A => {
                index.push(u32::from_le_bytes(p.get(2..6)?.try_into().ok()?) as usize);
                6
            }
            _ => return None,
        };
        p = p.get(n..)?;
    }
    (index.len() <= 1).then(|| (name, index.first().copied().unwrap_or(0)))
}
