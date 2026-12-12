//! Framing: each message is COBS-encoded with a CRC-32 and ended by a zero byte, so a
//! receiver can resynchronize after noise on a serial line. The same framing is used
//! over TCP.

use alloc::vec::Vec;
use plc_vm::image::crc32;

/// Largest payload accepted, in bytes.
pub const MAX_PAYLOAD: usize = 8 * 1024;

/// COBS-encodes `payload` + CRC and appends the terminating zero.
pub fn encode(payload: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(payload.len() + 4);
    data.extend_from_slice(payload);
    data.extend_from_slice(&crc32(payload).to_le_bytes());
    let mut out = Vec::with_capacity(data.len() + data.len() / 254 + 2);
    let mut code_at = out.len();
    out.push(0);
    let mut code = 1u8;
    for &b in &data {
        if b == 0 {
            out[code_at] = code;
            code_at = out.len();
            out.push(0);
            code = 1;
        } else {
            out.push(b);
            code += 1;
            if code == 0xFF {
                out[code_at] = code;
                code_at = out.len();
                out.push(0);
                code = 1;
            }
        }
    }
    out[code_at] = code;
    out.push(0);
    out
}

fn cobs_decode(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let code = data[i] as usize;
        if code == 0 || i + code > data.len() + 1 {
            return None;
        }
        let end = (i + code).min(data.len());
        out.extend_from_slice(&data[i + 1..end]);
        i += code;
        if code < 0xFF && i < data.len() {
            out.push(0);
        }
    }
    Some(out)
}

/// Accumulates received bytes and yields complete, checked payloads.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
    overflow: bool,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one byte; returns a payload when a valid frame ends.
    pub fn push(&mut self, b: u8) -> Option<Vec<u8>> {
        if b != 0 {
            if self.buf.len() < MAX_PAYLOAD + 64 {
                self.buf.push(b);
            } else {
                self.overflow = true;
            }
            return None;
        }
        let frame = core::mem::take(&mut self.buf);
        let overflow = core::mem::replace(&mut self.overflow, false);
        if overflow || frame.is_empty() {
            return None;
        }
        let data = cobs_decode(&frame)?;
        if data.len() < 4 {
            return None;
        }
        let (payload, crc) = data.split_at(data.len() - 4);
        (crc32(payload) == u32::from_le_bytes(crc.try_into().unwrap())).then(|| payload.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(p: &[u8]) {
        let f = encode(p);
        assert_eq!(f.iter().filter(|&&b| b == 0).count(), 1, "only the terminator is zero");
        let mut d = Decoder::new();
        let mut got = None;
        for &b in &f {
            if let Some(x) = d.push(b) {
                got = Some(x);
            }
        }
        assert_eq!(got.as_deref(), Some(p));
    }

    #[test]
    fn cobs_round_trips() {
        roundtrip(b"");
        roundtrip(&[0]);
        roundtrip(&[0, 0, 1, 0]);
        roundtrip(&(0..=255u8).collect::<Vec<_>>());
        roundtrip(&[7u8; 600]);
        roundtrip(&(0..2000).map(|i| (i % 7) as u8).collect::<Vec<_>>());
    }

    #[test]
    fn resyncs_after_garbage_and_rejects_corruption() {
        let mut d = Decoder::new();
        for b in [1u8, 2, 3, 0, 9, 9] {
            assert!(d.push(b).is_none());
        }
        // The garbage before the next zero is part of this frame: it is rejected...
        let f = encode(b"hello");
        let mut got = None;
        for &b in &f {
            got = got.or(d.push(b));
        }
        assert!(got.is_none());
        // ...and the next one is received.
        for &b in &f {
            got = got.or(d.push(b));
        }
        assert_eq!(got.as_deref(), Some(&b"hello"[..]));
        let mut bad = encode(b"hello");
        bad[2] ^= 1;
        let mut got = None;
        for &b in &bad {
            got = got.or(d.push(b));
        }
        assert!(got.is_none());
    }
}
