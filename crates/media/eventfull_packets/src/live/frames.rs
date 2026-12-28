//! [LiveFrames]: the frame index of a stream kept in memory, which grows at its end and lets go of its first frames.

use std::collections::VecDeque;
use std::sync::{PoisonError, RwLock, RwLockReadGuard};
use std::task::Poll;

use eventfull_picture::{FrameIndex, FrameRef, KeyRef};
use eventfull_time::{Tick, TickSpan, Ticks};

use crate::place::Placed;

/// The frames of a stream kept in memory, all of them held: 10 minutes at 50 a second are 30 000.
///
/// A frame keeps its ordinal for as long as it is held. The first one held is always a keyframe, so a decode may start there;
/// [FrameIndex::first] gives its ordinal, which rises as the oldest go.
#[derive(Debug, Default)]
pub struct LiveFrames {
    held: RwLock<Held>,
}

#[derive(Debug, Default)]
struct Held {
    /// The ordinal of the first frame held.
    first: u64,
    /// The number of the first key held.
    first_key: u64,
    frames: VecDeque<Frame>,
    /// The ordinals of the keyframes held.
    keys: VecDeque<u64>,
    last_duration: Ticks,
}

#[derive(Debug, Clone, Copy)]
struct Frame {
    start: Tick,
    keyframe: bool,
}

impl Held {
    fn len(&self) -> u64 {
        self.first + self.frames.len() as u64
    }

    fn at(&self, ordinal: u64) -> Option<&Frame> {
        self.frames.get(usize::try_from(ordinal.checked_sub(self.first)?).ok()?)
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        let f = self.at(ordinal)?;
        let end = match self.at(ordinal + 1) {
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
        let n = self.frames.partition_point(|f| f.start <= t).checked_sub(1)?;
        Some(self.first + n as u64)
    }

    fn key(&self, index: u64) -> Option<KeyRef> {
        let ordinal = *self.keys.get(usize::try_from(index.checked_sub(self.first_key)?).ok()?)?;
        Some(KeyRef { index, ordinal, start: self.at(ordinal)?.start })
    }
}

impl LiveFrames {
    fn held(&self) -> RwLockReadGuard<'_, Held> {
        self.held.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds `placed`, in presentation order, and lets go of the frames before `from`, a keyframe's start.
    pub(crate) fn go_on(&self, placed: &[Placed], from: Option<Tick>) {
        let mut h = self.held.write().unwrap_or_else(PoisonError::into_inner);
        for p in placed {
            if p.keyframe {
                let ordinal = h.len();
                h.keys.push_back(ordinal);
            }
            h.frames.push_back(Frame { start: Tick(p.start), keyframe: p.keyframe });
            h.last_duration = p.duration;
        }
        let gone = from.map_or(h.frames.len(), |from| h.frames.partition_point(|f| f.start < from));
        h.frames.drain(..gone);
        h.first += gone as u64;
        let first = h.first;
        let keys = h.keys.partition_point(|k| *k < first);
        h.keys.drain(..keys);
        h.first_key += keys as u64;
    }

    /// From the first frame held to the last one's end; None while it holds none.
    pub fn span(&self) -> Option<TickSpan> {
        let h = self.held();
        let last = h.frame(h.len().checked_sub(1)?)?;
        TickSpan::new(h.frames.front()?.start, last.span.end())
    }
}

impl FrameIndex for LiveFrames {
    fn len(&self) -> u64 {
        self.held().len()
    }

    fn first(&self) -> u64 {
        self.held().first
    }

    fn is_empty(&self) -> bool {
        self.held().frames.is_empty()
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.held().frame(ordinal)
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.held().ordinal_at(t)
    }

    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        let h = self.held();
        Poll::Ready(Some(h.first_key + h.keys.len() as u64))
    }

    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        Poll::Ready(self.held().key(index))
    }

    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        let h = self.held();
        Poll::Ready(h.ordinal_at(t).and_then(|o| {
            let n = h.keys.partition_point(|k| *k <= o).checked_sub(1)?;
            h.key(h.first_key + n as u64)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(starts: impl Iterator<Item = i64>) -> Vec<Placed> {
        starts
            .map(|start| Placed {
                start,
                keyframe: start % 40 == 0,
                duration: Ticks(10),
                ordinal: 0,
            })
            .collect()
    }

    #[test]
    fn frames_keep_their_ordinals_as_the_first_ones_go() {
        let f = LiveFrames::default();
        f.go_on(&placed((0..120).step_by(10)), Some(Tick(0)));
        assert_eq!((f.first(), f.len(), f.frame(5).map(|f| f.span.start())), (0, 12, Some(Tick(50))));
        f.go_on(&placed((120..160).step_by(10)), Some(Tick(80)));
        assert_eq!((f.first(), f.len()), (8, 16));
        assert_eq!(f.frame(7), None, "dropped");
        assert_eq!(f.frame(8).map(|f| (f.span.start(), f.keyframe)), Some((Tick(80), true)));
        assert_eq!((f.ordinal_at(Tick(79)), f.ordinal_at(Tick(95))), (None, Some(9)));
        assert_eq!(f.poll_key(1), Poll::Ready(None));
        assert_eq!(f.poll_key_at(Tick(130)), Poll::Ready(Some(KeyRef { index: 3, ordinal: 12, start: Tick(120) })));
        assert_eq!(f.span(), TickSpan::new(Tick(80), Tick(160)));
    }
}
