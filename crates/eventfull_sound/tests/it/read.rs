//! The reading contract: a source's sound by span and by index, implemented over a generated ramp.

use std::num::{NonZeroU16, NonZeroU32};

use eventfull_sound::{AudioInfo, SoundRead, SoundShape, SoundStream, TICKS_PER_SECOND};
use eventfull_time::{Tick, TickSpan, Ticks};

/// Why the generated source refused a read.
#[derive(Debug)]
struct Refused;

impl core::fmt::Display for Refused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("only the source's own shape")
    }
}

impl std::error::Error for Refused {}

/// One second of mono sound at 1 kHz from tick 0: sample `k` is `k`, then silence.
struct Ramp {
    info: AudioInfo,
}

const RATE: i64 = 1_000;

impl Ramp {
    fn new() -> Self {
        Self {
            info: AudioInfo {
                rate: NonZeroU32::new(1_000).expect("not 0"),
                channels: NonZeroU16::MIN,
                length: Some(Ticks(TICKS_PER_SECOND)),
            },
        }
    }
}

/// The ramp from sample `next` to sample `end`.
struct RampStream {
    shape: SoundShape,
    start: Tick,
    next: i64,
    end: i64,
}

impl SoundStream for RampStream {
    type Error = Refused;

    fn shape(&self) -> SoundShape {
        self.shape
    }

    fn start(&self) -> Tick {
        self.start
    }

    fn read(&mut self, out: &mut [f32]) -> Result<usize, Refused> {
        let n = usize::try_from(self.end - self.next).expect("ordered").min(out.len());
        for (k, v) in (self.next..).zip(&mut out[..n]) {
            *v = if (0..RATE).contains(&k) { k as f32 } else { 0.0 };
        }
        self.next += i64::try_from(n).expect("small");
        Ok(n)
    }
}

impl SoundRead for Ramp {
    type Error = Refused;
    type Stream<'r> = RampStream;

    fn info(&self) -> &AudioInfo {
        &self.info
    }

    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<RampStream, Refused> {
        if shape != self.info.shape() {
            return Err(Refused);
        }
        let sample = |t: Tick| (i128::from(t.0) * i128::from(RATE)).div_euclid(i128::from(TICKS_PER_SECOND)) as i64;
        Ok(RampStream {
            shape,
            start: span.start(),
            next: sample(span.start()),
            end: sample(span.end()),
        })
    }
}

#[test]
fn a_span_streams_its_samples_in_buffers() {
    let mut r = Ramp::new();
    let span = TickSpan::new(Tick(10_000_000), Tick(15_000_000)).expect("ordered");
    let mut s = r.sound(span, r.info().shape()).expect("read");
    assert_eq!(s.start(), Tick(10_000_000));
    let mut out = [0.0; 3];
    assert_eq!(s.read(&mut out).expect("read"), 3);
    assert_eq!(out, [10.0, 11.0, 12.0]);
    assert_eq!(s.read(&mut out).expect("read"), 2, "the span ends at sample 15");
    assert_eq!(out[..2], [13.0, 14.0]);
    assert_eq!(s.read(&mut out).expect("read"), 0, "the end");
    let stereo = SoundShape { channels: NonZeroU16::new(2).expect("not 0"), ..r.info().shape() };
    assert!(r.sound(span, stereo).is_err(), "a source may refuse a shape");
}

#[test]
fn samples_by_index_are_silent_outside_the_sound() {
    let mut r = Ramp::new();
    let s = r.samples(-2, 4).expect("read").expect("in the clock's ticks");
    assert_eq!(s.values(), [0.0, 0.0, 0.0, 1.0], "silence before tick 0, then the ramp");
    assert_eq!(s.start(), Tick(-2_000_000));
    let end = r.samples(998, 4).expect("read").expect("in the clock's ticks");
    assert_eq!(end.values(), [998.0, 999.0, 0.0, 0.0], "silence past the end");
    assert_eq!(r.samples(i64::MAX - 1, 4).expect("read"), None, "past the clock's ticks");
}
