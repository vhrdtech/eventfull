//! The sending end.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed_api::{Bad, BlockPartOwned, DefinePartOwned, FrameOwned, Limits, Part};
use exact_units::Fixed;
use ww_tape::{ItemNum, TrackNum};

use crate::carrier::{Broken, Carrier};
use crate::source::{Begin, Source, Supply, SupplyBlock};

/// Cuts what a [Source] supplies into frames within the limits of the other side.
///
/// It takes the next thing from the source once the one before is in frames, so it holds at most one block.
#[derive(Debug)]
pub struct Sender<S> {
    source: S,
    limits: Limits,
    cutting: Option<Cutting>,
    /// Frames given since [Self::begin]
    sent: u64,
    finish: Finish,
    /// What the other side has once it took a frame, by the number of frames up to it
    on_the_way: VecDeque<Reached>,
    room: Room,
}

/// Whether the carrier took a frame when asked last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Room {
    Free,
    /// The carrier wakes the task, and no time does
    Full,
}

/// Whether [FrameOwned::Finish] was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Finish {
    Ahead,
    Sent,
}

/// A definition or a block, in part sent.
#[derive(Debug)]
struct Cutting {
    bytes: Arc<[u8]>,
    at: usize,
    /// None for a definition
    block: Option<SupplyBlock>,
}

#[derive(Debug, Clone, Copy)]
struct Reached {
    frames: u64,
    track: TrackNum,
    next_item: ItemNum,
}

/// Why a sender cannot go on.
#[derive(Debug)]
pub enum SendError<E> {
    /// The source failed.
    Source(E),
    /// The source supplied something that the other side does not take.
    Supply(Bad),
    /// The link broke. The feed goes on over a new one.
    Broken(Broken),
}

impl<E> fmt::Display for SendError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Source(_) => "the source of the feed failed",
            Self::Supply(_) => "the source supplied what the other side does not take",
            Self::Broken(_) => "the feed cannot send",
        })
    }
}

impl<E: Error + 'static> Error for SendError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Source(e) => Some(e),
            Self::Supply(e) => Some(e),
            Self::Broken(e) => Some(e),
        }
    }
}

impl<S: Source> Sender<S> {
    /// A sender of `source`, to be started by [begin](Self::begin).
    pub fn new(source: S) -> Self {
        Self {
            source,
            limits: Limits::DEFAULT,
            cutting: None,
            sent: 0,
            finish: Finish::Ahead,
            on_the_way: VecDeque::new(),
            room: Room::Free,
        }
    }

    /// The source.
    pub fn source(&self) -> &S {
        &self.source
    }

    /// Starts over a new carrier, or goes on over it from the positions of the other side. A block sent in part is void.
    pub fn begin(&mut self, begin: &Begin) -> Result<(), SendError<S::Error>> {
        self.limits = begin.limits;
        self.cutting = None;
        self.sent = 0;
        self.finish = Finish::Ahead;
        self.on_the_way.clear();
        self.room = Room::Free;
        self.source.begin(begin).map_err(SendError::Source)
    }

    /// When to poll again though no task is woken. None while the carrier is full, which wakes the task itself.
    pub fn wake_at(&self) -> Option<Duration> {
        (self.room == Room::Free).then(|| self.source.wake_at()).flatten()
    }

    /// Sends into `carrier` until it takes no more or there is no more to send. Ready once every track has ended and is
    /// on its way.
    pub fn poll_send(&mut self, cx: &mut Context<'_>, now: Duration, carrier: &mut impl Carrier) -> Poll<Result<(), SendError<S::Error>>> {
        loop {
            self.taken(carrier.taken());
            let room = carrier.poll_ready(cx);
            self.room = if room.is_pending() { Room::Full } else { Room::Free };
            ready!(room).map_err(SendError::Broken)?;
            let Some(frame) = ready!(self.poll_frame(cx, now))? else {
                return Poll::Ready(Ok(()));
            };
            carrier.send(frame).map_err(SendError::Broken)?;
        }
    }

