//! The frames on a bus by owner, for its load over time.

use eventfull_core::TrackId;
use eventfull_follow::EventsInput;
use eventfull_store::JoinedRun;
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::Resolve;
use ww_tape::{Ends, TrackKindOwned};

use crate::Error;
use crate::take::{ItemAt, Place, Seconds, Step};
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
    /// Its item.
    pub item: ItemAt,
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
    /// Items left out because they did not decode or name no owner, or late ones that do not read, are still on their way or are too many to sort.
    pub unread: u64,
}

/// A frame read.
struct Row {
    ticks: [i64; 2],
    owner: usize,
    item: ItemAt,
}

/// The frames on a bus read a step at a time: a view stops between two steps, and goes on as the run grows.
pub struct BusRead {
    track: TrackId,
    span: Option<TickSpan>,
    owner: WordsAt,
    place: Place,
    owners: Names,
    rows: Vec<Row>,
    unread: u64,
    seconds: Seconds,
    /// The first start of an item read; None before the first
    first: Option<i64>,
    /// The latest end of an item and the last start read; None before the first
    reached: Option<[i64; 2]>,
}

impl BusRead {
    /// A read of the frames [read_bus] takes, which has read nothing yet.
    ///
    /// # Errors
    ///
    /// For a track that is no events track or without a time, or whose items are instants or lack the owner's field.
    pub fn new(run: &JoinedRun, source: &BusSource, span: Option<TickSpan>, resolve: Resolve<'_, '_>) -> Result<Self, Error> {
        let reader = run.run().chain_of(source.track);
        let input = EventsInput::of(reader, source.track).map_err(|e| Error::Input(source.track, e))?;
        if matches!(&input.def.kind, TrackKindOwned::Events(def) if def.ends == Ends::Instants) {
            return Err(Error::NoLength);
        }
        Ok(Self {
            track: source.track,
            span,
            owner: WordsAt::of(&source.owner, &Open { reader, def: &input.def, resolve })?,
            place: Place::new(run, source.track),
            owners: Names::new(OWNERS_MAX),
            rows: Vec::new(),
            unread: 0,
            seconds: Seconds::from(&input.clock, source.track, 0)?,
            first: None,
            reached: None,
        })
    }

    /// Reads the next `items` items that `run`, the same run opened anew, has sealed, the late ones after its own.
    ///
    /// # Errors
    ///
    /// For more than [OWNERS_MAX] owners, or the store's.
    pub fn step(&mut self, run: &JoinedRun, items: usize) -> Result<Step, Error> {
        let input = EventsInput::of(run.run().chain_of(self.track), self.track).map_err(|e| Error::Input(self.track, e))?;
        let Self { first, reached, owner, owners, rows, unread, .. } = self;
        let step = self.place.step((run, &input), (self.span, FRAMES_MAX), items, |at, item| {
            *first = Some(first.map_or(item.start, |first| first.min(item.start)));
            *reached = Some(reached.map_or([item.end, item.start], |[end, start]| [end.max(item.end), start.max(item.start)]));
            match owner.read(&item.payload) {
                Some(owner) => rows.push(Row {
                    ticks: [item.start, item.end],
                    owner: owners.place(owner)?,
                    item: at,
                }),
                None => *unread += 1,
            }
            Ok(())
        })?;
        let sort = |place: &Place, rows: &mut Vec<Row>| rows.sort_by_key(|row| place.order(row.ticks[0], row.item));
        self.place.settle(&mut self.rows, FRAMES_MAX, sort, |row| (row.ticks[0], row.item));
        Ok(step)
    }

    /// The frames read so far. A span asked for is watched to its end only once nothing is ahead.
    pub fn bus(&self) -> Bus {
        let origin = self.span.map(|s| s.start().0).or(self.first).unwrap_or(0);
        let seconds = self.seconds.since(origin);
        let left = self.place.left();
        let end = match (self.span, self.reached) {
            (Some(span), _) if left == 0 => span.end().0,
            // frames after the last one read may start right after it
            (_, Some([_, start])) if left > 0 => start,
            (_, Some([end, _])) => end.max(origin),
            (_, None) => origin,
        };
        Bus {
            origin: Tick(origin),
            span: [0.0, seconds.at(end, 0.0)],
            owners: self.owners.list().to_vec(),
            frames: self
                .rows
                .iter()
                .map(|row| Frame {
                    span: row.ticks.map(|tick| seconds.at(tick, 0.0)),
                    owner: row.owner,
                    item: row.item,
                })
                .collect(),
            left,
            unread: self.unread + self.place.unread(),
        }
    }
}

/// The frames of `source` that start in `span`, or all, the first [FRAMES_MAX] of them.
///
/// # Errors
///
/// For a track that is no events track, whose items are instants or lack the owner's field, more than [OWNERS_MAX]
/// owners, or the store's.
pub fn read_bus(run: &JoinedRun, source: &BusSource, span: Option<TickSpan>, resolve: Resolve<'_, '_>) -> Result<Bus, Error> {
    let mut read = BusRead::new(run, source, span, resolve)?;
    while read.step(run, FRAMES_MAX)?.goes_on() {}
    Ok(read.bus())
}
