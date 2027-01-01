//! An events track read from the store into an [EventTable].

use eventfull_core::{RunId, TrackId};
use eventfull_store::{Store, StoreError};
use eventfull_time::{Clock, ClockKey, Tick};
use ww_tape::TrackKindOwned;

use super::{EventTable, EventTableBuilder, ROWS_MAX};
use crate::LateLeft;
use crate::decode::{Cells, Decoders, RunAt};

/// Why a table could not be read.
#[derive(Debug)]
pub enum TableError {
    /// The store failed a read.
    Store(StoreError),
    /// The run holds no events track of this id.
    NotEvents(TrackId),
    /// The track counts another clock than the view's.
    OtherClock {
        /// The track.
        track: TrackId,
        /// The clock it counts, None when the run does not define it.
        clock: Option<ClockKey>,
    },
}

impl core::fmt::Display for TableError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::NotEvents(t) => write!(f, "track {:016x} is no events track of the run", t.0),
            Self::OtherClock { track, clock: Some(c) } => write!(f, "track {:016x} counts clock {}, not the view's", track.0, c.0),
            Self::OtherClock { track, clock: None } => write!(f, "track {:016x} counts a clock the run does not define", track.0),
        }
    }
}

impl core::error::Error for TableError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for TableError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// The table of events track `track` of run `run`, its ticks on `clock`, each item's fields as its decoder in
/// `decoders` gives them ([Decoder::cells](crate::decode::Decoder::cells)), in time order.
///
/// It reads the items the run holds and the late ones of its backfill runs in their place, every one once, up to
/// [ROWS_MAX]; later ones and those dropped from the front of a growing run are counted in [EventTable::events]. A track
/// that counts another clock is refused: its ticks would not be the view's.
pub fn read_table(store: &Store, run: RunId, track: TrackId, decoders: &Decoders, clock: &Clock) -> Result<EventTable, TableError> {
    let described = store.described(run)?;
    let def = described.track_by_id(track).ok_or(TableError::NotEvents(track))?;
    if !matches!(def.kind, TrackKindOwned::Events(_)) {
        return Err(TableError::NotEvents(track));
    }
    let counts = described.clocks.get(&def.clock.get()).map(|c| store.clock_names().name(run, c.key()));
    if counts != Some(clock.key()) {
        return Err(TableError::OtherClock { track, clock: counts });
    }
    let joined = store.read_joined(run)?;
    let reader = joined.run();
    let decoder = decoders.for_run_def(def, RunAt::new(run, reader));
    let reads = joined.events(track)?;
    let mut b = EventTableBuilder::new(run, track, &def.label, clock.clone());
    let end = reads.end();
    let first = reads.first().unwrap_or(end);
    b.skipped(first);
    let last = first.saturating_add(ROWS_MAX as u64).min(end);
    let mut cells = Cells::default();
    for item in reads.iter_items(first..last)? {
        let item = item?;
        decoder.cells(&item.payload, item.flags, &mut cells);
        let named = if reads.has_late() { reads.item(item.ordinal)? } else { None };
        b.push_item(named.unwrap_or((run, item.ordinal)), (Tick(item.start), Tick(item.end)), &cells);
    }
    b.skipped(end - last);
    b.late_left(LateLeft::of_reads(&reads));
    b.describe(|name| decoder.about(name));
    Ok(b.finish())
}
