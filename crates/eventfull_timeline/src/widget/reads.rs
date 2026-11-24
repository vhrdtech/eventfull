//! What the worker reads tracks through: runs held open, series tracks opened, the snapshot of runs being written.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{Change, Described, HeldRun, Store, StoreError, StoreSnapshot, TrackFacts, TrackShape, Tracks};
use eventfull_view::events::{EventLane, EventLaneError, EventLaneInput};
use eventfull_view::series::{SeriesLane, SeriesLaneError, SeriesLaneInput, SeriesTrack};

/// Why a lane could not be laid out.
#[derive(Debug)]
pub enum LaneError {
    /// The store refused a read.
    Store(StoreError),
    /// The event lane's layout failed.
    Events(EventLaneError),
    /// The series lane's layout failed.
    Series(SeriesLaneError),
    /// The track's run names no clock with the track's key.
    NoClock,
    /// The run holds no such track, or a series track of a run being written, which is read once its files hold it.
    NotReadable,
}

impl core::fmt::Display for LaneError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Events(e) => write!(f, "event lane: {e}"),
            Self::Series(e) => write!(f, "series lane: {e}"),
            Self::NoClock => f.write_str("the track's run names no clock with its key"),
            Self::NotReadable => f.write_str("the track is not readable from its run yet"),
        }
    }
}

impl std::error::Error for LaneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Events(e) => Some(e),
            Self::Series(e) => Some(e),
            Self::NoClock | Self::NotReadable => None,
        }
    }
}

impl From<StoreError> for LaneError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<EventLaneError> for LaneError {
    fn from(e: EventLaneError) -> Self {
        Self::Events(e)
    }
}

impl From<SeriesLaneError> for LaneError {
    fn from(e: SeriesLaneError) -> Self {
        Self::Series(e)
    }
}

/// Runs and tracks held open between frames, let go when the catalogue no longer names them.
#[derive(Default)]
pub(crate) struct Readers {
    /// Closed runs, from their files.
    runs: BTreeMap<RunId, HeldRun>,
    /// Each run's definitions.
    described: BTreeMap<RunId, Arc<Described>>,
    /// Series tracks of closed runs, opened.
    series: BTreeMap<TrackId, SeriesTrack>,
    /// The runs being written as of the last change; taken again after one.
    snapshot: Option<StoreSnapshot>,
}

impl Readers {
    /// Lets go of what `changes` made stale: the snapshot after any change, a run whose files moved.
    pub(crate) fn changed(&mut self, changes: &[Change]) {
        if changes.is_empty() {
            return;
        }
        self.snapshot = None;
        for c in changes {
            if let Change::Track { run, track, .. } = c
                && self.runs.remove(run).is_some()
            {
                self.series.remove(track);
            }
        }
    }

    /// Keeps only the runs and tracks `tracks` names.
    pub(crate) fn retain(&mut self, tracks: &Tracks) {
        let named = |run: &RunId| tracks.facts().any(|f| f.run == *run);
        self.runs.retain(|r, _| named(r));
        self.described.retain(|r, _| named(r));
        self.series.retain(|t, _| tracks.get(*t).is_some_and(|f| !f.live));
    }

    /// The definitions of `run`.
    pub(crate) fn described(&mut self, store: &Store, run: RunId) -> Result<Arc<Described>, LaneError> {
        if let Some(d) = self.described.get(&run) {
            return Ok(Arc::clone(d));
        }
        let d = store.described(run)?;
        self.described.insert(run, Arc::clone(&d));
        Ok(d)
    }

    /// Lays out `facts`' events track into `lane`.
    pub(crate) fn events(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        input: &EventLaneInput<'_>,
        lane: &mut EventLane,
    ) -> Result<(), LaneError> {
        if facts.live {
            let snap = match &mut self.snapshot {
                Some(s) => s,
                None => self.snapshot.insert(store.snapshot()?),
            };
            let t = snap.runs.get(&facts.run).and_then(|r| r.tracks.get(&facts.id)).ok_or(LaneError::NotReadable)?;
            let reads = t.reads(Arc::clone(store.cache()))?;
            eventfull_view::events::layout_into(&reads, input, lane)?;
        } else {
            let run = held(&mut self.runs, store, facts.run)?;
            let reads = run.events.event_reads(facts.id)?;
            eventfull_view::events::layout_into(&reads, input, lane)?;
        }
        Ok(())
    }

    /// Lays out `facts`' series track into `lane`.
    pub(crate) fn series(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        input: &SeriesLaneInput<'_>,
        lane: &mut SeriesLane,
    ) -> Result<(), LaneError> {
        if facts.live || !matches!(facts.kind, TrackShape::Series { .. }) {
            return Err(LaneError::NotReadable);
        }
        let run = held(&mut self.runs, store, facts.run)?;
        let chain = run.series.get(&facts.id).ok_or(LaneError::NotReadable)?;
        let track = match self.series.entry(facts.id) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(v) => v.insert(SeriesTrack::open(chain, facts.id)?),
        };
        eventfull_view::series::layout_into(chain, track, input, lane)?;
        Ok(())
    }
}

/// Run `run` of `runs`, held open from its files on first use.
fn held<'r>(runs: &'r mut BTreeMap<RunId, HeldRun>, store: &Store, run: RunId) -> Result<&'r HeldRun, LaneError> {
    Ok(match runs.entry(run) {
        Entry::Occupied(o) => o.into_mut(),
        Entry::Vacant(v) => v.insert(store.read_run(run)?),
    })
}
