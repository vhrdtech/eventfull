//! What the worker reads tracks through: closed runs opened once per epoch, and the reads kept between frames.
//!
//! An epoch lasts from one structural change to the next. Its [Runs] are opened at its start and never change, so the
//! event reads of their tracks, which borrow them, are kept for the whole epoch and a warm frame allocates nothing.
//!
//! A series track is drawn over its current layers ([Timeline]): each stretch from the layer owning its ticks, seams
//! marked. The timeline is taken once per epoch; a run being written among the layers is read from its files and
//! followed in place, its layer reaching its newer samples ([TimelineTrack::series_merge_with]). A track with no
//! current pointer is its run alone.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{
    ChainReader, Change, Described, EventReads, HeldRun, ProjectPieces, SeriesMerge, Store, StoreError, StoreSnapshot, Timeline,
    TimelineTrack, TrackFacts, TrackShape, Tracks,
};
use eventfull_view::decode::{Decoders, TrackDecoder};
use eventfull_view::events::EventLaneError;
use eventfull_view::series::{Extents, RangeRule, SeriesChains, SeriesLane, SeriesLaneError, SeriesLaneInput, SeriesTrack};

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
    /// The current layers of every track, taken on first use.
    timeline: Option<Timeline>,
    /// Series tracks, each over its layers or its run alone.
    series: BTreeMap<TrackId, Series>,
    /// Runs being written whose series tracks are read from their files, followed in place after each change.
    followed: BTreeMap<RunId, HeldRun>,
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
            timeline: None,
            series: BTreeMap::new(),
            followed: BTreeMap::new(),
            decoders: BTreeMap::new(),
            chosen_from: None,
            snapshot: None,
        }
    }

    /// Lets go of what new items made stale: the runs being written. Their series chains read on from where they
    /// were: a track whose chain changed takes its new samples, its layers merged again; one whose chain was read
    /// again whole, or would not read on, is opened again on next use.
    pub(crate) fn changed(&mut self) {
        self.snapshot = None;
        self.live.clear();
        let mut gone = Vec::new();
        let mut stale = Vec::new();
        for (run, held) in &mut self.followed {
            for (track, chain) in &mut held.streams {
                match chain.refresh() {
                    Ok(r) if r.reopened || r.described => stale.push(*track),
                    Ok(r) if !r.tracks.contains(track) => {}
                    Ok(_) => {}
                    Err(_) => {
                        gone.push(*run);
                        stale.push(*track);
                    }
                }
            }
        }
        for run in gone {
            self.followed.remove(&run);
        }
        let mut failed = Vec::new();
        for (track, s) in &mut self.series {
            let Some(run) = s.live else { continue };
            if stale.contains(track) || s.refresh(&self.followed, run, *track).is_err() {
                failed.push(*track);
            }
        }
        for track in failed {
            self.series.remove(&track);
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
            Entry::Vacant(v) => v.insert(run.chain_of(facts.id).event_reads(facts.id)?),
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
        Ok(self.series_of(store, facts)?.track.extents())
    }

    /// The tick of the first sample of `facts`' series track; none when it does not open or holds none.
    pub(crate) fn series_first(&mut self, store: &Store, facts: &TrackFacts) -> Option<i64> {
        self.series_of(store, facts).ok()?.track.first_tick()
    }

    /// Lays out `facts`' series track into `lane`.
    pub(crate) fn series(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        input: &SeriesLaneInput<'_>,
        lane: &mut SeriesLane,
    ) -> Result<(), LaneError> {
        self.series_of(store, facts)?;
        let s = self.series.get(&facts.id).ok_or(LaneError::NotReadable)?;
        if s.merge.sources.is_empty() {
            let chain = self.alone(facts).ok_or(LaneError::NotReadable)?;
            eventfull_view::series::layout_into(chain, &s.track, input, lane)?;
        } else {
            let chains = LayerChains {
                layers: &s.layers,
                merge: &s.merge,
                track: facts.id,
                followed: &self.followed,
            };
            eventfull_view::series::layout_into(&chains, &s.track, input, lane)?;
        }
        Ok(())
    }

    /// The chain of `facts`' series track in its run alone: followed while written, else as the epoch opened it.
    fn alone(&self, facts: &TrackFacts) -> Option<&ChainReader<ProjectPieces>> {
        match self.followed.get(&facts.run) {
            Some(held) => held.streams.get(&facts.id),
            None => self.runs.open.get(&facts.run)?.streams.get(&facts.id),
        }
    }

    /// `facts`' series track, opened on first use and kept: over its current layers, else its run alone.
    fn series_of(&mut self, store: &Store, facts: &TrackFacts) -> Result<&mut Series, LaneError> {
        if !matches!(facts.kind, TrackShape::Series { .. }) {
            return Err(LaneError::NotReadable);
        }
        if !self.series.contains_key(&facts.id) {
            let s = self.open_series(store, facts)?;
            self.series.insert(facts.id, s);
        }
        self.series.get_mut(&facts.id).ok_or(LaneError::NotReadable)
    }

    /// Opens `facts`' series track; a run being written is followed from its files.
    fn open_series(&mut self, store: &Store, facts: &TrackFacts) -> Result<Series, LaneError> {
        let live = facts.live.then_some(facts.run);
        if let Some(run) = live
            && let Entry::Vacant(v) = self.followed.entry(run)
        {
            v.insert(store.read_run(run)?);
        }
        let timeline = match &mut self.timeline {
            Some(t) => t,
            None => self.timeline.insert(store.timeline()?),
        };
        let layers = timeline.track(facts.id)?;
        let merge = merged(&layers, &self.followed, live, facts.id)?;
        let track = if merge.sources.is_empty() {
            SeriesTrack::open(self.alone(facts).ok_or(LaneError::NotReadable)?, facts.id)?
        } else {
            let chains = LayerChains {
                layers: &layers,
                merge: &merge,
                track: facts.id,
                followed: &self.followed,
            };
            SeriesTrack::open_merged(&chains, facts.id, &merge, RangeRule::default())?
        };
        Ok(Series { layers, merge, live, track })
    }
}

