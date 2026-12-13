//! Plain and extensible WAV input resampled to the output rate (P2555).

use std::f64::consts::PI;
use std::io::Write;
use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;

use eventfull_ffmpeg::SoundReader;
use eventfull_sound::SoundShape;
use eventfull_time::{Tick, TickSpan};

const TONE_HZ: f64 = 440.0;
/// PCM subformat GUID of `WAVE_FORMAT_EXTENSIBLE`: 00000001-0000-0010-8000-00AA00389B71.
const PCM_SUBFORMAT: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

fn span(from_ns: i64, to_ns: i64) -> TickSpan {
    TickSpan::new(Tick(from_ns), Tick(to_ns)).expect("ordered")
}

/// A 440 Hz tone, `samples` long, the same on every one of `channels`, as 16-bit PCM at `rate` a second.
fn tone(rate: u32, channels: u16, samples: usize) -> Vec<i16> {
    let mut out = Vec::with_capacity(samples * usize::from(channels));
    for k in 0..samples {
        let t = k as f64 / f64::from(rate);
        let v = (0.5 * f64::from(i16::MAX) * (2.0 * PI * TONE_HZ * t).sin()) as i16;
        out.extend(std::iter::repeat_n(v, usize::from(channels)));
    }
    out
}

/// A WAV file of `pcm` (16-bit, interleaved) at `rate`/`channels`: a plain `WAVEFORMATEX` fmt chunk with no channel
/// mask when `mask` is `None`, a `WAVE_FORMAT_EXTENSIBLE` one with it otherwise.
fn write_wav(path: &Path, rate: u32, channels: u16, mask: Option<u32>, pcm: &[i16]) {
    let data: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
    let block_align = channels * 2;
    let byte_rate = rate * u32::from(block_align);
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&(if mask.is_some() { 0xFFFEu16 } else { 1u16 }).to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&byte_rate.to_le_bytes());
    fmt.extend_from_slice(&block_align.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    if let Some(mask) = mask {
        fmt.extend_from_slice(&22u16.to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());
        fmt.extend_from_slice(&mask.to_le_bytes());
        fmt.extend_from_slice(&PCM_SUBFORMAT);
    }
    let fmt_size = u32::try_from(fmt.len()).expect("a fmt chunk is short");
    let data_size = u32::try_from(data.len()).expect("a test file is short");
    let riff_size = 4 + (8 + fmt_size) + (8 + data_size);
    let mut f = std::fs::File::create(path).expect("create");
    f.write_all(b"RIFF").expect("write");
    f.write_all(&riff_size.to_le_bytes()).expect("write");
    f.write_all(b"WAVE").expect("write");
    f.write_all(b"fmt ").expect("write");
    f.write_all(&fmt_size.to_le_bytes()).expect("write");
    f.write_all(&fmt).expect("write");
    f.write_all(b"data").expect("write");
    f.write_all(&data_size.to_le_bytes()).expect("write");
    f.write_all(&data).expect("write");
}

/// `len_ns` of sound from `reader`'s start, resampled to `out_rate` and `channels`.
fn read_all(reader: &mut SoundReader, len_ns: i64, out_rate: u32, channels: u16) -> Vec<f32> {
    let shape = SoundShape {
        rate: NonZeroU32::new(out_rate).expect("not zero"),
        channels: NonZeroU16::new(channels).expect("not zero"),
    };
    let mut audio = reader.sound(span(0, len_ns), shape).expect("resample");
    let mut out = Vec::new();
    let mut buf = vec![0.0; 1_000 * usize::from(channels)];
    loop {
        let n = audio.read(&mut buf).expect("read");
        if n == 0 {
            return out;
        }
        out.extend_from_slice(buf.get(..n).expect("n is at most the buffer"));
    }
}

/// The phase (rad) and amplitude of channel `ch` of `interleaved`, `rate` a second from 0, against the 440 Hz tone.
fn channel_phase(interleaved: &[f32], channels: usize, ch: usize, rate: u32) -> (f64, f64) {
    let samples: Vec<f32> = interleaved
        .chunks_exact(channels)
        .map(|frame| *frame.get(ch).expect("ch is one of channels"))
        .collect();
    let (mut s, mut c) = (0.0, 0.0);
    for (k, v) in samples.iter().enumerate() {
        let w = 2.0 * PI * TONE_HZ * (k as f64 / f64::from(rate));
        s += f64::from(*v) * w.sin();
        c += f64::from(*v) * w.cos();
    }
    let n = samples.len() as f64 / 2.0;
    (c.atan2(s), s.hypot(c) / n)
}

/// A WAV of `channels` at `in_rate`, plain or extensible, decodes and resamples to `out_rate` in phase with its
/// tone, on every channel.
fn resamples(in_rate: u32, channels: u16, mask: Option<u32>, out_rate: u32) {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("sound.wav");
    let samples = usize::try_from(in_rate).expect("a rate fits usize");
    write_wav(&path, in_rate, channels, mask, &tone(in_rate, channels, samples));
    let mut reader = SoundReader::open(&path).expect("open");
    let got = read_all(&mut reader, 1_000_000_000, out_rate, channels);
    assert_eq!(got.len(), usize::from(channels) * usize::try_from(out_rate).expect("fits"), "one second resampled");
    let one_sample = 2.0 * PI * TONE_HZ / f64::from(out_rate.min(in_rate));
    for ch in 0..usize::from(channels) {
        let (p, a) = channel_phase(&got, usize::from(channels), ch, out_rate);
        assert!(
            p.abs() < one_sample,
            "{in_rate} Hz, {channels}ch, mask {mask:?} -> {out_rate} Hz: channel {ch} is {p} rad off"
        );
        assert!(a > 0.1, "{in_rate} Hz, {channels}ch, mask {mask:?} -> {out_rate} Hz: channel {ch} amplitude {a}");
    }
}

#[test]
fn a_plain_wav_resamples_on_every_rate_and_channel_count() {
    for in_rate in [44_100, 48_000] {
        for channels in [1, 2] {
            resamples(in_rate, channels, None, 16_000);
        }
    }
}

#[test]
fn an_extensible_wav_resamples_on_every_rate_and_channel_count() {
    for in_rate in [44_100, 48_000] {
        for (channels, mask) in [(1, 0x4), (2, 0x3)] {
            resamples(in_rate, channels, Some(mask), 16_000);
        }
    }
}
