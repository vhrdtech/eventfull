//! The frame index the player reads by: the fixed rate a stream's info gives, keyframes near a frame.

use core::task::Poll;

use eventfull_picture::{FixedRate, FrameIndex, VideoInfo};
use eventfull_time::{Period, Ratio64, SeriesTiming, Tick, TickSpan};

use crate::TICKS_PER_SECOND;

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

/// From the first frame's start to the last frame's end.
pub(crate) fn extent_of(index: &dyn FrameIndex) -> Option<TickSpan> {
    let first = index.frame(0)?;
    let last = index.frame(index.len().checked_sub(1)?)?;
    TickSpan::new(first.span.start(), last.span.end())
}

/// [extent_of] from what the index holds in memory; none while it reads either end.
pub(crate) fn extent_known(index: &dyn FrameIndex) -> Option<TickSpan> {
    let (Poll::Ready(Some(first)), Poll::Ready(Some(last))) = (index.poll_key(0), index.poll_frame(index.len().checked_sub(1)?)) else {
        return None;
    };
    TickSpan::new(first.start, last.span.end())
}

/// The extent from what the index holds in memory, for the UI's thread: frame 0's start as key 0's, the last frame's
/// end; `opened`'s end where the index is reading either.
pub(crate) fn extent_held(index: &dyn FrameIndex, opened: TickSpan) -> TickSpan {
    let start = match index.poll_key(0) {
        Poll::Ready(Some(k)) => k.start,
        Poll::Ready(None) | Poll::Pending => opened.start(),
    };
    let end = match index.len().checked_sub(1).map(|last| index.poll_frame(last)) {
        Some(Poll::Ready(Some(f))) => f.span.end(),
        Some(Poll::Ready(None) | Poll::Pending) | None => opened.end(),
    };
    TickSpan::new(start, end).unwrap_or(opened)
}
