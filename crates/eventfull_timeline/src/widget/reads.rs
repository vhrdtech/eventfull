//! What the worker reads tracks through: closed runs opened once per epoch, and the reads kept between frames.
//!
//! An epoch lasts from one structural change to the next. Its [Runs] are opened at its start and never change, so the
//! event reads of their tracks, which borrow them, are kept for the whole epoch and a warm frame allocates nothing.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{
    ChainReader, Change, Described, EventReads, HeldRun, PieceFiles, Store, StoreError, StoreSnapshot, TrackFacts, TrackShape, Tracks,
};
use eventfull_view::decode::{Decoders, TrackDecoder};
use eventfull_view::events::EventLaneError;
use eventfull_view::series::{Extents, SeriesLane, SeriesLaneError, SeriesLaneInput, SeriesTrack};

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
    /// The run holds no such track, or a series track of a run being written whose files hold none of it yet.
    NotReadable,
    /// The track's run could not be opened when its tracks were last listed.
    RunFailed,
}

impl core::fmt::Display for LaneError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Events(e) => write!(f, "event lane: {e}"),
            Self::Series(e) => write!(f, "series lane: {e}"),
            Self::NoClock => f.write_str("the track's run names no clock with its key"),
            Self::NotReadable => f.write_str("the track is not readable from its run yet"),
            Self::RunFailed => f.write_str("the track's run could not be opened"),
        }
    }
}

impl std::error::Error for LaneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Events(e) => Some(e),
            Self::Series(e) => Some(e),
            Self::NoClock | Self::NotReadable | Self::RunFailed => None,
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

/// The closed runs of an epoch, opened from their files at its start.
#[derive(Default)]
pub(crate) struct Runs {
    open: BTreeMap<RunId, HeldRun>,
    /// Runs that would not open, with why.
    failed: BTreeMap<RunId, StoreError>,
}

impl Runs {
    /// Opens every closed run `tracks` names.
    pub(crate) fn open(store: &Store, tracks: &Tracks) -> Self {
        let mut runs = Self::default();
        for f in tracks.facts().filter(|f| !f.live) {
            if runs.open.contains_key(&f.run) || runs.failed.contains_key(&f.run) {
                continue;
            }
            match store.read_run(f.run) {
                Ok(r) => {
                    runs.open.insert(f.run, r);
                }
                Err(e) => {
                    runs.failed.insert(f.run, e);
                }
            }
        }
        runs
    }

    /// Whether `changes` touch a run opened here: its files moved, so the epoch ends.
    pub(crate) fn touched(&self, changes: &[Change]) -> bool {
        changes
            .iter()
            .any(|c| matches!(c, Change::Track { run, .. } | Change::Run { run, .. } if self.open.contains_key(run)))
    }
}

/// The reads of an epoch's tracks, kept between frames.
pub(crate) struct Readers<'r> {
    runs: &'r Runs,
    /// Each run's definitions.
    described: BTreeMap<RunId, Arc<Described>>,
    /// Event reads of closed runs' tracks.
    closed: BTreeMap<TrackId, EventReads<'r>>,
    /// Event reads of tracks of runs being written, taken again after a change.
    live: BTreeMap<TrackId, EventReads<'static>>,
    /// Series tracks of closed runs.
    series: BTreeMap<TrackId, SeriesTrack>,
    /// Runs being written whose series tracks are read from their files, followed in place after each change.
    followed: BTreeMap<RunId, HeldRun>,
    /// Series tracks of those runs.
    followed_series: BTreeMap<TrackId, SeriesTrack>,
    /// Each events track's decoder, chosen from `decoders`.
    decoders: BTreeMap<TrackId, TrackDecoder>,
    /// The decoders they were chosen from.
    chosen_from: Option<Arc<Decoders>>,
    /// The runs being written as of the last change; taken again after one.
    snapshot: Option<StoreSnapshot>,
}

impl<'r> Readers<'r> {
    pub(crate) fn new(runs: &'r Runs) -> Self {
        Self {
            runs,
            described: BTreeMap::new(),
            closed: BTreeMap::new(),
            live: BTreeMap::new(),
            series: BTreeMap::new(),
            followed: BTreeMap::new(),
            followed_series: BTreeMap::new(),
            decoders: BTreeMap::new(),
            chosen_from: None,
            snapshot: None,
        }
    }