/// A series track as the widget draws it: over its layers' merge, or its run alone when the merge has no source.
struct Series {
    layers: Arc<TimelineTrack>,
    merge: SeriesMerge,
    /// The run being written it follows.
    live: Option<RunId>,
    track: SeriesTrack,
}

impl Series {
    /// Takes the new samples of `run`, followed in `followed`: its layers merged again with its newer stretches.
    fn refresh(&mut self, followed: &BTreeMap<RunId, HeldRun>, run: RunId, track: TrackId) -> Result<(), LaneError> {
        let chain = followed.get(&run).and_then(|h| h.streams.get(&track)).ok_or(LaneError::NotReadable)?;
        if self.merge.sources.is_empty() {
            self.track.refresh(chain)?;
            return Ok(());
        }
        self.merge = merged(&self.layers, followed, Some(run), track)?;
        let chains = LayerChains { layers: &self.layers, merge: &self.merge, track, followed };
        self.track.refresh_merged(&chains, &self.merge)?;
        Ok(())
    }
}

/// The merge of `layers`, the run `live` taken as followed in `followed` now.
fn merged(
    layers: &TimelineTrack,
    followed: &BTreeMap<RunId, HeldRun>,
    live: Option<RunId>,
    track: TrackId,
) -> Result<SeriesMerge, LaneError> {
    let Some((run, chain)) = live.and_then(|r| Some((r, followed.get(&r)?.streams.get(&track)?))) else {
        return Ok(layers.series_merge()?);
    };
    let (fresh, _) = chain.series_timeline(track)?;
    Ok(layers.series_merge_with(&[(run, &fresh)])?)
}

/// The chains of a series track's layers: a followed run's from its files, the others' as the timeline opened them.
struct LayerChains<'a> {
    layers: &'a TimelineTrack,
    merge: &'a SeriesMerge,
    track: TrackId,
    followed: &'a BTreeMap<RunId, HeldRun>,
}

impl SeriesChains<ProjectPieces> for LayerChains<'_> {
    fn chain(&self, source: usize) -> Option<&ChainReader<ProjectPieces>> {
        let run = self.merge.sources.get(source)?.run;
        match self.followed.get(&run) {
            Some(held) => held.streams.get(&self.track),
            None => self.layers.series_chain(run),
        }
    }
}
