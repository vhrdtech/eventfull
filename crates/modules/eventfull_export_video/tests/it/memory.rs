//! What a long film holds in memory while it is made.

use std::io::{Seek, SeekFrom, Write};
use std::time::Duration;

use eventfull_export_video::{Encoder, FilmSettings, Sound, Sounds};
use eventfull_testalloc::live_bytes;

/// A file that only counts.
struct Nowhere(u64);

impl Write for Nowhere {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Nowhere {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Ok(self.0)
    }
}

/// The most the index of a film takes for each frame and each packet of sound: about 100 bytes, doubled as a list grows.
const PIECE_BYTES_MAX: i64 = 256;

#[test]
fn ten_minutes_hold_their_index_alone() {
    const SIDE: u32 = 64;
    const FRAMES: u32 = 30;
    let settings = FilmSettings {
        size: [SIDE; 2],
        rate_max: FRAMES,
        sounds: Sounds::One(Sound::Data),
    };
    let mut encoder = Encoder::new(Nowhere(0), settings).expect("starts");
    let second = crate::scene::tone(440.0, 1);
    let mut held = Vec::new();
    for minute in 0..10 {
        for at in minute * 60..(minute + 1) * 60 {
            encoder.sound(Sound::Data, &second).expect("fits");
            for number in 0..FRAMES {
                let since = Duration::from_secs(at) + Duration::from_secs(1) * number / FRAMES;
                let picture = vec![(at as u32 * FRAMES + number) as u8; (SIDE * SIDE * 4) as usize];
                encoder.frame(since, &picture).expect("fits");
            }
        }
        held.push(live_bytes());
    }
    let grown = held[9] - held[0];
    let pieces = 9 * 60 * i64::from(FRAMES + 48_000 / 1024 + 1);
    assert!(grown <= pieces * PIECE_BYTES_MAX, "nine minutes took {grown} bytes for {pieces} pieces: {held:?}");
}
