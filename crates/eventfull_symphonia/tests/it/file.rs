//! A sound file read block by block and by span, at its own shape.

use core::num::{NonZeroU16, NonZeroU32};

use eventfull_sound::{SoundRead, SoundShape};
use eventfull_symphonia::{Encoding, SoundFile, SymphoniaError};
use eventfull_time::{Tick, TickSpan, Ticks};

use crate::clip::{Pcm, flac, pattern, wav};

const RATE: u32 = 192_000;

/// Every block of `file` as `T`, joined; the block indices must follow on.
fn all_blocks<T: eventfull_symphonia::FileSample>(file: &mut SoundFile) -> Vec<T> {
    let (mut all, mut block) = (Vec::new(), Vec::new());
    let channels = usize::from(file.info().channels.get());
    while let Some(at) = file.next_block::<T>(&mut block).expect("read a block") {
        assert_eq!(at as usize, all.len() / channels, "blocks follow on");
        all.extend_from_slice(&block);
    }
    all
}

#[test]
fn a_16_bit_wav_at_192_khz_reads_every_sample_as_stored() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let values = pattern(RATE as usize, 16);
    let path = wav(dir.path(), "a.wav", Pcm::I16, RATE, 1, &values);
    let mut file = SoundFile::open_path(&path).expect("open the WAV");
    assert_eq!(file.info().rate.get(), RATE);
    assert_eq!(file.info().channels.get(), 1);
    assert_eq!(file.info().length, Some(Ticks(1_000_000_000)));
    assert_eq!(file.encoding(), Encoding::Int16);
    let read: Vec<i16> = all_blocks(&mut file);
    assert_eq!(read, values.iter().map(|&v| v as i16).collect::<Vec<_>>());
}

#[test]
fn a_32_bit_wav_at_192_khz_reads_every_sample_as_stored() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let values = pattern(RATE as usize / 2, 32);
    let path = wav(dir.path(), "a.wav", Pcm::I32, RATE, 1, &values);
    let mut file = SoundFile::open_path(&path).expect("open the WAV");
    assert_eq!(file.encoding(), Encoding::Int32);
    assert_eq!(file.info().length, Some(Ticks(500_000_000)));
    let read: Vec<i32> = all_blocks(&mut file);
    assert_eq!(read, values.iter().map(|&v| v as i32).collect::<Vec<_>>());
    file.rewind().expect("rewind");
    let again: Vec<i32> = all_blocks(&mut file);
    assert_eq!(again, read, "a rewound file reads the same");
}

#[test]
fn a_24_bit_wav_reads_as_full_scale_32_bit() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let values = pattern(10_000, 24);
    let path = wav(dir.path(), "a.wav", Pcm::I24, 48_000, 2, &values);
    let mut file = SoundFile::open_path(&path).expect("open the WAV");
    assert_eq!(file.encoding(), Encoding::Int24);
    assert_eq!(file.info().channels.get(), 2);
    let read: Vec<i32> = all_blocks(&mut file);
    assert_eq!(read, values.iter().map(|&v| (v as i32) << 8).collect::<Vec<_>>());
}

#[test]
fn a_float_wav_reads_as_floats() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let values = pattern(4_000, 24).iter().map(|v| v << 8).collect::<Vec<_>>();
    let path = wav(dir.path(), "a.wav", Pcm::F32, 44_100, 1, &values);
    let mut file = SoundFile::open_path(&path).expect("open the WAV");
    assert_eq!(file.encoding(), Encoding::Float32);
    let read: Vec<f32> = all_blocks(&mut file);
    let want: Vec<f32> = values.iter().map(|&v| (v as f64 / 2f64.powi(31)) as f32).collect();
    assert_eq!(read, want);
}

#[test]
fn a_flac_reads_every_sample_as_stored() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    for bits in [16, 24] {
        let values = pattern(2 * 20_000, bits);
        let path = flac(dir.path(), &format!("a{bits}.flac"), bits, RATE, 2, &values);
        let mut file = SoundFile::open_path(&path).expect("open the FLAC");
        assert_eq!(file.info().rate.get(), RATE);
        assert_eq!(file.info().channels.get(), 2);
        assert_eq!(file.info().length, RATE.checked_div(1).map(|_| Ticks(20_000 * 1_000_000_000 / i64::from(RATE))));
        let read: Vec<i32> = all_blocks(&mut file);
        assert_eq!(read, values.iter().map(|&v| (v as i32) << (32 - bits)).collect::<Vec<_>>(), "{bits} bits");
    }
}

/// The values a span read at the file's own shape gives, `count` samples from sample `from`.
fn span_of(file: &mut SoundFile, from: i64, count: usize) -> Vec<f32> {
    file.samples(from, count).expect("read the span").expect("a span on the clock").into_values()
}

#[test]
fn a_span_reads_the_samples_at_its_ticks_after_a_seek() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let values = pattern(RATE as usize, 16);
    let as_f32 = |v: &i64| *v as f32 / 32768.0;
    for path in [
        wav(dir.path(), "a.wav", Pcm::I16, RATE, 1, &values),
        flac(dir.path(), "a.flac", 16, RATE, 1, &values),
    ] {
        let mut file = SoundFile::open_path(&path).expect("open the file");
        let mid = span_of(&mut file, 150_001, 3_000);
        assert_eq!(mid, values[150_001..153_001].iter().map(as_f32).collect::<Vec<_>>(), "{path:?} after a seek");
        let early = span_of(&mut file, 7, 100);
        assert_eq!(early, values[7..107].iter().map(as_f32).collect::<Vec<_>>(), "{path:?} after a seek back");
    }
}

#[test]
fn silence_fills_before_the_first_sample_and_past_the_last() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let values = pattern(1_000, 16);
    let path = wav(dir.path(), "a.wav", Pcm::I16, RATE, 1, &values);
    let mut file = SoundFile::open_path(&path).expect("open the WAV");
    let read = span_of(&mut file, -10, 1_020);
    assert!(read[..10].iter().all(|v| *v == 0.0), "silence before the file");
    assert_eq!(read[10..1_010], values.iter().map(|v| *v as f32 / 32768.0).collect::<Vec<_>>()[..]);
    assert!(read[1_010..].iter().all(|v| *v == 0.0), "silence past the file");
    assert!(span_of(&mut file, 5_000, 10).iter().all(|v| *v == 0.0), "a span past the end is silent");
}

#[test]
fn a_shape_other_than_the_files_own_is_refused() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let path = wav(dir.path(), "a.wav", Pcm::I16, RATE, 1, &pattern(100, 16));
    let mut file = SoundFile::open_path(&path).expect("open the WAV");
    let shape = SoundShape {
        rate: NonZeroU32::new(48_000).expect("not zero"),
        channels: NonZeroU16::MIN,
    };
    let span = TickSpan::new(Tick(0), Tick(1_000)).expect("a span");
    assert!(matches!(file.sound(span, shape), Err(SymphoniaError::Shape)));
}

#[test]
fn a_file_that_is_not_sound_is_refused() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let path = dir.path().join("a.wav");
    std::fs::write(&path, b"not a sound file at all").expect("write");
    assert!(matches!(SoundFile::open_path(&path), Err(SymphoniaError::Decode(_))));
    assert!(matches!(SoundFile::open_path(&dir.path().join("missing.wav")), Err(SymphoniaError::Open(_))));
}
