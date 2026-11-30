//! A video's frame index: a frame's place, presentation span and keyframe flag, and a fixed-rate index.

use eventfull_time::{Rounding, SeriesTiming, Tick, TickSpan};
use exact_units::Index;

/// One frame of a source's index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRef {
    /// Its place in the source, from 0.
    pub ordinal: u64,
    /// Its presentation span on the source's clock: from its time to the next frame's.
    pub span: TickSpan,
    /// Whether it is a keyframe: seeking decodes from one.
    pub keyframe: bool,
}

/// A fixed-rate frame index: frame `i` at `start + i · period`.
///
/// A source whose frames come at a constant rate (a camera, a proxy, frames extracted at 2 per second) answers its
/// index from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedRate {
    /// Where frame 0 is and the exact period.
    pub timing: SeriesTiming,
    /// Frames indexed.
    pub len: u64,
    /// Keyframes every this many frames, from frame 0; 0 or 1: every frame.
    pub keyframe_every: u64,
}

impl FixedRate {
    /// Frame `ordinal`: its span rounded down to whole ticks at both ends, so spans tile without gaps.
    pub fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        if ordinal >= self.len {
            return None;
        }
        let start = self.timing.tick_of_rounded(Index::new(ordinal), Rounding::Floor)?;
        let end = self.timing.tick_of_rounded(Index::new(ordinal.checked_add(1)?), Rounding::Floor)?;
        let keyframe = self.keyframe_every <= 1 || ordinal.is_multiple_of(self.keyframe_every);
        Some(FrameRef { ordinal, span: TickSpan::new(start, end)?, keyframe })
    }

    /// The last frame starting at or before `t`; none before frame 0. Past the last frame, the last.
    pub fn ordinal_at(&self, t: Tick) -> Option<u64> {
        let last = self.len.checked_sub(1)?;
        let i = self.timing.index_at(t, Rounding::Floor)?.get();
        // the span's start is rounded down, so the frame at `i + 1` may start at `t` already
        let i = if self.frame(i + 1).is_some_and(|f| f.span.start() <= t) {
            i + 1
        } else {
            i
        };
        Some(i.min(last))
    }
}
