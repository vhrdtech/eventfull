//! Writes the items of an author into a feed.

mod bank;
mod error;
mod halves;
mod lane;
mod written;

use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed_api::{Gap, HowOwned, Late, Limits, OUTPUT_WINDOW};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use crate::carrier::Carrier;
use crate::levels::LevelsBatch;
use crate::sender::Sender;
use crate::source::Begin;
use crate::values::FeedSample;
use crate::write::{EventRef, WriteItems};

pub use error::{Misuse, WriteError};
pub use halves::{CarrierHalf, halves};
use written::{Direction, Written};

/// Writes items into a feed over a carrier, and keeps them until the other side took them.
///
/// - Items go out when the feed is polled: [poll_room](WriteItems::poll_room) sends what was written before it. What is
///   written while the carrier is full goes together in larger blocks.
/// - It has no room while it keeps more than a limit, 1 MiB unless [told otherwise](Self::with_waiting_max).
/// - After the last item [poll_finish](Self::poll_finish) says that the feed is over.
/// - After [WriteError::Broken] the feed goes on over a new link with [resume](Self::resume).
/// - An item it refuses is not written, and nothing before it is lost.
#[derive(Debug)]
pub struct FeedWriter<C> {
    carrier: C,
    sender: Sender<Written>,
}

impl<C: Carrier> FeedWriter<C> {
    /// Writes what an author makes into `carrier`, whose other side takes at most `limits`.
    ///
    /// A definition with a text that misleads who reads it is refused, as the other side would end the feed for it.
    pub fn new(carrier: C, limits: &Limits) -> Self {
        Self::begin(carrier, limits, Direction::Output)
    }

    /// Writes the inputs of a module into `carrier`, whose other side takes at most `limits`.
    ///
    /// They may come from any recording: their texts go as they are, and the attach says how many tracks there are.
    pub fn inputs(carrier: C, limits: &Limits) -> Self {
        Self::begin(carrier, limits, Direction::Inputs)
    }

    fn begin(carrier: C, limits: &Limits, direction: Direction) -> Self {
        let waiting_max = Bytes::new(u64::from(OUTPUT_WINDOW.get()));
        let mut sender = Sender::new(Written::new(waiting_max, direction));
        let begin = Begin {
            go_on: Vec::new(),
            limits: *limits,
            delay_max: Duration::ZERO,
            wanted: Vec::new(),
        };
        sender.begin(&begin).expect("no position is asked for and nothing is written yet");
        Self { carrier, sender }
    }

    /// The same with `waiting_max` as the most it keeps before it has no room. One item may take it past that.
    #[must_use]
    pub fn with_waiting_max(mut self, waiting_max: Bytes<u64>) -> Self {
        self.sender.source_mut().waiting_max = waiting_max;
        self
    }

    /// The carrier, for the direction the other way.
    pub fn carrier_mut(&mut self) -> &mut C {
        &mut self.carrier
    }

    /// The frames given to the carrier. With [taken](Self::taken) it says how many are on the way.
    pub const fn sent(&self) -> u64 {
        self.sender.sent()
    }

    /// The frames that the other side took out of the carrier.
    pub fn taken(&self) -> u64 {
        self.carrier.taken()
    }

    /// Whether the last frame was given to the carrier: [poll_finish](Self::poll_finish) waits only for it to be taken.
    pub const fn has_finished(&self) -> bool {
        self.sender.has_finished()
    }

    /// Goes on over `carrier` from the positions the other side gave. A track not named starts at its first item, which
    /// only goes while that is still kept.
    pub fn resume(&mut self, carrier: C, begin: &Begin) -> Result<(), WriteError> {
        self.carrier = carrier;
        Ok(self.sender.begin(begin)?)
    }

    /// Says that nothing follows, once every track has ended. Ready when the other side took all of it: a link that
    /// breaks before that is [WriteError::Broken], and after [resume](Self::resume) this is polled again.
    pub fn poll_finish(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), WriteError>> {
        self.sender.source_mut().finish()?;
        self.poll_send(cx)
    }

    fn poll_send(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), WriteError>> {
        // no item waits for a time, so none is needed
        self.sender.poll_send(cx, Duration::ZERO, &mut self.carrier).map_err(WriteError::from)
    }
}

impl<C: Carrier> WriteItems for FeedWriter<C> {
    type Error = WriteError;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), WriteError>> {
        if let Poll::Ready(Err(e)) = self.poll_send(cx) {
            return Poll::Ready(Err(e));
        }
        // without room something is on the way, and the carrier wakes the task once it is taken
        if self.sender.source().has_room() {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), WriteError> {
        self.sender.source_mut().define(definition)
    }

    /// Nothing changes: the run that is written here goes on.
    fn restart(&mut self, _: TrackNum) -> Result<(), WriteError> {
        Ok(())
    }

    /// Inputs keep the numbers of their run; an output counts its own items.
    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, WriteError> {
        self.sender.source_mut().begin_track(track, first_item)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), WriteError> {
        self.sender.source_mut().push(track, item)
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), WriteError> {
        self.sender.source_mut().start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), WriteError> {
        self.sender.source_mut().push_flagged(track, values, flags)
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), WriteError> {
        self.sender.source_mut().push_levels(batch)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), WriteError> {
        self.sender.source_mut().gap(gap)
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), WriteError> {
        self.sender.source_mut().write(track, |lane| {
            lane.mark(until);
            Ok(())
        })
    }

    fn late(&mut self, late: Late) -> Result<(), WriteError> {
        self.sender.source_mut().write(late.track, |lane| {
            lane.late(late.items);
            Ok(())
        })
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), WriteError> {
        self.sender.source_mut().end(track, how)
    }
}