    /// Lets go of what new items made stale: the runs being written. Their series chains read on from where they
    /// were: a track whose chain changed takes its new samples; one whose chain was read again whole, or would not
    /// read on, is opened again on next use.
    pub(crate) fn changed(&mut self) {
        self.snapshot = None;
        self.live.clear();
        let mut gone = Vec::new();
        for (run, held) in &mut self.followed {
            for (track, chain) in &mut held.series {
                let fresh = match chain.refresh() {
                    Ok(r) if r.reopened || r.described => false,
                    Ok(r) if !r.tracks.contains(track) => true,
                    Ok(_) => self.followed_series.get_mut(track).is_none_or(|t| t.refresh(chain).is_ok()),
                    Err(_) => {
                        gone.push(*run);
                        false
                    }
                };
                if !fresh {
                    self.followed_series.remove(track);
                }
            }
        }
        for run in gone {
            self.followed.remove(&run);
        }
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

    /// The closed run `run`.
    fn run(&self, run: RunId) -> Result<&'r HeldRun, LaneError> {
        let runs = self.runs;
        runs.open.get(&run).ok_or(LaneError::RunFailed)
    }

    /// The event reads of `facts`' track, made on first use and kept.
    pub(crate) fn reads(&mut self, store: &Store, facts: &TrackFacts) -> Result<&EventReads<'r>, LaneError> {
        if facts.live {
            let reads = match self.live.entry(facts.id) {
                Entry::Occupied(o) => o.into_mut(),
                Entry::Vacant(v) => {
                    let snap = match &mut self.snapshot {
                        Some(s) => s,
                        None => self.snapshot.insert(store.snapshot()?),
                    };
                    let t = snap.runs.get(&facts.run).and_then(|r| r.tracks.get(&facts.id)).ok_or(LaneError::NotReadable)?;
                    v.insert(t.reads(Arc::clone(store.cache()))?)
                }
            };
            return Ok(reads);
        }
        let run = self.run(facts.run)?;
        Ok(match self.closed.entry(facts.id) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(v) => v.insert(run.events.event_reads(facts.id)?),
        })
    }

    /// The decoder of `facts`' items from `decoders`, chosen on first use and kept while `decoders` stay.
    pub(crate) fn decoder(&mut self, store: &Store, facts: &TrackFacts, decoders: &Arc<Decoders>) -> Result<TrackDecoder, LaneError> {
        if !self.chosen_from.as_ref().is_some_and(|d| Arc::ptr_eq(d, decoders)) {
            self.decoders.clear();
            self.chosen_from = Some(Arc::clone(decoders));
        }
        if let Some(d) = self.decoders.get(&facts.id) {
            return Ok(d.clone());
        }
        let described = self.described(store, facts.run)?;
        let d = described
            .track_by_id(facts.id)
            .map_or_else(|| decoders.for_type(None), |def| decoders.for_track(&def.items));
        self.decoders.insert(facts.id, d.clone());
        Ok(d)
    }

    /// The data of `facts`' series track per scale, from its top summaries.
    pub(crate) fn series_extents(&mut self, store: &Store, facts: &TrackFacts) -> Result<&Extents, LaneError> {
        if facts.live {
            return Ok(self.followed_track(store, facts)?.1.extents());
        }
        Ok(self.series_track(facts)?.1.extents())
    }

    /// The tick of the first sample of `facts`' series track; none when it does not open or holds none.
    pub(crate) fn series_first(&mut self, store: &Store, facts: &TrackFacts) -> Option<i64> {
        if facts.live {
            return self.followed_track(store, facts).ok()?.1.tick_of(0);
        }
        self.series_track(facts).ok()?.1.tick_of(0)
    }

    /// `facts`' series track of a run being written, read from its files: the run opened on first use and kept,
    /// followed in place by [Self::changed].
    fn followed_track(&mut self, store: &Store, facts: &TrackFacts) -> Result<(&ChainReader<PieceFiles>, &mut SeriesTrack), LaneError> {
        let held = match self.followed.entry(facts.run) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(v) => v.insert(store.read_run(facts.run)?),
        };
        let chain = held.series.get(&facts.id).ok_or(LaneError::NotReadable)?;
        let track = match self.followed_series.entry(facts.id) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(v) => v.insert(SeriesTrack::open(chain, facts.id)?),
        };
        Ok((chain, track))
    }

    /// `facts`' series track, opened on first use and kept, with its chain.
    fn series_track(&mut self, facts: &TrackFacts) -> Result<(&'r ChainReader<PieceFiles>, &mut SeriesTrack), LaneError> {
        if facts.live || !matches!(facts.kind, TrackShape::Series { .. }) {
            return Err(LaneError::NotReadable);
        }
        let run = self.run(facts.run)?;
        let chain = run.series.get(&facts.id).ok_or(LaneError::NotReadable)?;
        let track = match self.series.entry(facts.id) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(v) => v.insert(SeriesTrack::open(chain, facts.id)?),
        };
        Ok((chain, track))
    }

    /// Lays out `facts`' series track into `lane`.
    pub(crate) fn series(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        input: &SeriesLaneInput<'_>,
        lane: &mut SeriesLane,
    ) -> Result<(), LaneError> {
        let (chain, track) = if facts.live {
            self.followed_track(store, facts)?
        } else {
            self.series_track(facts)?
        };
        eventfull_view::series::layout_into(chain, track, input, lane)?;
        Ok(())
    }
}
