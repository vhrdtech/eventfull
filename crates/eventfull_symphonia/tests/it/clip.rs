//! Short generated sound files: a WAV of 16-bit, 24-bit or 32-bit PCM or 32-bit float, and a FLAC of verbatim
//! frames.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};

/// A sine of `freq` Hz at `amp` of full scale, `n` samples at `rate`, the same on every channel.
pub fn sine(freq: f64, amp: f64, rate: u32, n: usize) -> Vec<f64> {
    (0..n).map(|k| amp * (TAU * freq * k as f64 / f64::from(rate)).sin()).collect()
}

/// Integers of `bits` that tell their index: sample `k` is `k` times an odd constant, wrapped to `bits`.
pub fn pattern(n: usize, bits: u32) -> Vec<i64> {
    let mask = (1u64 << bits) - 1;
    let half = 1i64 << (bits - 1);
    (0..n as u64).map(|k| (k.wrapping_mul(0x9E37_79B1) & mask).cast_signed() - half).collect()
}

/// How a test WAV stores its samples.
#[derive(Debug, Clone, Copy)]
pub enum Pcm {
    I16,
    I24,
    I32,
    F32,
}

impl Pcm {
    fn bits(self) -> u16 {
        match self {
            Self::I16 => 16,
            Self::I24 => 24,
            Self::I32 | Self::F32 => 32,
        }
    }
}

/// Write a WAV of `values` (full-scale integers, or floats times 2^31 for [Pcm::F32]), `channels` interleaved.
pub fn wav(dir: &Path, name: &str, pcm: Pcm, rate: u32, channels: u16, values: &[i64]) -> PathBuf {
    wav_tagged(dir, name, (pcm, rate, channels), values, &[])
}

/// [wav], with a `LIST` `INFO` chunk of `tags` (four-letter id and text) before its data where any are given.
pub fn wav_tagged(dir: &Path, name: &str, (pcm, rate, channels): (Pcm, u32, u16), values: &[i64], tags: &[(&str, &str)]) -> PathBuf {
    let bytes_per = usize::from(pcm.bits() / 8);
    let mut data = Vec::with_capacity(values.len() * bytes_per);
    for &v in values {
        match pcm {
            Pcm::I16 => data.extend_from_slice(&(v as i16).to_le_bytes()),
            Pcm::I24 => data.extend_from_slice(&(v as i32).to_le_bytes()[..3]),
            Pcm::I32 => data.extend_from_slice(&(v as i32).to_le_bytes()),
            Pcm::F32 => data.extend_from_slice(&((v as f64 / 2f64.powi(31)) as f32).to_le_bytes()),
        }
    }
    let tag: u16 = if matches!(pcm, Pcm::F32) { 3 } else { 1 };
    let block = channels * pcm.bits() / 8;
    let list = info_list(tags);
    let mut f = Vec::new();
    f.extend_from_slice(b"RIFF");
    f.extend_from_slice(&(36 + list.len() as u32 + data.len() as u32).to_le_bytes());
    f.extend_from_slice(b"WAVEfmt ");
    f.extend_from_slice(&16u32.to_le_bytes());
    f.extend_from_slice(&tag.to_le_bytes());
    f.extend_from_slice(&channels.to_le_bytes());
    f.extend_from_slice(&rate.to_le_bytes());
    f.extend_from_slice(&(rate * u32::from(block)).to_le_bytes());
    f.extend_from_slice(&block.to_le_bytes());
    f.extend_from_slice(&pcm.bits().to_le_bytes());
    f.extend_from_slice(&list);
    f.extend_from_slice(b"data");
    f.extend_from_slice(&(data.len() as u32).to_le_bytes());
    f.extend_from_slice(&data);
    let path = dir.join(name);
    std::fs::write(&path, f).expect("write the WAV");
    path
}

/// A `LIST` `INFO` chunk of `tags`, each text ended by a zero and padded to an even length; empty for no tags.
pub fn info_list(tags: &[(&str, &str)]) -> Vec<u8> {
    if tags.is_empty() {
        return Vec::new();
    }
    let mut body = b"INFO".to_vec();
    for (id, text) in tags {
        let mut value = text.as_bytes().to_vec();
        value.push(0);
        body.extend_from_slice(id.as_bytes());
        body.extend_from_slice(&(value.len() as u32).to_le_bytes());
        if value.len() % 2 == 1 {
            value.push(0);
        }
        body.extend_from_slice(&value);
    }
    let mut list = b"LIST".to_vec();
    list.extend_from_slice(&(body.len() as u32).to_le_bytes());
    list.extend_from_slice(&body);
    list
}

