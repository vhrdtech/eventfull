//! What a job writes with: a sink that asks the app for room.

use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll};

use eventfull_core::ItemRef;
use eventfull_feed::{EventItems, EventRef, FeedSample, LevelsBatch, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late};
use eventfull_look::{FLAG_ERROR, FLAG_WARNING};
use eventfull_store::StoreError;
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use crate::sink::{FeedEnd, SinkError, StoreSink};

use super::judging::Judging;

/// Says whether there is room for so many bytes more.
pub(super) type MayWrite = dyn Fn(Bytes<u64>) -> bool + Send + Sync;

/// What an item takes beside its payload: its times, its flags and its place.
const ITEM_BYTES: u64 = 32;

/// What a definition, a gap or the beginning of a stretch takes, about.
const RECORD_BYTES: u64 = 256;

/// Writes the output of a job into a run of a store ([StoreRuns](crate::StoreRuns)).
///
/// It asks the app before each write whether there is room. After a no it takes nothing more, and its run ends as cut
/// short with what was written.
pub struct StoreOutput {
    sink: StoreSink,
    room: Option<Arc<MayWrite>>,
    /// The write for which there was no room
    refused: Option<Bytes<u64>>,
    /// The job as a judge of its inputs, which looks at what is written
    judging: Option<Arc<Judging>>,
}

/// Why an output cannot go on.
#[derive(Debug)]
pub enum OutputError {
    /// The run refused it.
    Sink(SinkError),
    /// The app has no room for it.
    NoRoom {
        /// What the write would have taken.
        bytes: Bytes<u64>,
    },
    /// The data around an item that the job marked as an error could not be kept.
    Keep(StoreError),
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sink(_) => f.write_str("the run does not take what comes out"),
            Self::Keep(_) => f.write_str("the data around an error cannot be kept"),
            Self::NoRoom { bytes } => write!(f, "there is no room for {} bytes more", bytes.get()),
        }
    }
}

impl Error for OutputError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Sink(e) => Some(e),
            Self::Keep(e) => Some(e),
            Self::NoRoom { .. } => None,
        }
    }
}

impl From<SinkError> for OutputError {
    fn from(e: SinkError) -> Self {
        Self::Sink(e)
    }
}

/// The bytes of `count` values of `size` bytes.
fn bytes_of(count: usize, size: usize) -> u64 {
    u64::try_from(count.saturating_mul(size)).unwrap_or(u64::MAX)
}

impl StoreOutput {
    pub(super) fn new(sink: StoreSink, room: Option<Arc<MayWrite>>) -> Self {
        Self { sink, room, refused: None, judging: None }
    }

    /// The same, looked at by `judging`.
    pub(super) fn judged_by(self, judging: Option<Arc<Judging>>) -> Self {
        Self { judging, ..self }
    }

    /// The sink into the run.
    pub fn sink(&self) -> &StoreSink {
        &self.sink
    }

    /// Closes the run. One that had no room for a write is cut short, whatever `end` says.
    pub(super) fn close(self, end: FeedEnd<'_>) -> Result<(), SinkError> {
        let no_room = self.refused.map(|bytes| OutputError::NoRoom { bytes }.to_string());
        let end = no_room.as_deref().map_or(end, |why| FeedEnd::Stopped { why });
        self.sink.close(end).map(drop)
    }

    /// The sink, unless there was no room before: a track must not go on or end as if nothing were missing.
    fn going(&mut self) -> Result<&mut StoreSink, OutputError> {
        match self.refused {
            Some(bytes) => Err(OutputError::NoRoom { bytes }),
            None => Ok(&mut self.sink),
        }
    }

    /// The sink, once the app has room for `bytes` more.
    fn ask(&mut self, bytes: u64) -> Result<&mut StoreSink, OutputError> {
        let bytes = Bytes::new(bytes);
        if self.refused.is_none() && self.room.as_ref().is_some_and(|may_write| !may_write(bytes)) {
            self.refused = Some(bytes);
        }
        self.going()
    }

