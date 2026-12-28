//! A video's frame index: a frame's place, presentation span and keyframe flag; a fixed-rate index and a list of scanned frames.

use alloc::vec::Vec;
use core::task::Poll;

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

/// A key of a frame index: a frame a group of frames starts at, placed from memory.
///
/// Key 0 is frame 0; the keys after it are keyframes whose place the index holds without reading. A picture lane
/// zoomed out to a group or more a tile lays its tiles at keys, so it needs no frame between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyRef {
    /// Its place among the keys, from 0.
    pub index: u64,
    /// Its frame's ordinal.
    pub ordinal: u64,
    /// Its frame's start on the source's clock.
    pub start: Tick,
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

    /// Key `index`: frame `index · keyframe_every`, every frame where keyframes are not spaced.
    pub fn key(&self, index: u64) -> Option<KeyRef> {
        let f = self.frame(index.checked_mul(self.key_every())?)?;
        Some(KeyRef { index, ordinal: f.ordinal, start: f.span.start() })
    }

    /// The last key starting at or before `t`; none before frame 0.
    pub fn key_at(&self, t: Tick) -> Option<KeyRef> {
        self.key(self.ordinal_at(t)? / self.key_every())
    }

    /// Frames from one key to the next.
    fn key_every(&self) -> u64 {
        self.keyframe_every.max(1)
    }
}

/// A video's frame index: [FixedRate] for a constant rate, a [FrameList] for a variable one.
///
/// The `poll_` calls answer from memory alone, for a thread that must not wait, a UI's: an index that reads its frames
/// from a file answers [Poll::Pending] for a frame it does not hold, reads it on a thread of its own and tells its
/// owner when it has. An index held in memory answers every call at once; their defaults call the blocking ones.
pub trait FrameIndex: Send + Sync {
    /// Past the last frame's ordinal: the frames indexed, where [Self::first] is 0. It may grow while a file is still being
    /// written.
    fn len(&self) -> u64;
    /// The ordinal of the first frame indexed: 0 but for an index that lets go of its oldest frames, as one of a stream
    /// kept for its last minutes does. A frame's ordinal never changes.
    fn first(&self) -> u64 {
        0
    }
    /// Whether no frame is indexed.
    fn is_empty(&self) -> bool {
        self.len() <= self.first()
    }
    /// Frame `ordinal`; none past the index, or before [Self::first].
    fn frame(&self, ordinal: u64) -> Option<FrameRef>;
    /// The last frame starting at or before `t`; none before the first frame.
    fn ordinal_at(&self, t: Tick) -> Option<u64>;

    /// [Self::frame] from memory: pending while the index reads it.
    fn poll_frame(&self, ordinal: u64) -> Poll<Option<FrameRef>> {
        Poll::Ready(self.frame(ordinal))
    }

    /// [Self::ordinal_at] from memory: pending while the index reads the frames about `t`.
    fn poll_ordinal_at(&self, t: Tick) -> Poll<Option<u64>> {
        Poll::Ready(self.ordinal_at(t))
    }

    /// Keys indexed ([KeyRef]): by default every frame is one, as in an index without groups. Pending while the index reads
    /// keys, none where it failed to.
    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        Poll::Ready(Some(self.len()))
    }

    /// Key `index`; none past the keys. Pending while the index reads a key before it, or frame 0 for key 0: an index of a
    /// long recording numbers its keys from the first on, and gives its frames meanwhile.
    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        self.poll_frame(index).map(|f| f.map(|f| KeyRef { index, ordinal: index, start: f.span.start() }))
    }

    /// The last key starting at or before `t`; none before the first frame. Pending while the index reads a key up to `t`.
    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        match self.poll_ordinal_at(t) {
            Poll::Ready(Some(o)) => self.poll_key(o),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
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

    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        Poll::Ready(Some(self.len.div_ceil(self.key_every())))
    }

    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        Poll::Ready(self.key(index))
    }

    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        Poll::Ready(self.key_at(t))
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
    /// The ordinals of the keys: frame 0 and every keyframe after it
    keys: Vec<u64>,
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
        if self.frames.is_empty() || frame.keyframe {
            self.keys.push(self.frames.len() as u64);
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

    /// Key `index`: frame 0 or a keyframe after it.
    pub fn key(&self, index: u64) -> Option<KeyRef> {
        let ordinal = *self.keys.get(usize::try_from(index).ok()?)?;
        let f = self.frames.get(usize::try_from(ordinal).ok()?)?;
        Some(KeyRef { index, ordinal, start: f.start })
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

    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        Poll::Ready(Some(self.keys.len() as u64))
    }

    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        Poll::Ready(self.key(index))
    }

    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        Poll::Ready(
            self.ordinal_at(t)
                .and_then(|o| self.key((self.keys.partition_point(|k| *k <= o) as u64).checked_sub(1)?)),
        )
    }
}