/// A full-scale integer of `bits` from a value from -1 to 1.
pub fn quantize(v: f64, bits: u32) -> i64 {
    let full = 2f64.powi(bits.cast_signed() - 1);
    (v * full).round().clamp(-full, full - 1.0) as i64
}

/// Bits written most significant first.
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn new() -> Self {
        Self { out: Vec::new(), acc: 0, n: 0 }
    }

    fn put(&mut self, v: u64, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((v >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                (self.acc, self.n) = (0, 0);
            }
        }
    }

    fn align(&mut self) {
        while self.n != 0 {
            self.put(0, 1);
        }
    }
}

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |mut crc, &b| {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
        }
        crc
    })
}

fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0u16, |mut crc, &b| {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x8005 } else { crc << 1 };
        }
        crc
    })
}

/// The UTF-8-like code of a FLAC frame number, up to 0xFFFF.
fn utf8(n: u64) -> Vec<u8> {
    match n {
        0..0x80 => vec![n as u8],
        0x80..0x800 => vec![0xC0 | (n >> 6) as u8, 0x80 | (n & 0x3F) as u8],
        _ => vec![0xE0 | (n >> 12) as u8, 0x80 | ((n >> 6) & 0x3F) as u8, 0x80 | (n & 0x3F) as u8],
    }
}

/// Write a FLAC of `values` (integers of `bits`), `channels` interleaved, in verbatim frames of 4096 samples.
pub fn flac(dir: &Path, name: &str, bits: u32, rate: u32, channels: u16, values: &[i64]) -> PathBuf {
    flac_tagged(dir, name, (bits, rate, channels), values, &[])
}

/// [flac], with a Vorbis comment block of `comments` (`NAME=value`) after its stream info where any are given.
pub fn flac_tagged(dir: &Path, name: &str, (bits, rate, channels): (u32, u32, u16), values: &[i64], comments: &[&str]) -> PathBuf {
    const BLOCK: usize = 4096;
    let ch = usize::from(channels);
    let samples = values.len() / ch;
    let mut b = Bits::new();
    b.put(u64::from(u32::from_be_bytes(*b"fLaC")), 32);
    b.put(u64::from(comments.is_empty()), 1);
    b.put(0, 7);
    b.put(34, 24);
    b.put(BLOCK as u64, 16);
    b.put(BLOCK as u64, 16);
    b.put(0, 24);
    b.put(0, 24);
    b.put(u64::from(rate), 20);
    b.put(u64::from(channels) - 1, 3);
    b.put(u64::from(bits) - 1, 5);
    b.put(samples as u64, 36);
    b.put(0, 64);
    b.put(0, 64);
    let mut out = b.out;
    if !comments.is_empty() {
        let vendor = b"clip";
        let mut body = (vendor.len() as u32).to_le_bytes().to_vec();
        body.extend_from_slice(vendor);
        body.extend_from_slice(&(comments.len() as u32).to_le_bytes());
        for c in comments {
            body.extend_from_slice(&(c.len() as u32).to_le_bytes());
            body.extend_from_slice(c.as_bytes());
        }
        out.push(0x80 | 4);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend_from_slice(&body);
    }
    for (i, frame) in values.chunks(BLOCK * ch).enumerate() {
        let n = frame.len() / ch;
        let mut h = Bits::new();
        h.put(0b11_1111_1111_1110, 14);
        h.put(0, 2);
        h.put(0b0111, 4);
        h.put(0, 4);
        h.put(u64::from(channels) - 1, 4);
        h.put(0, 3);
        h.put(0, 1);
        for byte in utf8(i as u64) {
            h.put(u64::from(byte), 8);
        }
        h.put(n as u64 - 1, 16);
        let crc = crc8(&h.out);
        h.put(u64::from(crc), 8);
        for c in 0..ch {
            h.put(0, 1);
            h.put(0b000001, 6);
            h.put(0, 1);
            for k in 0..n {
                h.put(frame[k * ch + c] as u64 & ((1 << bits) - 1), bits);
            }
        }
        h.align();
        let crc = crc16(&h.out);
        out.extend_from_slice(&h.out);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    let path = dir.join(name);
    std::fs::write(&path, out).expect("write the FLAC");
    path
}
