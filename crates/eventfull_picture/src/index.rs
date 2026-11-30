//! A video's frame index: a frame's place, presentation span and keyframe flag; a fixed-rate index and a list of scanned frames.

use alloc::vec::Vec;

use eventfull_time::{Rounding, SeriesTiming, Tick, TickSpan, Ticks};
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

/// A video's frame index: [FixedRate] for a constant rate, a [FrameList] for a variable one.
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

/// One frame as a scan of a file finds it: the item of a frame index track.
///
/// Its start is the item's tick; `keyframe` and `offset` are the item's fields (`eventfull_core::media::Frame`). Its
/// span ends where the next frame starts, the last frame's by its own duration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IndexedFrame {
    /// Its presentation time on the source's clock.
    pub start: Tick,
    /// Whether it is a keyframe: seeking decodes from one.
    pub keyframe: bool,
    /// Byte offset of its packet in the file, where the demuxer gives it.
    pub offset: Option<u64>,
}

/// Why a frame was not added to a [FrameList].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameListError {
    /// The frame does not start after the last frame of the list: frames are added in presentation order.
    NotAfterLast {
        /// The frame's start.
        start: Tick,
        /// The last frame's start.
        last: Tick,
    },
    /// The duration is negative.
    NegativeDuration,
}

impl core::fmt::Display for FrameListError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotAfterLast { start, last } => write!(f, "a frame at {} ns does not start after the last at {} ns", start.0, last.0),
            Self::NegativeDuration => f.write_str("a frame's duration is negative"),
        }
    }
}

impl core::error::Error for FrameListError {}

/// A variable-rate frame index: frames in presentation order, each starting after the one before.
///
/// A frame's span runs to the next frame's start; the last frame's by the duration it was added with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameList {
    frames: Vec<IndexedFrame>,
    last_duration: Ticks,
}

impl FrameList {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `frame` after the last, `duration` long until a later frame starts.
    ///
    /// # Errors
    ///
    /// The frame does not start after the last frame, or `duration` is negative; the list is unchanged.
    pub fn push(&mut self, frame: IndexedFrame, duration: Ticks) -> Result<(), FrameListError> {
        if duration.0 < 0 {
            return Err(FrameListError::NegativeDuration);
        }
        if let Some(last) = self.frames.last()
            && frame.start <= last.start
        {
            return Err(FrameListError::NotAfterLast { start: frame.start, last: last.start });
        }
        self.frames.push(frame);
        self.last_duration = duration;
        Ok(())
    }

    /// The frames in presentation order.
    pub fn frames(&self) -> &[IndexedFrame] {
        &self.frames
    }

    /// The last frame's start, where there is one.
    pub fn last_start(&self) -> Option<Tick> {
        self.frames.last().map(|f| f.start)
    }
}

impl FrameIndex for FrameList {
    fn len(&self) -> u64 {
        self.frames.len() as u64
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        let i = usize::try_from(ordinal).ok()?;
        let f = self.frames.get(i)?;
        let end = match self.frames.get(i + 1) {
            Some(next) => next.start,
            None => Tick(f.start.0.saturating_add(self.last_duration.0)),
        };
        Some(FrameRef {
            ordinal,
            span: TickSpan::new(f.start, end)?,
            keyframe: f.keyframe,
        })
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        let n = self.frames.partition_point(|f| f.start <= t);
        (n as u64).checked_sub(1)
    }
}
