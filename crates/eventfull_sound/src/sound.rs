//! A buffer of sound: interleaved samples at a rate and a channel count, placed on the media clock.

use alloc::vec::Vec;
use core::num::{NonZeroU16, NonZeroU32};

use eventfull_time::Tick;

use crate::TICKS_PER_SECOND;

/// What sound comes as: 32-bit float samples from -1 to 1, the channels of a sample interleaved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SoundShape {
    /// Samples a second.
    pub rate: NonZeroU32,
    /// Channels: one is the source's channels mixed down, two is stereo.
    pub channels: NonZeroU16,
}

impl SoundShape {
    /// The tick of sample `k` of sound whose sample 0 is at `start`: rounded down to a whole tick; `None` past the
    /// clock's ticks.
    pub fn tick_of(self, start: Tick, k: i64) -> Option<Tick> {
        let off = (i128::from(k) * i128::from(TICKS_PER_SECOND)).div_euclid(i128::from(self.rate.get()));
        i64::try_from(i128::from(start.0) + off).ok().map(Tick)
    }
}

/// Why a sound buffer was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundError {
    /// The values are not a whole number of samples of every channel.
    Interleave {
        /// Values given.
        len: usize,
        /// Channels of a sample.
        channels: u16,
    },
}

impl core::fmt::Display for SoundError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Interleave { len, channels } => write!(f, "{len} values are not whole samples of {channels} channels"),
        }
    }
}

impl core::error::Error for SoundError {}

/// Sound in memory, checked: whole samples of every channel, sample 0 at its start tick.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    start: Tick,
    shape: SoundShape,
    values: Vec<f32>,
}

impl Sound {
    /// Sound of `shape` whose first sample is at `start`, its `values` interleaved.
    ///
    /// # Errors
    ///
    /// `values` is not a whole number of samples of every channel.
    pub fn new(start: Tick, shape: SoundShape, values: Vec<f32>) -> Result<Self, SoundError> {
        let channels = shape.channels.get();
        if !values.len().is_multiple_of(usize::from(channels)) {
            return Err(SoundError::Interleave { len: values.len(), channels });
        }
        Ok(Self { start, shape, values })
    }

    /// The first sample's tick.
    pub fn start(&self) -> Tick {
        self.start
    }

    /// Its rate and channels.
    pub fn shape(&self) -> SoundShape {
        self.shape
    }

    /// Its values, the channels of each sample interleaved.
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// Samples of every channel.
    pub fn len(&self) -> usize {
        self.values.len() / usize::from(self.shape.channels.get())
    }

    /// Whether it holds no sample.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The tick after its last sample; `None` past the clock's ticks.
    pub fn end(&self) -> Option<Tick> {
        self.shape.tick_of(self.start, i64::try_from(self.len()).ok()?)
    }

    /// Its values, the buffer given up.
    pub fn into_values(self) -> Vec<f32> {
        self.values
    }
}
