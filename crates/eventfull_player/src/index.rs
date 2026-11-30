//! The frame index the player reads by: a frame's span and keyframe flag by ordinal, the ordinal at a tick.

use eventfull_picture::{FixedRate, FrameRef, VideoInfo};
use eventfull_time::{Period, Ratio64, SeriesTiming, Tick};

use crate::TICKS_PER_SECOND;

/// A video's frame index: [FixedRate] for a constant rate, the scanned index for a variable one.
pub trait FrameIndex: Send + Sync {
    /// Frames indexed; it may grow while a file is still being written.
    fn len(&self) -> u64;
    /// Whether no frame is indexed.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Frame `ordinal`; none past the index.
    fn frame(&self, ordinal: u64) -> Option<FrameRef>;
    /// The last frame starting at or before `t`; none before the first frame.
    fn ordinal_at(&self, t: Tick) -> Option<u64>;
}

impl FrameIndex for FixedRate {
    fn len(&self) -> u64 {
        self.len
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        Self::frame(self, ordinal)
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        Self::ordinal_at(self, t)
    }
}

/// The fixed-rate index a stream's info gives: its rate and length, frame 0 at tick 0, every frame a keyframe
/// (the info does not say which are). None where the stream gives no rate or no length.
pub fn fixed_rate_of(info: &VideoInfo) -> Option<FixedRate> {
    let rate = info.frame_rate?;
    let length = info.length?;
    let ticks_num = u64::from(rate.den.get()).checked_mul(TICKS_PER_SECOND.unsigned_abs())?;
    let period = Period::new(Ratio64::new(ticks_num, u64::from(rate.num.get()))?);
    // frames starting before the end: ceil(length · num / (den · 1 s))
    let frames = u128::try_from(length.0).ok()? * u128::from(rate.num.get());
    let len = u64::try_from(frames.div_ceil(u128::from(ticks_num))).ok()?;
    Some(FixedRate {
        timing: SeriesTiming { start: Tick(0), period },
        len,
        keyframe_every: 0,
    })
}

/// The keyframe at or before `ordinal`, at most `search_max` frames back; else `ordinal` itself.
pub(crate) fn keyframe_at_or_before(index: &dyn FrameIndex, ordinal: u64, search_max: u64) -> u64 {
    let lowest = ordinal.saturating_sub(search_max);
    (lowest..=ordinal).rev().find(|&o| index.frame(o).is_some_and(|f| f.keyframe)).unwrap_or(ordinal)
}

/// The first keyframe at or after `ordinal`; past `search_max` frames on without one, the frame there; none where
/// the index ends first.
pub(crate) fn keyframe_at_or_after(index: &dyn FrameIndex, ordinal: u64, search_max: u64) -> Option<u64> {
    let last = index.len().checked_sub(1)?;
    if ordinal > last {
        return None;
    }
    let highest = ordinal.saturating_add(search_max);
    let found = (ordinal..=highest.min(last)).find(|&o| index.frame(o).is_some_and(|f| f.keyframe));
    found.or((highest <= last).then_some(highest))
}