    /// The next frame; None after the last, which is [FrameOwned::Finish].
    pub fn poll_frame(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<FrameOwned>, SendError<S::Error>>> {
        if self.finish == Finish::Sent {
            return Poll::Ready(Ok(None));
        }
        if self.cutting.is_none() {
            let Some(supply) = ready!(self.source.poll_next(cx, now)).map_err(SendError::Source)? else {
                self.finish = Finish::Sent;
                self.sent += 1;
                return Poll::Ready(Ok(Some(FrameOwned::Finish)));
            };
            if let Some(frame) = self.supplied(supply).map_err(SendError::Supply)? {
                return Poll::Ready(Ok(Some(frame)));
            }
        }
        Poll::Ready(Ok(self.part()))
    }

    /// The other side took `frames` frames out of the carrier since [begin](Self::begin).
    pub fn taken(&mut self, frames: u64) {
        while let Some(reached) = self.on_the_way.pop_front_if(|r| r.frames <= frames) {
            self.source.taken(reached.track, reached.next_item);
        }
    }

    /// What `supply` is as a frame; None for what is cut into parts.
    fn supplied(&mut self, supply: Supply) -> Result<Option<FrameOwned>, Bad> {
        let frame = match supply {
            Supply::Define(bytes) => {
                within(Part::Definition, bytes.len(), self.limits.definition.get())?;
                self.cutting = Some(Cutting { bytes, at: 0, block: None });
                return Ok(None);
            }
            Supply::Block(block) => {
                within(Part::Block, block.bytes.len(), self.limits.block.get())?;
                self.cutting = Some(Cutting { bytes: Arc::clone(&block.bytes), at: 0, block: Some(block) });
                return Ok(None);
            }
            Supply::Gap(gap) => {
                let next_item = gap.first_item.checked_add(gap.items).ok_or(Bad::ItemsOverflow(gap.track))?;
                self.sent += 1;
                self.reaches(gap.track, next_item);
                return Ok(Some(FrameOwned::Gap(gap)));
            }
            Supply::Mark(mark) => FrameOwned::Mark(mark),
            Supply::Late(late) => FrameOwned::Late(late),
            Supply::End(end) => FrameOwned::End(end),
        };
        self.sent += 1;
        Ok(Some(frame))
    }

    /// The next part of what is cut.
    fn part(&mut self) -> Option<FrameOwned> {
        let mut c = self.cutting.take()?;
        let frame_max = usize::try_from(self.limits.frame.get()).unwrap_or(usize::MAX).max(1);
        let range: Range<usize> = c.at..c.at.saturating_add(frame_max).min(c.bytes.len());
        // a length within the limits, which are u32
        let wide = |n: usize| Fixed::new(u32::try_from(n).expect("checked against a u32 limit"));
        let (at, len) = (wide(c.at), wide(c.bytes.len()));
        let bytes = c.bytes.get(range.clone()).expect("a range of the bytes").to_vec();
        self.sent += 1;
        c.at = range.end;
        let whole = c.at == c.bytes.len();
        let frame = match &c.block {
            None => FrameOwned::Define(DefinePartOwned { at, len, bytes }),
            Some(b) => {
                let (track, first_item, next_item) = (b.track, b.first_item, b.next_item);
                if whole {
                    self.reaches(track, next_item);
                }
                FrameOwned::Block(BlockPartOwned { track, first_item, at, len, bytes })
            }
        };
        if !whole {
            self.cutting = Some(c);
        }
        Some(frame)
    }

    /// Once the other side took the last frame given, it has `track` up to `next_item`.
    fn reaches(&mut self, track: TrackNum, next_item: ItemNum) {
        self.on_the_way.push_back(Reached { frames: self.sent, track, next_item });
    }
}

/// `len` bytes of `part`, some and at most `at_most`.
fn within(part: Part, len: usize, at_most: u32) -> Result<(), Bad> {
    let (len, at_most) = (u64::try_from(len).unwrap_or(u64::MAX), u64::from(at_most));
    if len == 0 {
        return Err(Bad::Empty(part));
    }
    if len > at_most {
        return Err(Bad::TooLarge { part, len, at_most });
    }
    Ok(())
}
