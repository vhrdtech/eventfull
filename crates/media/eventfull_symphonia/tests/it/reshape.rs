//! A sound file read at other rates and channels through Reshape.

use core::num::{NonZeroU16, NonZeroU32};
use std::f64::consts::TAU;

use eventfull_sound::{SoundRead, SoundShape, SoundStream};
use eventfull_symphonia::{Reshape, SoundFile};
use eventfull_time::{Tick, TickSpan};

use crate::clip::{Pcm, quantize, sine, wav};

const NS: i64 = 1_000_000_000;

fn shape(rate: u32, channels: u16) -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(rate).expect("not zero"),
        channels: NonZeroU16::new(channels).expect("not zero"),
    }
}

/// A file of a 1 kHz sine at half scale, 32-bit, `secs` long.
fn sine_file(dir: &std::path::Path, rate: u32, channels: u16, secs: f64) -> SoundFile {
    let n = (f64::from(rate) * secs) as usize;
    let values: Vec<i64> = sine(1_000.0, 0.5, rate, n)
        .iter()
        .flat_map(|v| std::iter::repeat_n(quantize(*v, 32), usize::from(channels)))
        .collect();
    let path = wav(dir, &format!("sine{rate}x{channels}.wav"), Pcm::I32, rate, channels, &values);
    SoundFile::open_path(&path).expect("open the WAV")
}

/// Every sample of `span` at `shape`, read `chunk` values at a time.
fn read_all<R: SoundRead>(reader: &mut R, span: TickSpan, shape: SoundShape, chunk: usize) -> Vec<f32> {
    let mut stream = reader.sound(span, shape).expect("open the span");
    let (mut all, mut buf) = (Vec::new(), vec![0.0; chunk]);
    loop {
        let n = stream.read(&mut buf).expect("read");
        if n == 0 {
            return all;
        }
        all.extend_from_slice(&buf[..n]);
    }
}

/// The largest difference of `got`, `channels` interleaved, from the sine at its sample times.
fn worst(got: &[f32], start: i64, rate: u32, channels: usize) -> f64 {
    got.chunks_exact(channels)
        .enumerate()
        .flat_map(|(m, s)| {
            let t = start as f64 / NS as f64 + m as f64 / f64::from(rate);
            let want = 0.5 * (TAU * 1_000.0 * t).sin();
            s.iter().map(move |v| (f64::from(*v) - want).abs())
        })
        .fold(0.0, f64::max)
}

#[test]
fn a_192_khz_mono_file_plays_at_48_khz_stereo_on_time() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let mut reader = Reshape::new(sine_file(dir.path(), 192_000, 1, 1.0));
    let span = TickSpan::new(Tick(NS / 10), Tick(NS / 5)).expect("a span");
    let got = read_all(&mut reader, span, shape(48_000, 2), 4096);
    assert_eq!(got.len(), 4_800 * 2, "a tenth of a second of stereo");
    let err = worst(&got, NS / 10, 48_000, 2);
    assert!(err < 1e-3, "off the sine by {err}");
}

#[test]
fn a_44_1_khz_file_plays_at_48_khz_on_time() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let mut reader = Reshape::new(sine_file(dir.path(), 44_100, 2, 1.0));
    let start = 333_333_333;
    let span = TickSpan::new(Tick(start), Tick(start + NS / 4)).expect("a span");
    let got = read_all(&mut reader, span, shape(48_000, 1), 999);
    assert_eq!(got.len(), 12_000);
    // the span starts between two input samples: the sound is placed within half an input sample, 11 us here,
    // which for this sine is at most 0.5 * 2 pi * 1 kHz * 11.3 us
    let err = worst(&got, start, 48_000, 1);
    assert!(err < 0.036, "off the sine by {err}");
}

#[test]
fn a_48_khz_file_plays_at_192_khz_on_time() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let mut reader = Reshape::new(sine_file(dir.path(), 48_000, 1, 0.5));
    let span = TickSpan::new(Tick(NS / 10), Tick(NS / 5)).expect("a span");
    let got = read_all(&mut reader, span, shape(192_000, 1), 4096);
    assert_eq!(got.len(), 19_200);
    let err = worst(&got, NS / 10, 192_000, 1);
    assert!(err < 1e-3, "off the sine by {err}");
}

#[test]
fn small_reads_give_what_one_large_read_gives() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let mut reader = Reshape::new(sine_file(dir.path(), 192_000, 1, 0.5));
    let span = TickSpan::new(Tick(NS / 20), Tick(NS / 10)).expect("a span");
    let large = read_all(&mut reader, span, shape(48_000, 2), 1 << 16);
    let small = read_all(&mut reader, span, shape(48_000, 2), 14);
    assert_eq!(small, large);
}

#[test]
fn the_sound_ends_where_the_file_ends() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let mut reader = Reshape::new(sine_file(dir.path(), 192_000, 1, 1.0));
    let span = TickSpan::new(Tick(9 * NS / 10), Tick(3 * NS / 2)).expect("a span");
    let got = read_all(&mut reader, span, shape(48_000, 1), 4096);
    assert!((4_800..=4_801).contains(&got.len()), "{} samples to the file's end", got.len());
}

#[test]
fn the_same_rate_mixes_channels_only() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let mut reader = Reshape::new(sine_file(dir.path(), 48_000, 2, 0.2));
    let span = TickSpan::new(Tick(NS / 20), Tick(NS / 10)).expect("a span");
    let mixed = read_all(&mut reader, span, shape(48_000, 1), 4096);
    let own = read_all(reader.inner_mut(), span, shape(48_000, 2), 4096);
    assert_eq!(mixed.len() * 2, own.len());
    assert!(mixed.iter().zip(own.as_chunks::<2>().0).all(|(m, [l, r])| *m == (l + r) / 2.0));
}
