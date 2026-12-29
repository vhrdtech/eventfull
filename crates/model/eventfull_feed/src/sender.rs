//! The sending end.

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed_api::{Bad, BlockPartOwned, DEFINITIONS_MAX, DefinePartOwned, FrameOwned, Limits, Part};
use exact_units::Fixed;
use shrink_wrap::prelude::*;
use ww_tape::{ClockNum, Describe, ItemNum, TrackNum};

use crate::carrier::{Broken, Carrier};
use crate::source::{Begin, Source, Supply, SupplyBlock};

/// Cuts what a [Source] supplies into frames within the limits of the other side.
///
/// No frame carries more than the default [frame](Limits::frame), however large a limit the other side names.
///
/// It takes the next thing from the source once the one before is in frames, so it holds at most one block. After an
/// error it stands still until [begin](Self::begin): nothing goes out after something that was left out.
#[derive(Debug)]
pub struct Sender<S> {
    source: S,
    limits: Limits,
    cutting: Option<Cutting>,
    /// Frames given since [Self::begin]
    sent: u64,
    stage: Stage,
    /// What the other side has once it took a frame, by the number of frames up to it
    on_the_way: VecDeque<Reached>,
    room: Room,
    /// The bytes of the definitions since [Self::begin], of a map that was sent again only the last
    defined: usize,
    /// The bytes of the last map between each two clocks
    maps: BTreeMap<(ClockNum, ClockNum), usize>,
    /// The definitions since [Self::begin], the maps between two clocks as one
    definitions: usize,
}

/// Whether the carrier took a frame when asked last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Room {
    Free,
    /// It is full and wakes the task, or it broke: no time helps
    Closed,
}

/// How far a feed is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Not begun, or it failed
    Stopped,
    Sending,
    /// [FrameOwned::Finish] was given
    Finished,
    /// The other side took it: no break matters any more
    Done,
}

/// A definition or a block, in part sent.
#[derive(Debug)]
struct Cutting {
    bytes: Arc<[u8]>,
    at: usize,
    /// None for a definition
    block: Option<SupplyBlock>,
}

/// What a [Supply] is on its way out.
enum Step {
    /// One frame
    Whole(FrameOwned),
    /// As many as it takes
    Cut(Cutting),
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
    /// It was not begun, or failed before. [Sender::begin] starts it.
    Stopped,
}

impl<E> fmt::Display for SendError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Source(_) => "the source of the feed failed",
            Self::Supply(_) => "the source supplied what the other side does not take",
            Self::Broken(_) => "the feed cannot send",
            Self::Stopped => "the sender was not begun, or failed before",
        })
    }
}

impl<E: Error + 'static> Error for SendError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Source(e) => Some(e),
            Self::Supply(e) => Some(e),
            Self::Broken(e) => Some(e),
            Self::Stopped => None,
        }
    }
}

/// The carrier says that more was taken than was sent.
#[derive(Debug)]
struct Miscount {
    taken: u64,
    sent: u64,
}

impl fmt::Display for Miscount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} frames taken of {} sent", self.taken, self.sent)
    }
}

impl Error for Miscount {}

impl<S: Source> Sender<S> {
    /// A sender of `source`, to be started by [begin](Self::begin).
    pub fn new(source: S) -> Self {
        Self {
            source,
            limits: Limits::DEFAULT,
            cutting: None,
            sent: 0,
            stage: Stage::Stopped,
            on_the_way: VecDeque::new(),
            room: Room::Free,
            defined: 0,
            maps: BTreeMap::new(),
            definitions: 0,
        }
    }

    /// The source.
    pub fn source(&self) -> &S {
        &self.source
    }

    /// The frames given to the carrier since [begin](Self::begin).
    pub const fn sent(&self) -> u64 {
        self.sent
    }

    /// Whether the last frame, [FrameOwned::Finish], was given to the carrier.
    pub const fn has_finished(&self) -> bool {
        matches!(self.stage, Stage::Finished | Stage::Done)
    }

    /// The source, to give it more. What it gets after it ended its feed is not sent before the next
    /// [begin](Self::begin).
    pub(crate) fn source_mut(&mut self) -> &mut S {
        &mut self.source
    }

