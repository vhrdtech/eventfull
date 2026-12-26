//! The frames on a bus by owner, for its load over time.

use eventfull_core::TrackId;
use eventfull_follow::EventsInput;
use eventfull_store::{ChainReader, PieceSources};
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::Resolve;
use ww_tape::{Ends, TrackKindOwned};

use crate::Error;
use crate::take::{Place, Seconds, Step, each, next};
use crate::words::{Names, Open, Words, WordsAt};

/// Frames one read takes at most.
pub const FRAMES_MAX: usize = 1_000_000;

/// Owners of frames at most: more than the 2048 ids of a CAN bus with short ones.
pub const OWNERS_MAX: usize = 4096;

/// Where the items of a track keep what a frame is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusSource {
    /// The events track, a span per frame.
    pub track: TrackId,
    /// Whose the frame is: an address or a message id.
    pub owner: Words,
}

/// A frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Its start and its end, in seconds from [Bus::origin].
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub span: [f64; 2],
    /// Its owner, by place in [Bus::owners].
    pub owner: usize,
    /// The number of its item in the track.
    pub ordinal: u64,
}

/// The frames on a bus.
#[derive(Debug, Clone, PartialEq)]
pub struct Bus {
    /// The tick the times count from: the span's start, else the first frame's.
    pub origin: Tick,
    /// The time watched, in seconds from [Self::origin]: the span asked for, else from the first frame to the end of the
    /// last. Where frames were left out it ends with the last one read.
    // spirit-level: allow(C0033) a chart takes its times as plain seconds
    pub span: [f64; 2],
    /// The owners as they come.
    pub owners: Vec<String>,
    /// The frames in the order of their start.
    pub frames: Vec<Frame>,
    /// Items of the span past [FRAMES_MAX], not read.
    pub left: u64,
    /// Items left out because they did not decode or name no owner.
    pub unread: u64,
}

/// The frames on a bus read a step at a time: a view stops between two steps, and goes on as the run grows.
pub struct BusRead {
    track: TrackId,
    span: Option<TickSpan>,
    owner: WordsAt,
    place: Place,
    owners: Names,
    frames: Vec<Frame>,
    unread: u64,
    /// The origin and the seconds from it: the span's start, else 0 until the first frame
    clock: (i64, Seconds),
    /// The latest end of an item and the last start read; None before the first
    reached: Option<[i64; 2]>,
}

impl BusRead {
    /// A read of the frames [read_bus] takes, which has read nothing yet.
    ///
    /// # Errors
    ///
    /// For a track that is no events track or without a time, or whose items are instants or lack the owner's field.
    pub fn new<P: PieceSources>(
        reader: &ChainReader<P>,
        source: &BusSource,
        span: Option<TickSpan>,
        resolve: Resolve<'_, '_>,
    ) -> Result<Self, Error> {
        let input = EventsInput::of(reader, source.track).map_err(|e| Error::Input(source.track, e))?;
        if matches!(&input.def.kind, TrackKindOwned::Events(def) if def.ends == Ends::Instants) {
            return Err(Error::NoLength);
        }
        let origin = span.map_or(0, |s| s.start().0);
        Ok(Self {
            track: source.track,
            span,
            owner: WordsAt::of(&source.owner, &Open { reader, def: &input.def, resolve })?,
            place: Place::default(),
            owners: Names::new(OWNERS_MAX),
            frames: Vec::new(),
            unread: 0,
            clock: (origin, Seconds::from(&input.clock, source.track, origin)?),
            reached: None,
        })
    }

    /// Reads the next `items` items that `reader`, a new one of the same run, has sealed.
    ///
    /// # Errors
    ///
    /// For more than [OWNERS_MAX] owners, or the store's.
    pub fn step<P: PieceSources + Sync>(&mut self, reader: &ChainReader<P>, items: usize) -> Result<Step, Error> {
        let input = EventsInput::of(reader, self.track).map_err(|e| Error::Input(self.track, e))?;
        let taken = next(reader, &input, (self.span, FRAMES_MAX), (&mut self.place, items))?;
        each(reader, &input, &taken, |item| {
            if self.reached.is_none() && self.span.is_none() {
                self.clock = (item.start, Seconds::from(&input.clock, self.track, item.start)?);
            }
            let end = self.reached.map_or(item.end, |[end, _]| end.max(item.end));
            self.reached = Some([end, item.start]);
            let Some(owner) = self.owner.read(&item.payload) else {
                self.unread += 1;
                return Ok(());
            };
            let (_, seconds) = self.clock;
            self.frames.push(Frame {
                span: [seconds.at(item.start, 0.0), seconds.at(item.end, 0.0)],
                owner: self.owners.place(owner)?,
                ordinal: item.ordinal,
            });
            Ok(())
        })?;
        Ok(taken.step())
    }

    /// The frames read so far. A span asked for is watched to its end only once nothing is ahead.
    pub fn bus(&self) -> Bus {
        let (origin, seconds) = self.clock;
        let end = match (self.span, self.reached) {
            (Some(span), _) if self.place.left == 0 => span.end().0,
            // frames after the last one read may start right after it
            (_, Some([_, start])) if self.place.left > 0 => start,
            (_, Some([end, _])) => end.max(origin),
            (_, None) => origin,
        };
        Bus {
            origin: Tick(origin),
            span: [0.0, seconds.at(end, 0.0)],
            owners: self.owners.list().to_vec(),
            frames: self.frames.clone(),
            left: self.place.left,
            unread: self.unread,
        }
    }
}

/// The frames of `source` that start in `span`, or all, the first [FRAMES_MAX] of them.
///
/// # Errors
///
/// For a track that is no events track, whose items are instants or lack the owner's field, more than [OWNERS_MAX]
/// owners, or the store's.
pub fn read_bus<P: PieceSources + Sync>(
    reader: &ChainReader<P>,
    source: &BusSource,
    span: Option<TickSpan>,
    resolve: Resolve<'_, '_>,
) -> Result<Bus, Error> {
    let mut read = BusRead::new(reader, source, span, resolve)?;
    read.step(reader, FRAMES_MAX)?;
    Ok(read.bus())
}
