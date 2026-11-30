//! Sound buffers checked and placed on the media clock.

use std::num::{NonZeroU16, NonZeroU32};

use eventfull_sound::{Sound, SoundError, SoundShape, TICKS_PER_SECOND};
use eventfull_time::Tick;

fn shape(rate: u32, channels: u16) -> SoundShape {
    SoundShape {
        rate: NonZeroU32::new(rate).expect("not 0"),
        channels: NonZeroU16::new(channels).expect("not 0"),
    }
}

#[test]
fn a_sound_holds_whole_samples_of_every_channel() {
    let stereo = shape(48_000, 2);
    assert_eq!(
        Sound::new(Tick(0), stereo, vec![0.0; 5]).err(),
        Some(SoundError::Interleave { len: 5, channels: 2 })
    );
    let s = Sound::new(Tick(7), stereo, vec![0.0; 6]).expect("three samples");
    assert_eq!(s.len(), 3);
    assert_eq!(s.end(), Some(Tick(7 + 62_500)), "3 samples at 48 kHz are 62.5 us");
    assert!(Sound::new(Tick(0), stereo, Vec::new()).expect("empty").is_empty(), "no sample");
}

#[test]
fn a_samples_tick_is_exact_and_rounded_down() {
    let s = shape(48_000, 1);
    assert_eq!(s.tick_of(Tick(0), 3), Some(Tick(62_500)));
    assert_eq!(s.tick_of(Tick(0), 1), Some(Tick(20_833)), "20833.3 ns, rounded down");
    assert_eq!(s.tick_of(Tick(0), -1), Some(Tick(-20_834)), "rounded down before 0 too");
    assert_eq!(s.tick_of(Tick(0), 48_000), Some(Tick(TICKS_PER_SECOND)));
    assert_eq!(s.tick_of(Tick(i64::MAX), 1), None, "past the clock's ticks");
}