    /// Gives the judge those of the items `items` just written to `track` that are marked, by start, end and flags. The first of
    /// them is item `first` of the run.
    fn look(&self, track: TrackNum, first: Option<u64>, items: impl Iterator<Item = (Tick, Tick, u32)>) -> Result<(), OutputError> {
        let (Some(judging), Some(first), Some(id)) = (&self.judging, first, self.sink.stored_track(track)) else {
            return Ok(());
        };
        let run = self.sink.writer().id();
        for (ordinal, (start, end, flags)) in (first..).zip(items).filter(|(_, (_, _, flags))| is_marked(*flags)) {
            let span = TickSpan::new(start, end.max(start)).unwrap_or(TickSpan::instant(start));
            judging.item(ItemRef { run, track: id, ordinal }, span, flags).map_err(OutputError::Keep)?;
        }
        Ok(())
    }

    /// The number that the next item of `track` gets in the run, where a judge looks at it.
    fn next_looked_at(&self, track: TrackNum) -> Option<u64> {
        self.judging.as_ref().and_then(|_| self.sink.next_stored(track)).map(ItemNum::get)
    }
}

/// Whether `flags` say that an item is an error or a warning.
fn is_marked(flags: u32) -> bool {
    flags & (FLAG_ERROR | FLAG_WARNING) != 0
}

impl WriteItems for StoreOutput {
    type Error = OutputError;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), OutputError>> {
        self.going()?.poll_room(cx).map_err(OutputError::Sink)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), OutputError> {
        let bytes = match definition {
            DescribeOwned::Bundle { hash, bytes } => bytes_of(hash.len().saturating_add(bytes.len()), 1),
            _ => 0,
        };
        self.ask(bytes.saturating_add(RECORD_BYTES))?.define(definition)?;
        if let (Some(judging), DescribeOwned::Track(def)) = (&self.judging, definition)
            && let (Some(id), Some(clock)) = (self.sink.stored_track(def.number), self.sink.clock_key(def.clock))
        {
            judging.defined((self.sink.writer().id(), id), clock).map_err(OutputError::Keep)?;
        }
        Ok(())
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), OutputError> {
        Ok(self.going()?.restart(track)?)
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, OutputError> {
        Ok(self.going()?.begin_track(track, first_item)?)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), OutputError> {
        let bytes = bytes_of(item.payload.len(), 1).saturating_add(bytes_of(item.relations.len(), size_of::<u64>()));
        let marked = (item.start, item.end, item.flags);
        let first = if is_marked(item.flags) { self.next_looked_at(track) } else { None };
        self.ask(bytes.saturating_add(ITEM_BYTES))?.push(track, item)?;
        self.look(track, first, std::iter::once(marked))
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), OutputError> {
        Ok(self.ask(RECORD_BYTES)?.start_samples(track, grid)?)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), OutputError> {
        let bytes = bytes_of(values.len(), size_of::<T>());
        Ok(self.ask(bytes.saturating_add(ITEM_BYTES))?.push_flagged(track, values, flags)?)
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), OutputError> {
        let bytes = bytes_of(batch.changes_size(), 1);
        Ok(self.ask(bytes.saturating_add(ITEM_BYTES))?.push_levels(batch)?)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), OutputError> {
        Ok(self.ask(RECORD_BYTES)?.gap(gap)?)
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), OutputError> {
        self.going()?.mark(track, until)?;
        if let (Some(judging), Some(id)) = (&self.judging, self.sink.stored_track(track)) {
            judging.complete(id, until);
        }
        Ok(())
    }

    fn late(&mut self, late: Late) -> Result<(), OutputError> {
        let (track, items) = (late.track, late.items);
        self.going()?.late(late)?;
        if let (Some(judging), Some(id)) = (&self.judging, self.sink.stored_track(track)) {
            judging.late((self.sink.writer().id(), id), items);
        }
        Ok(())
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), OutputError> {
        self.going()?.end(track, how)?;
        if let (Some(judging), Some(id)) = (&self.judging, self.sink.stored_track(track)) {
            judging.ended(id);
        }
        Ok(())
    }

    /// Asks once for all of them.
    fn push_items(&mut self, track: TrackNum, items: &EventItems) -> Result<(), OutputError> {
        let relations: u64 = items.relations.iter().map(|r| bytes_of(r.len(), size_of::<u64>())).sum();
        let each = bytes_of(items.len(), 1).saturating_mul(ITEM_BYTES);
        let bytes = bytes_of(items.payload.len(), 1).saturating_add(relations).saturating_add(each);
        let first = self.next_looked_at(track);
        self.ask(bytes)?.push_items(track, items)?;
        let spans = items.starts.iter().zip(&items.ends).zip(&items.flags);
        self.look(track, first, spans.map(|((start, end), flags)| (Tick(*start), Tick(*end), *flags)))
    }
}
