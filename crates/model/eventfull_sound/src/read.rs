//! Reading sound: an audio stream's info, the [SoundRead] trait and the [SoundStream] of a span.

use alloc::vec;
use core::num::{NonZeroU16, NonZeroU32};

use eventfull_time::{Tick, TickSpan, Ticks};

use crate::{Sound, SoundShape};

/// An audio stream as a reader sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    /// Samples a second.
    pub rate: NonZeroU32,
    /// Channels.
    pub channels: NonZeroU16,
    /// How long the stream is on its media clock; `None` where the source does not say.
    pub length: Option<Ticks>,
}

impl AudioInfo {
    /// The stream's own rate and channels.
    pub fn shape(&self) -> SoundShape {
        SoundShape { rate: self.rate, channels: self.channels }
    }
}

/// The sound of a span, read on from a seek: sample `k` is the sound at `start + k / rate`.
///
/// Silence fills where the source has no sound: before its first sample and over a jump in its timestamps. The sound
/// ends at the span's end, or where the source's sound ends.
pub trait SoundStream {
    /// Why a read failed.
    type Error: core::error::Error + Send + Sync + 'static;

    /// Its rate and channels.
    fn shape(&self) -> SoundShape;

    /// The tick of its sample 0.
    fn start(&self) -> Tick;

    /// Fill `out` with the next samples, the channels of each interleaved: the values written, a whole number of
    /// samples, 0 at the end.
    ///
    /// `out` holds at least one sample of every channel; a reader may panic on a shorter one.
    ///
    /// # Errors
    ///
    /// The source could not be read or decoded.
    fn read(&mut self, out: &mut [f32]) -> Result<usize, Self::Error>;
}

/// A source's sound read by span: a file through a decoder, a raw proxy, a generated tone.
///
/// Ticks count the source's media clock: a tick is a nanosecond ([TICKS_PER_SECOND](crate::TICKS_PER_SECOND)),
/// tick 0 the earliest start of the source's streams. Each call seeks; reading on from there does not.
pub trait SoundRead {
    /// Why a read failed.
    type Error: core::error::Error + Send + Sync + 'static;
    /// The sound of a span.
    type Stream<'r>: SoundStream<Error = Self::Error>
    where
        Self: 'r;

    /// The stream read.
    fn info(&self) -> &AudioInfo;

    /// The sound of `span`, resampled to `shape`: sample 0 at the span's start.
    ///
    /// # Errors
    ///
    /// The source could not seek or decode, or refuses `shape`.
    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<Self::Stream<'_>, Self::Error>;

    /// Samples `from .. from + count` at the stream's own rate and channels, sample 0 at tick 0: silence before the
    /// source's sound and past its end. `None` for a range past the clock's ticks.
    ///
    /// # Errors
    ///
    /// As [SoundRead::sound].
    fn samples(&mut self, from: i64, count: usize) -> Result<Option<Sound>, Self::Error> {
        let shape = self.info().shape();
        let to = i64::try_from(count).ok().and_then(|n| from.checked_add(n));
        let span = to.and_then(|to| TickSpan::new(shape.tick_of(Tick(0), from)?, shape.tick_of(Tick(0), to)?));
        let Some(span) = span else {
            return Ok(None);
        };
        let Some(len) = count.checked_mul(usize::from(shape.channels.get())) else {
            return Ok(None);
        };
        let mut values = vec![0.0; len];
        let mut stream = self.sound(span, shape)?;
        let mut at = 0;
        while let Some(rest) = values.get_mut(at..).filter(|r| !r.is_empty()) {
            let n = stream.read(rest)?;
            if n == 0 {
                break;
            }
            at += n;
        }
        Ok(Some(Sound::new(span.start(), shape, values).expect("whole samples of every channel")))
    }
}