    /// Starts over a new carrier, or goes on over it from the positions of the other side. A block sent in part is void.
    pub fn begin(&mut self, begin: &Begin) -> Result<(), SendError<S::Error>> {
        self.limits = begin.limits;
        self.cutting = None;
        self.sent = 0;
        self.stage = Stage::Stopped;
        self.on_the_way.clear();
        self.room = Room::Free;
        self.defined = 0;
        self.maps.clear();
        self.definitions = 0;
        self.source.begin(begin).map_err(SendError::Source)?;
        self.stage = Stage::Sending;
        Ok(())
    }

    /// When to poll again though no task is woken. None while nothing can be sent then: the carrier is full and wakes the
    /// task itself, the link is broken, or the last frame is given.
    pub fn wake_at(&self) -> Option<Duration> {
        let can_send = self.stage == Stage::Sending && self.room == Room::Free;
        can_send.then(|| self.source.wake_at()).flatten()
    }

    /// Sends into `carrier` until it takes no more or there is no more to send. Ready once every track has ended and the
    /// other side took all of it, the last frame included: only then may the carrier go. A link that breaks before that is
    /// [SendError::Broken], and the next [begin](Self::begin) sends the end again.
    pub fn poll_send(&mut self, cx: &mut Context<'_>, now: Duration, carrier: &mut impl Carrier) -> Poll<Result<(), SendError<S::Error>>> {
        loop {
            let room = carrier.poll_ready(cx);
            self.room = if matches!(room, Poll::Ready(Ok(()))) {
                Room::Free
            } else {
                Room::Closed
            };
            // once the carrier knows the task: what is taken from here on wakes it
            let taken = self.taken(carrier.taken());
            if self.stage == Stage::Done {
                return Poll::Ready(Ok(()));
            }
            match room {
                Poll::Ready(Err(e)) => return Poll::Ready(Err(self.broke(e))),
                _ if taken.is_err() => return Poll::Ready(taken),
                _ if self.stage == Stage::Stopped => return Poll::Ready(Err(SendError::Stopped)),
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Ok(())) => {}
            }
            let Some(frame) = ready!(self.poll_frame(cx, now))? else {
                // the carrier wakes the task when the last frame is taken
                return Poll::Pending;
            };
            if let Err(e) = carrier.send(frame) {
                return Poll::Ready(Err(self.broke(e)));
            }
        }
    }

    /// The next frame; None after the last, which is [FrameOwned::Finish].
    pub fn poll_frame(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<FrameOwned>, SendError<S::Error>>> {
        match self.stage {
            Stage::Stopped => return Poll::Ready(Err(SendError::Stopped)),
            Stage::Finished | Stage::Done => return Poll::Ready(Ok(None)),
            Stage::Sending => {}
        }
        if let Some(cutting) = self.cutting.take() {
            return Poll::Ready(Ok(Some(self.part(cutting))));
        }
        let supply = match ready!(self.source.poll_next(cx, now)) {
            Ok(Some(supply)) => supply,
            Ok(None) => {
                self.stage = Stage::Finished;
                self.sent += 1;
                return Poll::Ready(Ok(Some(FrameOwned::Finish)));
            }
            Err(e) => {
                self.stage = Stage::Stopped;
                return Poll::Ready(Err(SendError::Source(e)));
            }
        };
        match self.supplied(supply) {
            Ok(Step::Whole(frame)) => Poll::Ready(Ok(Some(frame))),
            Ok(Step::Cut(cutting)) => Poll::Ready(Ok(Some(self.part(cutting)))),
            Err(bad) => {
                self.stage = Stage::Stopped;
                Poll::Ready(Err(SendError::Supply(bad)))
            }
        }
    }

    /// The other side took `frames` frames out of the carrier since [begin](Self::begin). A number lower than one
    /// before says nothing. One higher than was sent is a lie: the feed is [broken](SendError::Broken), and the source
    /// hears nothing of it.
    pub fn taken(&mut self, frames: u64) -> Result<(), SendError<S::Error>> {
        if frames > self.sent {
            let miscount = Miscount { taken: frames, sent: self.sent };
            return Err(self.broke(Broken { cause: Some(Box::new(miscount)) }));
        }
        while let Some(reached) = self.on_the_way.pop_front_if(|r| r.frames <= frames) {
            self.source.taken(reached.track, reached.next_item);
        }
        if self.stage == Stage::Finished && frames == self.sent {
            self.stage = Stage::Done;
        }
        Ok(())
    }

    /// The link broke: what was sent in part cannot go on.
    fn broke(&mut self, e: Broken) -> SendError<S::Error> {
        self.stage = Stage::Stopped;
        self.room = Room::Closed;
        SendError::Broken(e)
    }

    /// What `supply` is as frames, all of it within what the other side takes.
    fn supplied(&mut self, supply: Supply) -> Result<Step, Bad> {
        let frame = match supply {
            Supply::Define(bytes) => {
                self.cuts(Part::Definition, bytes.len(), self.limits.definition.get())?;
                self.defines(&bytes)?;
                return Ok(Step::Cut(Cutting { bytes, at: 0, block: None }));
            }
            Supply::Block(block) => {
                self.cuts(Part::Block, block.bytes.len(), self.limits.block.get())?;
                return Ok(Step::Cut(Cutting { bytes: Arc::clone(&block.bytes), at: 0, block: Some(block) }));
            }
            Supply::Gap(gap) => FrameOwned::Gap(gap),
            Supply::Mark(mark) => FrameOwned::Mark(mark),
            Supply::Late(late) => FrameOwned::Late(late),
            Supply::End(end) => FrameOwned::End(end),
        };
        frame.check(&self.limits)?;
        let reached = match &frame {
            FrameOwned::Gap(gap) => Some((gap.track, gap.first_item.checked_add(gap.items).ok_or(Bad::ItemsOverflow(gap.track))?)),
            _ => None,
        };
        self.sent += 1;
        if let Some((track, next_item)) = reached {
            self.reaches(track, next_item);
        }
        Ok(Step::Whole(frame))
    }

    /// Whether `len` bytes of `part` can go: at most `at_most`, and, where they take several frames, at most what the
    /// other side holds unfinished.
    fn cuts(&self, part: Part, len: usize, at_most: u32) -> Result<(), Bad> {
        within(part, len, at_most)?;
        let frame = frame_max(&self.limits);
        if frame == 0 {
            return Err(Bad::TooLarge { part: Part::Frame, len: 1, at_most: 0 });
        }
        if len > size(frame) {
            within(part, len, self.limits.unfinished.get())?;
        }
        Ok(())
    }

    /// Counts the definition `record` against the most of all definitions, their bytes and their number.
    fn defines(&mut self, record: &[u8]) -> Result<(), Bad> {
        let map = match Describe::from_ww_bytes(record) {
            Ok(Describe::Map(map)) => self.maps.insert((map.from, map.to), record.len()),
            // the other side says what is wrong with one that does not read
            _ => None,
        };
        self.defined = self.defined.saturating_sub(map.unwrap_or(0)).saturating_add(record.len());
        within(Part::Definition, self.defined, self.limits.definitions.get())?;
        self.definitions += usize::from(map.is_none());
        if self.definitions > DEFINITIONS_MAX {
            return Err(Bad::TooLarge {
                part: Part::Definition,
                len: wide(self.definitions),
                at_most: wide(DEFINITIONS_MAX),
            });
        }
        Ok(())
    }

    /// The next part of `c`, which holds bytes not sent yet.
    fn part(&mut self, mut c: Cutting) -> FrameOwned {
        let end = c.at.saturating_add(size(frame_max(&self.limits))).min(c.bytes.len());
        // a length within the limits, which are u32
        let wide = |n: usize| Fixed::new(u32::try_from(n).expect("checked against a u32 limit"));
        let (at, len) = (wide(c.at), wide(c.bytes.len()));
        let bytes = c.bytes.get(c.at..end).expect("a range of the bytes").to_vec();
        self.sent += 1;
        c.at = end;
        let whole = end == c.bytes.len();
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
        frame
    }

    /// Once the other side took the last frame given, it has `track` up to `next_item`.
    fn reaches(&mut self, track: TrackNum, next_item: ItemNum) {
        self.on_the_way.push_back(Reached { frames: self.sent, track, next_item });
    }
}

/// `len` of `part`, some and at most `at_most`.
fn within(part: Part, len: usize, at_most: u32) -> Result<(), Bad> {
    let (len, at_most) = (wide(len), u64::from(at_most));
    if len == 0 {
        return Err(Bad::Empty(part));
    }
    if len > at_most {
        return Err(Bad::TooLarge { part, len, at_most });
    }
    Ok(())
}

/// The most bytes in a frame to a side with `limits`: a limit above the default gains nothing, and a frame is taken into
/// memory whole.
pub(crate) fn frame_max(limits: &Limits) -> u32 {
    limits.frame.get().min(Limits::DEFAULT.frame.get())
}

fn wide(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

fn size(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}
