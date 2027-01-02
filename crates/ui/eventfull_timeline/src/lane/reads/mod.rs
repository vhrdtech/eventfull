//! What the layout reads tracks through: closed runs opened once per epoch, and the reads kept between frames.
//!
//! An epoch lasts from one structural change to the next. Its [Runs] are opened at its start and never change, so the
//! event reads of their tracks, which borrow them, are kept for the whole epoch and a warm frame allocates nothing.
//!
//! An events track is drawn over its current layers: each stretch of ticks a run owns
//! ([TimelineTrack::coverage]) from that run's reads, the items starting there ([EventLayer]). The stretches are
//! found when the epoch opens its runs, and a put ends the epoch; a run being written among them is read again after
//! each change.
//!
//! A series track is drawn over its current layers ([Timeline]): each stretch from the layer owning its ticks, seams
//! marked. The timeline is taken once per epoch; a run being written among the layers is read from its files and
//! followed in place, its layer reaching its newer samples ([TimelineTrack::series_merge_with]). A track with no
//! current pointer is its run alone.
//!
//! A grid track is drawn the same way (TL-255): each layer's run from its own grid over the ticks its layer owns. A
//! track of one layer is its run alone.
//!
//! A layer whose run counts another clock than the track's is read through its route onto the track's clock (TL-263):
//! an events layer's items come out in the track's ticks ([EventLayer::placed]), a grid layer lays out on its own clock
//! through its route then the track's map.
//!
//! A run being written may have gained items and samples since the frame being laid out was built. The frame pins
//! its reads to its edges ([Readers::pin]): a track of a run being written shows nothing past its run's edge (TRK-2).

pub(crate) mod filter;

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{
    Apart, ChainReader, Change, ClockNames, Damage, DamagedChunk, Described, EventSummary, GridIndex, HeldRun, Hole, HoleWhy, JoinedReads,
    LaneTrack, LateRead, LayerPlace, Missed, Missing, OpenedRun, ProjectPieces, REFIT_TICKS_MAX, RouteRefused, RunReader, SeriesMerge,
    Store, StoreError, StoreSnapshot, StretchKind, Timeline, TimelineTrack, TrackBytes, TrackFacts, TrackShape, TrackState, Tracks,
};
use eventfull_time::{Clock, ClockKey, ClockMap, Moment, Refit, Tick, TickSpan};
use eventfull_view::decode::{Decoders, RunAt, TrackDecoder};
use eventfull_view::events::{CountScale, EventLane, EventLaneError, EventLayer, EventLayers};
use eventfull_view::frames::FramesError;
use eventfull_view::gone::GoneReads;
use eventfull_view::heatmap::{HeatmapError, HeatmapLane, HeatmapLaneInput, HeatmapLayer, LayerClock, grid_nearest};
use eventfull_view::icons::{IconLane, IconLaneInput};
use eventfull_view::inspect::overview::{GridMeanRead, RunFigures, grid_mean};
use eventfull_view::jump::{
    GridPart, NeighbourMoments, StepClock, StepMoment, event_neighbour_moments, grid_neighbour_moments, series_blocks,
    series_neighbour_moments,
};
use eventfull_view::series::{Digits, Extents, RangeRule, SeriesChains, SeriesLane, SeriesLaneError, SeriesLaneInput, SeriesTrack};
use eventfull_view::status::{StaleCause, StaleWhy, StoreFacts};
use eventfull_view::unrecorded::Recorded;
use eventfull_view::{LaneMap, LateLeft, TimeAxis};

/// Why a lane could not be laid out.
#[derive(Debug)]
pub enum LaneError {
    /// The store refused a read.
    Store(StoreError),
    /// The event lane's layout failed.
    Events(EventLaneError),
    /// The series lane's layout failed.
    Series(SeriesLaneError),
    /// The heat-map lane's layout failed (TL-223).
    Heatmap(HeatmapError),
    /// The track's run names no clock with the track's key.
    NoClock,
    /// The run holds no such track, or a series track of a run being written whose files hold none of it yet.
    NotReadable,
    /// The track's run could not be opened when its tracks were last listed.
    RunFailed,
    /// No route of maps joins the track's clock to the view's (TL-23).
    Route(RouteRefused),
    /// The picture lane's frames could not be tiled (TL-38).
    Frames(FramesError),
    /// A clip's source has no map onto its span (TL-163).
    Clip(eventfull_view::clips::SourceMapError),
}

impl core::fmt::Display for LaneError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(e) => write!(f, "store: {e}"),
            Self::Events(e) => write!(f, "event lane: {e}"),
            Self::Series(e) => write!(f, "series lane: {e}"),
            Self::Heatmap(e) => write!(f, "heat-map lane: {e}"),
            Self::NoClock => f.write_str("the track's run names no clock with its key"),
            Self::NotReadable => f.write_str("the track is not readable from its run yet"),
            Self::RunFailed => f.write_str("the track's run could not be opened"),
            Self::Route(e) => write!(f, "no map to the view's clock: {e}"),
            Self::Frames(e) => write!(f, "picture lane: {e}"),
            Self::Clip(e) => write!(f, "clip: {e}"),
        }
    }
}

impl std::error::Error for LaneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Events(e) => Some(e),
            Self::Series(e) => Some(e),
            Self::Heatmap(e) => Some(e),
            Self::Route(e) => Some(e),
            Self::Frames(e) => Some(e),
            Self::Clip(e) => Some(e),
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

impl From<HeatmapError> for LaneError {
    fn from(e: HeatmapError) -> Self {
        Self::Heatmap(e)
    }
}

impl From<SeriesLaneError> for LaneError {
    fn from(e: SeriesLaneError) -> Self {
        Self::Series(e)
    }
}

/// The closed runs of an epoch, opened from their files at its start, and the stretches of each events track's
/// layers.
#[derive(Default)]
pub(crate) struct Runs {
    open: BTreeMap<RunId, OpenedRun>,
    /// Runs that would not open, with why.
    failed: BTreeMap<RunId, StoreError>,
    /// Each events track's stretches of ticks a layer's run owns, in order; none for a track no put shows.
    stretches: BTreeMap<LaneTrack, Vec<Stretch>>,
    /// The stretches of a state track as its items are read, where they differ: those of one run joined over its gaps
    /// ([joined_over_gaps]).
    joined: BTreeMap<LaneTrack, Vec<Stretch>>,
    /// Each other track's stretches of ticks a layer's run owns, in order, for where it was recorded (TL-277); none
    /// for a track no put shows.
    owned: BTreeMap<LaneTrack, Vec<Stretch>>,
    /// Each track's stretches of ticks a layer owns that gives nothing to read, such as one whose file is missing:
    /// recorded, though nothing reads there (TL-277).
    unread: BTreeMap<LaneTrack, Vec<TickSpan>>,
    /// Each track's stretches of ticks a layer owns whose run is still being opened, or on another PC: among those of
    /// [Self::unread] too, and told as loading.
    waiting: BTreeMap<LaneTrack, Vec<Waiting>>,
    /// Each events track's holes known without a read, in order of start (TL-230); none for a track without.
    holes: BTreeMap<LaneTrack, Vec<Hole>>,
    /// The runs being written in this process as the epoch began: read from their snapshots.
    live: BTreeSet<RunId>,
    /// Where each closed run opened here ends on each clock its tracks count ([HeldRun::ends]): a track's value
    /// holds up to it, no further. A run whose end did not read is not listed.
    ends: BTreeMap<RunId, BTreeMap<ClockKey, Tick>>,
    /// The names of the clocks as the epoch began: every clock here goes by its name.
    names: Arc<ClockNames>,
    /// The projects whose layers the catalogue keeps apart as the epoch began: a lane reads its part of a track.
    apart: Apart,
    /// Each grid track of more than one layer: its layers' runs and the ticks each owns (TL-255).
    grids: BTreeMap<LaneTrack, Vec<GridLayer>>,
    /// The tracks opened here, shown by a put or not.
    tracks: BTreeSet<TrackId>,
    /// The tracks a put shows; each other one is its run alone.
    put: BTreeSet<LaneTrack>,
    /// The tracks of runs being written whose every put ends: they stopped before their run (TL-370).
    stopped: BTreeSet<LaneTrack>,
    /// The tracks a layer of a run being written shows and owns no tick of yet: its first item ends the epoch.
    waits: BTreeSet<(RunId, TrackId)>,
    /// Where each run an events lane peeks at lies on the track's clock, when it counts another (TRK-23, TL-263): by
    /// the host lane, not pinned to a run.
    pinned: BTreeMap<(LaneTrack, RunId), LayerPlace>,
    /// Closed runs opened from their files for these runs, those taken over from others not counted.
    #[cfg(test)]
    pub(crate) opened: u64,
}

/// A stretch of a track's ticks whose run is not open yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Waiting {
    pub span: TickSpan,
    pub run: RunId,
    pub why: Missed,
}

/// What of a lane is not open yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WaitsFor {
    /// Its stretches whose run is not.
    stretches: Vec<Waiting>,
    /// Why the run the lane is of is not, where bytes of another PC are why.
    run: Option<Missed>,
}

impl WaitsFor {
    /// Whether the run the lane is of is not open.
    pub(crate) fn is_of_its_run(&self) -> bool {
        self.run.is_some()
    }

    pub(crate) fn is_none(&self) -> bool {
        self.stretches.is_empty() && self.run.is_none()
    }
}

/// The ticks the items of a layer take, on the track's clock.
#[derive(Debug, Clone, Copy)]
struct LayerReach {
    /// The start of the first item.
    first: i64,
    /// The start of the last item.
    last: i64,
    /// The latest end of any item.
    end: i64,
}

/// What the items `layer` shows take; None where it shows none. A chunk that does not read still says in the directory
/// where its items start.
fn layer_reach(layer: &EventLayer<'_>) -> Option<LayerReach> {
    let own = &layer.own;
    if own.is_empty() {
        return None;
    }
    let reads = layer.reads();
    let edge = |o: u64, of: fn(&DamagedChunk) -> i64| {
        if let Ok(t) = reads.start(o) {
            return t;
        }
        let chunk = reads.run_reads().found_damaged(o..o + 1, 1).ok()?.into_iter().next()?;
        let chunk = match reads.place() {
            Some(p) => p.damaged(chunk)?,
            None => chunk,
        };
        Some(of(&chunk))
    };
    let (first, last) = (edge(own.start, |d| d.first_tick)?, edge(own.end - 1, |d| d.last_tick)?);
    let end = match reads.node(own.clone()) {
        Ok(Some(n)) => n.latest_end,
        // a summary over a damaged chunk is refused, the run's own is not
        _ => run_end(layer).unwrap_or(last),
    };
    Some(LayerReach { first, last, end: end.max(last) })
}

/// The latest end of any item of `layer`'s run as its directory says, on the track's clock; None where the layer does
/// not show the whole run.
fn run_end(layer: &EventLayer<'_>) -> Option<i64> {
    let reads = layer.reads().run_reads();
    if reads.first().is_some_and(|first| layer.own.start > first) || layer.own.end < reads.end() {
        return None;
    }
    let (first_start, last_start) = reads.extent()?;
    let whole = EventSummary {
        first_start,
        last_start,
        flags: 0,
        latest_end: reads.latest_end()?,
        unread: 0,
    };
    let whole = match layer.reads().place() {
        Some(p) => p.summary(whole)?,
        None => whole,
    };
    Some(whole.latest_end)
}

/// A layer of a grid track (TL-255): its run and the ticks it owns, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GridLayer {
    run: RunId,
    owns: Vec<TickSpan>,
    /// Where the run lies on the track's clock when it counts another (TL-263).
    place: Option<LayerPlace>,
}

/// A stretch of a track's ticks one run owns, ticks of the track's clock.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stretch {
    run: RunId,
    from: i64,
    /// Where it ends; none for the last stretch of a run being written, which reaches its newer items.
    to: Option<i64>,
    /// Where a put ends the last stretch of a run being written: its track stopped before the run (TL-277).
    put_to: Option<i64>,
    /// Its layer says where it ends, as a recorder told to stop does: recorded up to there, however early its last item
    /// lies. Else, as for one that crashed, its run's end says.
    ended: bool,
    /// Where the run lies on the track's clock when it counts another (TL-263).
    place: Option<LayerPlace>,
}

impl Stretch {
    /// The clock its run counts the track on: its route's source, else `track`, the track's.
    fn clock(&self, track: ClockKey) -> ClockKey {
        self.place.as_ref().map_or(track, |p| p.map().from())
    }
}

impl Runs {
    /// Opens every closed run `tracks` names, every closed run owning a stretch of an events track's layers, and
    /// every closed run of `pinned`: a hidden layer a lane peeks at (TRK-23), which owns no stretch of its own.
    pub(crate) fn open(store: &Store, tracks: &Tracks, pinned: &BTreeSet<RunId>) -> Self {
        Self::open_for(store, tracks, (tracks.facts(), pinned), Self::default())
    }

    /// The runs the track of `facts` alone reads, opened.
    pub(crate) fn open_one_track(store: &Store, tracks: &Tracks, facts: &TrackFacts) -> Self {
        Self::open_for(store, tracks, (core::iter::once(facts), &BTreeSet::new()), Self::default())
    }

    /// The runs the tracks `of` read, and those of `pinned`, opened: one that `kept` has open is taken over as it is. The
    /// store must not have [touched](Self::touched) the runs of `kept` since.
    pub(crate) fn open_some<'a>(
        store: &Store,
        tracks: &Tracks,
        of: (impl Iterator<Item = &'a TrackFacts>, &BTreeSet<RunId>),
        kept: Self,
    ) -> Self {
        Self::open_for(store, tracks, of, kept)
    }

    /// [Self::open] for the tracks `of`, among those of `tracks`; what `kept` has open is not opened again.
    fn open_for<'a>(
        store: &Store,
        tracks: &Tracks,
        (of, pinned): (impl Iterator<Item = &'a TrackFacts>, &BTreeSet<RunId>),
        mut kept: Self,
    ) -> Self {
        let mut runs = Self {
            names: Arc::clone(tracks.clock_graph().names()),
            ..Self::default()
        };
        if let Ok(snap) = store.snapshot() {
            runs.live = snap.runs.keys().copied().collect();
        }
        tracks.apart().clone_into(&mut runs.apart);
        // without a timeline each events track is its run alone
        let timeline = store.timeline_apart(&runs.apart).ok();
        for f in of {
            for run in runs.track(store, (f, timeline.as_ref()), pinned) {
                runs.take_over(run, &mut kept);
                open_one(store, &mut runs, run);
            }
        }
        let closed_pins: Vec<RunId> = pinned.iter().filter(|r| !runs.live.contains(r)).copied().collect();
        for run in closed_pins {
            runs.take_over(run, &mut kept);
            open_one(store, &mut runs, run);
        }
        runs
    }

    /// Takes `run` over from `kept` where it is open there.
    fn take_over(&mut self, run: RunId, kept: &mut Self) {
        if let Some(held) = kept.open.remove(&run) {
            self.open.insert(run, held);
            if let Some(ends) = kept.ends.remove(&run) {
                self.ends.insert(run, ends);
            }
        }
    }

    /// Takes what `timeline` says of the track of `f`: its stretches, holes, grid layers, the places of the runs of
    /// `pinned`, and the spans it recorded nothing to read (TL-277). Answers the closed runs its lane reads.
    fn track(&mut self, store: &Store, (f, timeline): (&TrackFacts, Option<&Timeline>), pinned: &BTreeSet<RunId>) -> Vec<RunId> {
        self.tracks.insert(f.id);
        let mut want: Vec<RunId> = Vec::new();
        let mut unread: Vec<TickSpan> = Vec::new();
        if !f.live {
            want.push(f.run);
        }
        let track = timeline.and_then(|t| t.lane(f.lane()).ok());
        self.waiting.extend(track.as_ref().map(|t| (f.lane(), waiting(t))).filter(|(_, w)| !w.is_empty()));
        if let (TrackShape::Events { .. }, Some(t), Some(track)) = (&f.kind, timeline, &track) {
            let stretches = stretches(track, &self.live, &mut unread);
            // no put shows the track: its lane is the run alone, whose entries say its holes
            let alone = track.layers.is_empty();
            let holes = if alone {
                t.run_holes(f.run, f.id).unwrap_or_default()
            } else {
                track.holes(None).into_iter().filter(|h| !is_waiting(h)).collect()
            };
            if !holes.is_empty() {
                self.holes.insert(f.lane(), holes);
            }
            want.extend(stretches.iter().map(|s| s.run).filter(|r| !self.live.contains(r)));
            for run in pinned {
                if let Ok(Some(p)) = t.place(track, *run) {
                    self.pinned.insert((LaneTrack { run: None, ..f.lane() }, *run), p);
                }
            }
            if let Some(joined) = joined_over_gaps(store, f, &stretches) {
                self.joined.insert(f.lane(), joined);
            }
            if !stretches.is_empty() {
                self.stretches.insert(f.lane(), stretches);
            }
        } else if let Some(track) = &track {
            let owned = stretches(track, &self.live, &mut unread);
            want.extend(owned.iter().map(|s| s.run).filter(|r| !self.live.contains(r)));
            if !owned.is_empty() {
                self.owned.insert(f.lane(), owned);
            }
        }
        if !unread.is_empty() {
            self.unread.insert(f.lane(), unread);
        }
        if let Some(track) = track.as_ref().filter(|t| !t.layers.is_empty()) {
            self.put.insert(f.lane());
            if stopped(track, &self.live) {
                self.stopped.insert(f.lane());
            }
            let current = track.current();
            let waits = track.layers.iter().map(|l| l.run).filter(|r| self.live.contains(r) && !current.contains(r));
            self.waits.extend(waits.map(|r| (r, f.id)));
        }
        if let TrackShape::Grid { .. } = &f.kind
            && let Some(track) = &track
            && let layers = grid_layers(track)
            && layers.len() > 1
        {
            want.extend(layers.iter().map(|l| l.run).filter(|r| !self.live.contains(r)));
            self.grids.insert(f.lane(), layers);
        }
        want
    }

    /// The holes of events track `lane` known as the epoch began, in order of start (TL-230).
    pub(crate) fn holes(&self, lane: LaneTrack) -> &[Hole] {
        self.holes.get(&lane).map_or(&[], Vec::as_slice)
    }

    /// The holes of `facts`' events track over `layers`, made from `stretches`, in order of start: those known as the
    /// epoch began, and each damaged chunk a layer reads around over the ticks its items start in, held to its
    /// stretch (TL-232).
    fn layer_holes(&self, stretches: &[Stretch], layers: &[EventLayer<'_>], facts: &TrackFacts) -> Vec<Hole> {
        let mut holes = self.holes(facts.lane()).to_vec();
        for (st, layer) in stretches.iter().zip(layers) {
            let to = self.held_to(st, facts.clock).unwrap_or(i64::MAX);
            for d in layer.damaged() {
                let ticks = (d.first_tick.max(st.from), d.last_tick.saturating_add(1).min(to));
                if ticks.0 < ticks.1
                    && let Some(span) = TickSpan::new(Tick(ticks.0), Tick(ticks.1))
                {
                    holes.push(Hole {
                        layer: st.run,
                        run: st.run,
                        span,
                        why: HoleWhy::Damaged(d.damage),
                    });
                }
            }
            // late items that don't read, over the ticks they start in
            for (run, d) in layer.reads().run_reads().late().map_or(&[][..], |l| l.damaged()) {
                let Some(d) = st.place.as_ref().map_or(Some(*d), |p| p.damaged(*d)) else {
                    continue;
                };
                let (from, end) = (d.first_tick.max(st.from), d.last_tick.saturating_add(1).min(to));
                let Some(span) = TickSpan::new(Tick(from), Tick(end)).filter(|s| !s.is_instant()) else {
                    continue;
                };
                holes.push(Hole { layer: st.run, run: *run, span, why: HoleWhy::Damaged(d.damage) });
            }
        }
        holes.sort_by_key(|h| h.span.start());
        holes
    }

    /// Where closed run `run` ends on `clock`, its last tick; None for a run being written and one whose end is not
    /// known.
    pub(crate) fn end(&self, run: RunId, clock: ClockKey) -> Option<Tick> {
        self.ends.get(&run)?.get(&clock).copied()
    }

    /// Where closed run `facts` names holds the values of its track, its last tick: its end, or the end a layer of it
    /// says where that lies later ([Self::held_to]).
    pub(crate) fn holds_to(&self, facts: &TrackFacts) -> Option<Tick> {
        let owned = self.stretches_of(facts.lane()).iter().filter(|st| st.run == facts.run && st.ended);
        let said = owned.filter_map(|st| st.to).map(|to| Tick(to.saturating_sub(1))).max();
        self.end(facts.run, facts.clock).max(said)
    }

    /// The stretches of `lane` its layers' runs own, in order; none for a track no put shows.
    fn stretches_of(&self, lane: LaneTrack) -> &[Stretch] {
        self.stretches.get(&lane).or_else(|| self.owned.get(&lane)).map_or(&[], Vec::as_slice)
    }

    /// The stretches of events track `lane` its layers are read by, one each; none for a track no put shows.
    fn read_by(&self, lane: LaneTrack) -> &[Stretch] {
        self.joined.get(&lane).or_else(|| self.stretches.get(&lane)).map_or(&[], Vec::as_slice)
    }

    /// Whether a put shows `lane`; else it is its run alone.
    pub(crate) fn is_put(&self, lane: LaneTrack) -> bool {
        self.put.contains(&lane)
    }

    /// Whether a layer of `lane` owns a tick, what it holds readable or not.
    pub(crate) fn is_owned(&self, lane: LaneTrack) -> bool {
        !self.stretches_of(lane).is_empty() || self.unread.contains_key(&lane)
    }

    /// Where stretch `st` of a track on `clock` holds no more, excluded: the end its layer says, else past its run's end
    /// where the run is closed, no later than a newer layer's start; None where neither is known. The one answer to where
    /// a lane was recorded: its values, the marks not recording, the folds, the tape, the jumps and a play to a
    /// recording's end go by it.
    fn held_to(&self, st: &Stretch, clock: ClockKey) -> Option<i64> {
        if st.ended {
            return st.to;
        }
        let past = |e: Tick| {
            let past = e.0.saturating_add(1);
            st.place.as_ref().map_or(past, |p| p.bound(past))
        };
        let past_end = self.end(st.run, st.clock(clock)).map(|e| past(e).max(st.from));
        match (st.to, past_end) {
            (Some(to), Some(e)) => Some(to.min(e)),
            (to, e) => to.or(e),
        }
    }

    /// Fills `out` with the stretches of `facts`' track its runs recorded, ticks of its clock (TL-277): each layer's
    /// ticks up to where it holds no more, else its run alone up to its end, and a layer's that gives nothing to read.
    /// A run being written records on, up to where a put ends its track.
    pub(crate) fn recorded(&self, facts: &TrackFacts, out: &mut Vec<Recorded>) {
        out.clear();
        let lane = facts.lane();
        let stretches = self.stretches_of(lane);
        if stretches.is_empty() {
            let to = if facts.live {
                None
            } else {
                self.end(facts.run, facts.clock).map(|e| Tick(e.0.saturating_add(1)))
            };
            out.push(Recorded { from: Tick(i64::MIN), to });
            return;
        }
        out.extend(stretches.iter().map(|st| Recorded {
            from: Tick(st.from),
            to: st.put_to.or_else(|| self.held_to(st, facts.clock)).map(Tick),
        }));
        let unread = self.unread.get(&lane).map_or(&[][..], Vec::as_slice);
        out.extend(unread.iter().map(|s| Recorded { from: s.start(), to: Some(s.end()) }));
    }

    /// Fills `out` with how far each stretch of `facts`' track reaches, ticks of its clock (TL-311): as
    /// [Self::recorded], a run being written told apart from an end not known.
    pub(crate) fn reach(&self, facts: &TrackFacts, out: &mut Vec<Reach>) {
        out.clear();
        let lane = facts.lane();
        let known = |t: i64| (t != i64::MAX).then_some(Tick(t));
        let from = |t: i64| (t != i64::MIN).then_some(Tick(t));
        let stretches = self.stretches_of(lane);
        let unread = self.unread.get(&lane).map_or(&[][..], Vec::as_slice);
        if stretches.is_empty() && unread.is_empty() {
            let end = self.end(facts.run, facts.clock).filter(|_| !facts.live);
            out.push(Reach {
                from: None,
                to: end.and_then(|e| known(e.0.saturating_add(1))),
                live: facts.live,
            });
            return;
        }
        out.extend(stretches.iter().map(|st| {
            let live = self.live.contains(&st.run);
            let held = || self.held_to(st, facts.clock).filter(|_| !live || st.to.is_some());
            let to = st.put_to.and_then(known).or_else(|| held().and_then(known));
            Reach { from: from(st.from), to, live }
        }));
        out.extend(unread.iter().map(|s| Reach { from: from(s.start().0), to: known(s.end().0), live: false }));
    }

    /// Whether `changes` touch a run opened or being written here, its files moved, give a layer its first item, or the
    /// project took a call that touched a track opened here: the epoch ends.
    pub(crate) fn touched(&self, changes: &[Change]) -> bool {
        changes.iter().any(|c| match c {
            Change::Track { run, track, .. } => self.open.contains_key(run) || self.waits.contains(&(*run, *track)),
            Change::Run { run, .. } => self.open.contains_key(run) || self.live.contains(run),
            Change::Project { tracks, .. } => self.tracks.iter().any(|t| tracks.has(*t)),
            Change::Covered { .. } => false,
        })
    }
}

/// The layers of `layers` but those of `live` whose late items are still being read.
fn filling(layers: &[EventLayer<'_>], live: &[usize]) -> Vec<usize> {
    let is_read = |l: &EventLayer<'_>| l.reads().run_reads().late().is_none_or(|l| l.unread() == 0 && !l.is_away());
    layers
        .iter()
        .enumerate()
        .filter(|(k, l)| !live.contains(k) && !is_read(l))
        .map(|(k, _)| k)
        .collect()
}

/// The gaps among `holes`, in order of start, joined where they meet.
fn unknown(holes: &[Hole]) -> Vec<TickSpan> {
    let mut out: Vec<TickSpan> = Vec::new();
    for h in holes.iter().filter(|h| h.why == HoleWhy::Gap) {
        match out.last_mut() {
            Some(g) if h.span.start() <= g.end() => *g = g.hull(h.span),
            _ => out.push(h.span),
        }
    }
    out
}

/// Opens `run` into `runs` unless it is open or failed already, its end on each clock read too.
fn open_one(store: &Store, runs: &mut Runs, run: RunId) {
    if runs.open.contains_key(&run) || runs.failed.contains_key(&run) {
        return;
    }
    #[cfg(test)]
    {
        runs.opened += 1;
    }
    match store.opened_run(run) {
        Ok(r) => {
            if let Ok(ends) = r.ends() {
                let ends = ends.iter().map(|(key, end)| (runs.names.name(run, *key), *end));
                runs.ends.insert(run, ends.collect());
            }
            runs.open.insert(run, r);
        }
        Err(e) => {
            runs.failed.insert(run, e);
        }
    }
}

/// The stretches of `track`'s ticks whose run is not open yet, in order.
fn waiting(track: &TimelineTrack) -> Vec<Waiting> {
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("the whole tick line is ordered");
    let of = |c: eventfull_store::Covered| match c.owner?.state {
        TrackState::Missing(Missing::Away(why)) => Some(Waiting { span: c.span, run: c.owner?.run, why }),
        _ => None,
    };
    track.coverage(every).into_iter().filter_map(of).collect()
}

/// Whether hole `h` is only a run that is not open yet, which the lane tells as loading.
fn is_waiting(h: &Hole) -> bool {
    matches!(h.why, HoleWhy::Missing(Missing::Away(_)))
}

/// The stretches of `track`'s ticks each run owns, neighbours of one run joined, in order; a run that gives nothing
/// leaves its stretch out, its ticks pushed to `unread`. The last stretch of a run in `live` reaches past its end, to the items written after.
fn stretches(track: &TimelineTrack, live: &BTreeSet<RunId>, unread: &mut Vec<TickSpan>) -> Vec<Stretch> {
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("the whole tick line is ordered");
    let mut out: Vec<Stretch> = Vec::new();
    for c in track.coverage(every) {
        let Some(owner) = c.owner else { continue };
        if !owner.state.reads() {
            unread.push(c.span);
            continue;
        }
        let (from, to) = (c.span.start().0, c.span.end().0);
        let ended = says_its_end(track, owner.run, c.span.start());
        match out.last_mut() {
            Some(s) if s.run == owner.run && s.to == Some(from) => (s.to, s.ended) = (Some(to), ended),
            _ => out.push(Stretch {
                run: owner.run,
                from,
                to: Some(to),
                put_to: None,
                ended,
                place: track.place(owner.run),
            }),
        }
    }
    if let Some(last) = out.last_mut().filter(|s| live.contains(&s.run)) {
        let put = track.layers.iter().any(|l| l.run == last.run && l.range.is_some());
        last.put_to = last.to.filter(|_| put);
        (last.to, last.ended) = (None, false);
    }
    out
}

/// The `stretches` of the track of `facts`, those of one run joined where a gap the run told is all that lies between; none
/// where no two join, and for a track that holds no state. A value told again unchanged after a gap writes no item: it is
/// the one before the gap, which a stretch of its own after it would not hold.
fn joined_over_gaps(store: &Store, facts: &TrackFacts, stretches: &[Stretch]) -> Option<Vec<Stretch>> {
    // a run on another clock tells its gaps on that one
    let of_one_run = |a: &Stretch, b: &Stretch| a.run == b.run && a.place.is_none() && b.place.is_none();
    let mut out: Vec<Stretch> = Vec::with_capacity(stretches.len());
    let mut told: Option<(RunId, Vec<TickSpan>)> = None;
    for st in stretches {
        if let Some(last) = out.last_mut().filter(|last| of_one_run(last, st))
            && let Some(between) = last.to.and_then(|to| TickSpan::new(Tick(to), Tick(st.from)))
        {
            if told.as_ref().is_none_or(|(run, _)| *run != st.run) {
                let described = store.described(st.run).ok();
                let is_state = described.and_then(|d| Some(d.track_by_id(facts.id)?.repeat.state().is_some())).unwrap_or(false);
                told = Some((st.run, if is_state { store.gaps(st.run, facts.id) } else { Vec::new() }));
            }
            let gaps = told.as_ref().map_or(&[][..], |(_, gaps)| gaps);
            let gap = gaps.get(gaps.partition_point(|g| g.end() < between.end()));
            if gap.is_some_and(|g| g.start() <= between.start()) {
                (last.to, last.put_to, last.ended) = (st.to, st.put_to, st.ended);
                continue;
            }
        }
        out.push(st.clone());
    }
    (out.len() < stretches.len()).then_some(out)
}

/// Whether each put of `track` that shows a run in `live` ends: the runs are written on, the track no more (TL-370).
/// False where no put shows such a run.
fn stopped(track: &TimelineTrack, live: &BTreeSet<RunId>) -> bool {
    let mut puts = track.layers.iter().filter(|l| live.contains(&l.run)).peekable();
    puts.peek().is_some() && puts.all(|l| l.range.is_some_and(|r| r.span.end() != Tick(i64::MAX)))
}

/// Whether the layer of `run` that shows tick `at` of `track` says where it ends: a put over a range that ends, or the
/// ticks the run's record covers.
fn says_its_end(track: &TimelineTrack, run: RunId, at: Tick) -> bool {
    let layer = track.layers.iter().rev().find(|l| l.run == run && l.reach.is_some_and(|r| r.contains(at)));
    let end = |s: TickSpan| s.end() != Tick(i64::MAX);
    layer.is_some_and(|l| l.range.is_none_or(|r| end(r.span)) && l.reach.is_some_and(end))
}

/// The hole a damaged stretch `s` of a grid of run `run` is, by its run's clock; None for one of another kind.
fn damaged_hole(run: RunId, s: &eventfull_store::Stretch) -> Option<Hole> {
    if s.kind != StretchKind::Damaged {
        return None;
    }
    let span = TickSpan::new(Tick(s.ticks.0), Tick(s.ticks.1.saturating_add(1)))?;
    let place = s.place.unwrap_or_else(|| Damage::new(0, 0, 0).with_ordinals(s.ordinals.start, s.ordinals.end));
    Some(Hole { layer: run, run, span, why: HoleWhy::Damaged(place) })
}

/// The layers of grid track `track` that own ticks, each with the ticks it owns, in order of its first. A grid's
/// layer is read from its run's own grid index, whatever state the timeline's series reads give it.
fn grid_layers(track: &TimelineTrack) -> Vec<GridLayer> {
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("the whole tick line is ordered");
    let mut out: Vec<GridLayer> = Vec::new();
    for c in track.coverage(every) {
        let Some(owner) = c.owner else { continue };
        if matches!(owner.state, TrackState::Missing(Missing::Away(_))) {
            continue;
        }
        match out.iter_mut().find(|l| l.run == owner.run) {
            Some(l) => l.owns.push(c.span),
            None => out.push(GridLayer {
                run: owner.run,
                owns: vec![c.span],
                place: track.place(owner.run),
            }),
        }
    }
    out
}

/// How far a stretch of a track reaches ([Runs::reach]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reach {
    /// Its first tick; none where only the track's first item says.
    pub from: Option<Tick>,
    /// Its end, excluded; none where its run is being written on, or stopped at no known tick: it holds nothing, or did
    /// not read.
    pub to: Option<Tick>,
    /// Its run is being written, though the stretch may have ended: a track stopped while its run goes on.
    pub live: bool,
}

/// How far a run being written shows on one of its clocks: its live edge as the frame read it ([Store::covered]), or how
/// far one track of it does ([Store::covered_of]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edge {
    /// The run.
    pub run: RunId,
    /// The one track it is the edge of; none for every track of the run.
    pub track: Option<TrackId>,
    /// The clock the edge counts.
    pub clock: ClockKey,
    /// The tick its tracks show up to, inclusive.
    pub at: Tick,
}

impl Edge {
    /// Whether it says how far track `track` of run `run` shows on `clock`.
    pub(crate) fn is_of(&self, (run, track): (RunId, TrackId), clock: ClockKey) -> bool {
        self.run == run && self.clock == clock && self.track.is_none_or(|t| t == track)
    }
}

/// The edges reads are held to: the frame's.
#[derive(Default)]
struct Pin {
    /// The live edges of the runs being written that the frame read.
    edges: Vec<Edge>,
    /// The frame's run end on the view's clock, for a run being written that said no edge.
    end: Option<Tick>,
    /// The view's clock.
    view: Option<ClockKey>,
    /// Counts the pins that changed: layers held to an older pin are held again.
    generation: u64,
}

impl Pin {
    /// How far track `track` of run `run` shows on `clock`: its live edge, else the frame's run end where `clock` is the
    /// view's.
    fn edge(&self, (run, track): (RunId, TrackId), clock: ClockKey) -> Option<i64> {
        let edge = self.edges.iter().find(|e| e.is_of((run, track), clock)).map(|e| e.at);
        edge.or(self.end.filter(|_| self.view == Some(clock))).map(|t| t.0)
    }
}

/// The reads of an epoch's tracks, kept between frames.
pub(crate) struct Readers<'r> {
    runs: &'r Runs,
    /// The edges of the frame being laid out.
    pin: Pin,
    /// Each run's definitions.
    described: BTreeMap<RunId, Arc<Described>>,
    /// Each events track's layers, made on first use and kept: a layer of a run being written is taken again after
    /// a change.
    events: BTreeMap<LaneTrack, TrackLayers<'r>>,
    /// The current layers of every track, taken on first use.
    timeline: Option<Timeline>,
    /// Series tracks, each over its layers or its run alone.
    series: BTreeMap<LaneTrack, Series>,
    /// What each lane read of what keep rules left of its data that went.
    gone: BTreeMap<LaneTrack, GoneReads>,
    /// How each lane's growing series track's range follows its samples, as the frame asks; the default for others.
    /// Kept across frames so a warm frame allocates nothing.
    follow: Vec<(LaneTrack, RangeRule)>,
    /// Runs being written whose series tracks are read from their files, followed in place after each change.
    followed: BTreeMap<RunId, HeldRun>,
    /// Each events track's decoders, one per layer, its run's, chosen from `decoders` (TL-90).
    decoders: BTreeMap<LaneTrack, Arc<[TrackDecoder]>>,
    /// [Self::decoders] writing floats to a lane's significant digits, by track and digits.
    digits: BTreeMap<(LaneTrack, u8), Arc<[TrackDecoder]>>,
    /// The decoders they were chosen from.
    chosen_from: Option<Arc<Decoders>>,
    /// The runs being written as of the last change; taken again after one.
    snapshot: Option<StoreSnapshot>,
    /// What the store says of each track for its light, taken on first use (TL-243).
    lights: BTreeMap<LaneTrack, StoreFacts>,
    /// What the view shows, on its clock: late items there are read first (TL-388).
    in_view: Option<(ClockKey, TickSpan)>,
    /// What tracks say of orientations (TL-389).
    pub(super) orientations: super::orientation::Kept,
}

/// A state track's layers with what cuts its states.
pub(crate) struct StateReads<'a, 'r> {
    pub layers: &'a [EventLayer<'r>],
    /// The track's holes, in order of start.
    pub holes: &'a [Hole],
    /// Where the state is unknown, in order and apart.
    pub unknown: &'a [TickSpan],
}

/// An events track's layers as [Readers] keeps them.
struct TrackLayers<'r> {
    layers: Vec<EventLayer<'r>>,
    /// The layers of runs being written, by index.
    live: Vec<usize>,
    /// Each layer's end before it was held to an edge.
    full: Vec<u64>,
    /// The pin its layers of runs being written are held to; None when they were taken since.
    pinned: Option<u64>,
    /// The layers of closed runs whose late items are still being read, by index.
    filling: Vec<usize>,
    /// A change came since the layers of runs being written, and those filling, were taken.
    stale: bool,
    /// The track's holes as its layers show them, in order of start: those known as the epoch began and the damaged
    /// chunks the layers read around (TL-232).
    holes: Vec<Hole>,
    /// The gaps among them, in order and apart: where a state track's state is unknown.
    unknown: Vec<TickSpan>,
}

impl<'r> Readers<'r> {
    pub(crate) fn new(runs: &'r Runs) -> Self {
        Self {
            runs,
            pin: Pin::default(),
            described: BTreeMap::new(),
            events: BTreeMap::new(),
            timeline: None,
            series: BTreeMap::new(),
            gone: BTreeMap::new(),
            follow: Vec::new(),
            followed: BTreeMap::new(),
            decoders: BTreeMap::new(),
            digits: BTreeMap::new(),
            chosen_from: None,
            snapshot: None,
            lights: BTreeMap::new(),
            in_view: None,
            orientations: super::orientation::Kept::default(),
        }
    }

    /// Has the late items in `span` of the clock `view` read before the others.
    pub(crate) fn look_at(&mut self, view: ClockKey, span: Option<TickSpan>) {
        self.in_view = span.map(|s| (view, s));
    }

    /// The reads of `facts`' events track in run `run` with its late items: what the run being written holds now, or the
    /// closed one the epoch opened. Late items still being read are taken in at a later change.
    fn joined(&mut self, store: &Store, facts: &TrackFacts, run: RunId) -> Result<JoinedReads<'r>, LaneError> {
        let own = if self.runs.live.contains(&run) {
            let snap = match &mut self.snapshot {
                Some(s) => s,
                None => self.snapshot.insert(store.snapshot()?),
            };
            let t = snap.runs.get(&run).and_then(|r| r.tracks.get(&facts.id)).ok_or(LaneError::NotReadable)?;
            t.reads(Arc::clone(store.cache()))?
        } else {
            self.run(run)?.chain_of(facts.id).event_reads(facts.id)?
        };
        let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("the whole tick line is ordered");
        let first = self.in_view.filter(|(clock, _)| *clock == facts.clock).map_or(every, |(_, s)| s);
        Ok(JoinedReads::new(run, own, store.late(run, facts.id, LateRead::Frame(first))?))
    }

    /// As [Self::new], the runs being written `followed` read on where [Self::take_followed] left them.
    pub(crate) fn with_followed(runs: &'r Runs, followed: BTreeMap<RunId, HeldRun>) -> Self {
        Self { followed, ..Self::new(runs) }
    }

    /// The runs being written that are read from their files, for the readers that take the place of these.
    pub(crate) fn take_followed(&mut self) -> BTreeMap<RunId, HeldRun> {
        core::mem::take(&mut self.followed)
    }

    /// The series tracks whose range is not whole, or no lane was drawn on yet, for the readers over the same runs that take the place of these: their
    /// ranges go on where they are, never back to the first samples. One made without a run that was not open yet is not
    /// among them: it is opened again with that run.
    pub(crate) fn take_part_ranges(&mut self) -> BTreeMap<LaneTrack, Series> {
        let mut series = core::mem::take(&mut self.series);
        series.retain(|_, s| s.goes_on());
        series
    }

    /// Takes over what [Self::take_part_ranges] of the readers before gave.
    pub(crate) fn with_part_ranges(mut self, series: BTreeMap<LaneTrack, Series>) -> Self {
        self.series = series;
        self
    }

    /// What the store says of `facts`' track for its light (TL-243), its run kept in RAM only if `unsaved`: taken once
    /// an epoch, a progress' edge read again each call. Its stale inputs are named by `tracks`.
    pub(crate) fn store_facts(&mut self, store: &Store, tracks: &Tracks, facts: &TrackFacts, unsaved: bool) -> StoreFacts {
        let lane = facts.lane();
        let mut f = if let Some(f) = self.lights.get(&lane) {
            f.clone()
        } else {
            let f = self.light_facts(store, tracks, facts);
            self.lights.insert(lane, f.clone());
            f
        };
        if let Some(p) = &mut f.progress {
            p.edge = store.covered(facts.run, p.reads.clock);
        }
        f.unsaved = unsaved;
        f.late = self.late_left(lane);
        f
    }

    /// The late items the layers of `lane` read so far leave out, the most pressing reason of all of them.
    pub(super) fn late_left(&self, lane: LaneTrack) -> Option<LateLeft> {
        let layers = self.events.get(&lane).map(|t| t.layers.as_slice()).unwrap_or_default();
        EventLayers::Many(layers).late().filter_map(|l| LateLeft::of(l)).min_by_key(|l| l.is_passing())
    }

    /// What the store says of `facts`' track as the epoch's timeline has it: whether its run is computed from tracks
    /// of other runs, how far it has come while written here, its inputs no longer current.
    fn light_facts(&mut self, store: &Store, tracks: &Tracks, facts: &TrackFacts) -> StoreFacts {
        let derived = store.run_record(facts.run).is_ok_and(|r| r.inputs.iter().any(|i| !i.tracks.is_empty()));
        // a computed run's put may be of a span alone, which it is still filling
        let live = facts.live && (derived || !self.runs.stopped.contains(&facts.lane()));
        let mut f = StoreFacts { live, derived, ..StoreFacts::default() };
        if !derived {
            return f;
        }
        let timeline = match &mut self.timeline {
            Some(t) => t,
            None => match store.timeline_apart(&self.runs.apart) {
                Ok(t) => self.timeline.insert(t),
                Err(_) => return f,
            },
        };
        f.progress = facts.live.then(|| timeline.progress(facts.run)).flatten();
        for s in timeline.stale(facts.id).unwrap_or_default() {
            let name = tracks.get(s.track).map_or_else(|| format!("{:?}", s.track), |t| t.display.clone());
            let cause = StaleCause { name, why: StaleWhy::from(&s.why) };
            if !f.stale.contains(&cause) {
                f.stale.push(cause);
            }
        }
        f
    }

    /// Lets go of what new items made stale: the runs being written. Their series chains, the shared one and each
    /// track's own, read on from where they were: a track whose chain changed takes its new samples, its layers merged
    /// again; one whose chain was read again whole, or would not read on, is opened again on next use.
    pub(crate) fn changed(&mut self, store: &Store) {
        self.snapshot = None;
        for t in self.events.values_mut() {
            t.stale |= !t.live.is_empty() || !t.filling.is_empty();
        }
        let mut gone = Vec::new();
        let mut stale = Vec::new();
        let mut shared_stale = Vec::new();
        for (run, held) in &mut self.followed {
            let r = store.refresh_held(held);
            if r.failed.is_some() {
                gone.push(*run);
            }
            if r.shared_stale {
                shared_stale.push(*run);
            }
            stale.extend(r.stale);
        }
        let mut stale_lanes = Vec::new();
        for (lane, s) in &self.series {
            if let Some(run) = s.live
                && (gone.contains(&run) || shared_stale.contains(&run))
                && self.followed.get(&run).is_none_or(|h| !h.streams.contains_key(&lane.track))
            {
                stale_lanes.push(*lane);
            }
        }
        for run in gone {
            self.followed.remove(&run);
        }
        let mut failed = Vec::new();
        for (lane, s) in &mut self.series {
            let Some(run) = s.live else { continue };
            if stale.contains(&lane.track) || stale_lanes.contains(lane) || s.refresh(&self.followed, run, lane.track).is_err() {
                failed.push(*lane);
            }
        }
        for lane in failed {
            self.series.remove(&lane);
        }
    }

    /// Why a run of the lanes is not open, where bytes of another PC are why.
    pub(crate) fn away(&self) -> Option<Missed> {
        self.runs.failed.values().filter_map(eventfull_view::away::missed).max()
    }

    /// The stretches of `lane` whose run is not open yet, in order.
    pub(crate) fn waiting(&self, lane: LaneTrack) -> &[Waiting] {
        self.runs.waiting.get(&lane).map_or(&[], Vec::as_slice)
    }

    /// What of the lane of `facts` is not open yet; of run `alone` where it shows that run alone.
    pub(crate) fn waits_for(&self, facts: &TrackFacts, alone: Option<RunId>) -> WaitsFor {
        let run = self.runs.failed.get(&alone.unwrap_or(facts.run));
        WaitsFor {
            stretches: alone.map_or_else(|| self.waiting(facts.lane()).to_vec(), |_| Vec::new()),
            run: run.and_then(eventfull_view::away::missed),
        }
    }

    /// Whether late items of `facts`' track that the layers read so far leave out came since. It asks for those still to
    /// come.
    pub(crate) fn late_came(&mut self, store: &Store, facts: &TrackFacts) -> bool {
        let Some(t) = self.events.get(&facts.lane()).filter(|t| !t.filling.is_empty()) else {
            return false;
        };
        let state = |r: &JoinedReads<'_>| r.late().map(|l| (l.version(), l.unread(), l.is_away()));
        let held: Vec<_> = t.filling.iter().filter_map(|k| t.layers.get(*k)).collect();
        let held: Vec<_> = held.iter().map(|l| (l.reads().run_reads().run(), state(l.reads().run_reads()))).collect();
        held.into_iter()
            .any(|(run, was)| self.joined(store, facts, run).map_or(true, |now| state(&now) != was))
    }

    /// Has the lanes of `tracks` read again over the runs that are open; the value ranges being read go on.
    pub(crate) fn forget(&mut self, tracks: &BTreeSet<TrackId>) {
        let kept = |t: &LaneTrack| !tracks.contains(&t.track);
        self.events.retain(|t, _| kept(t));
        self.series.retain(|t, s| kept(t) || s.goes_on());
        self.gone.retain(|t, _| kept(t));
        self.decoders.retain(|t, _| kept(t));
        self.digits.retain(|(t, _), _| kept(t));
        self.orientations.forget(tracks);
    }

    /// Has what is said beside the lanes, such as by their lights, read again.
    pub(crate) fn forget_besides(&mut self) {
        self.lights.clear();
        self.timeline = None;
    }

    /// Whether runs being written are read on from their files.
    pub(crate) fn is_following(&self) -> bool {
        !self.followed.is_empty()
    }

    /// The worst that a stretch of a lane or a run of one waits for; None where every run is open.
    pub(crate) fn waits(&self) -> Option<Missed> {
        self.runs.waiting.values().flatten().map(|w| w.why).max().max(self.away())
    }

    /// Holds every read from now on to the edges of a frame: the live `edges` it read, and its run's `end` on the
    /// `view`'s clock for a run being written that said none.
    pub(crate) fn pin(&mut self, edges: &[Edge], end: Option<Tick>, view: ClockKey) {
        let p = &mut self.pin;
        if p.edges != edges || p.end != end || p.view != Some(view) {
            p.edges.clear();
            p.edges.extend_from_slice(edges);
            p.end = end;
            p.view = Some(view);
            p.generation += 1;
        }
    }

    /// Takes how each lane's series range follows its samples: a series track opened by another rule opens again.
    pub(crate) fn follow(&mut self, rules: impl Iterator<Item = (LaneTrack, RangeRule)>) {
        self.follow.clear();
        self.follow.extend(rules);
    }

    /// How far the run of `facts` shows its track in the frame pinned: its live edge, else the frame's run end where the
    /// track counts the view's clock.
    pub(crate) fn edge(&self, facts: &TrackFacts) -> Option<Tick> {
        self.pin.edge((facts.run, facts.id), facts.clock).map(Tick)
    }

    /// How far run `run` alone writes the track of `facts`, on the track's clock, where the frame read an edge of the track
    /// itself; none for a run that counts it on another clock.
    pub(crate) fn written_to(&self, facts: &TrackFacts, run: RunId) -> Option<Tick> {
        if self.peek_place(facts, run).is_some() {
            return None;
        }
        let own = |e: &&Edge| e.track.is_some() && e.is_of((run, facts.id), facts.clock);
        self.pin.edges.iter().find(own).map(|e| e.at)
    }

    /// The gaps of the track of `facts` in run `run` alone, as holes in order of start and as the ticks where its value is
    /// unknown; none for a run that counts it on another clock.
    pub(crate) fn gaps_of_run(&self, store: &Store, facts: &TrackFacts, run: RunId) -> (Vec<Hole>, Vec<TickSpan>) {
        if self.peek_place(facts, run).is_some() {
            return (Vec::new(), Vec::new());
        }
        let open = store.open_gap(run, facts.id).and_then(|from| TickSpan::new(from, Tick(i64::MAX)));
        let gaps = store.gaps(run, facts.id).into_iter().chain(open);
        let holes: Vec<Hole> = gaps.map(|span| Hole { layer: run, run, span, why: HoleWhy::Gap }).collect();
        let unknown = unknown(&holes);
        (holes, unknown)
    }

    /// The stretches of `facts`' track its runs recorded ([Runs::recorded]).
    pub(crate) fn recorded(&self, facts: &TrackFacts, out: &mut Vec<Recorded>) {
        self.runs.recorded(facts, out);
    }

    /// How far each stretch of `facts`' track reaches ([Runs::reach]).
    pub(crate) fn reach(&self, facts: &TrackFacts, out: &mut Vec<Reach>) {
        self.runs.reach(facts, out);
    }

    /// Where the closed run of `facts` holds its track's values, its last tick ([Runs::holds_to]).
    pub(crate) fn holds_to(&self, facts: &TrackFacts) -> Option<Tick> {
        self.runs.holds_to(facts)
    }

    /// The definitions of `run`, each clock under its name ([ClockNames::named]).
    pub(crate) fn described(&mut self, store: &Store, run: RunId) -> Result<Arc<Described>, LaneError> {
        if let Some(d) = self.described.get(&run) {
            return Ok(Arc::clone(d));
        }
        let d = self.runs.names.named(run, &store.described(run)?);
        self.described.insert(run, Arc::clone(&d));
        Ok(d)
    }

    /// The closed run `run`.
    fn run(&self, run: RunId) -> Result<&'r OpenedRun, LaneError> {
        let runs = self.runs;
        runs.open.get(&run).ok_or(LaneError::RunFailed)
    }

    /// The layers of `facts`' events track, made on first use and kept: a stretch of ticks each from the run owning
    /// it, or the track's run alone where no put shows it. A layer of a run being written is held to the run's edge.
    pub(crate) fn reads(&mut self, store: &Store, facts: &TrackFacts) -> Result<&[EventLayer<'r>], LaneError> {
        let runs = self.runs;
        let stretches = runs.read_by(facts.lane());
        let alone = [Stretch {
            run: facts.run,
            from: i64::MIN,
            to: None,
            put_to: None,
            ended: false,
            place: None,
        }];
        let stretches = if stretches.is_empty() { &alone[..] } else { stretches };
        let fresh = match self.events.get(&facts.lane()) {
            Some(t) if !t.stale => None,
            Some(t) => Some(t.live.iter().chain(&t.filling).copied().collect::<Vec<usize>>()),
            None => Some((0..stretches.len()).collect()),
        };
        if let Some(slots) = fresh {
            let mut made = Vec::with_capacity(slots.len());
            for &k in &slots {
                let st = stretches.get(k).ok_or(LaneError::NotReadable)?;
                let reads = self.joined(store, facts, st.run)?;
                made.push((k, EventLayer::placed(reads, st.place.clone(), st.from, runs.held_to(st, facts.clock))?));
            }
            match self.events.entry(facts.lane()) {
                Entry::Occupied(mut o) => {
                    let t = o.get_mut();
                    for (k, layer) in made {
                        if let Some(full) = t.full.get_mut(k) {
                            *full = layer.own.end;
                        }
                        if let Some(slot) = t.layers.get_mut(k) {
                            *slot = layer;
                        }
                    }
                    t.stale = false;
                    t.pinned = None;
                    t.filling = filling(&t.layers, &t.live);
                    t.holes = runs.layer_holes(stretches, &t.layers, facts);
                    t.unknown = unknown(&t.holes);
                }
                Entry::Vacant(v) => {
                    let live: Vec<usize> =
                        stretches.iter().enumerate().filter(|(_, s)| runs.live.contains(&s.run)).map(|(k, _)| k).collect();
                    let layers: Vec<EventLayer<'r>> = made.into_iter().map(|(_, l)| l).collect();
                    let holes = runs.layer_holes(stretches, &layers, facts);
                    v.insert(TrackLayers {
                        full: layers.iter().map(|l| l.own.end).collect(),
                        unknown: unknown(&holes),
                        holes,
                        filling: filling(&layers, &live),
                        layers,
                        live,
                        stale: false,
                        pinned: None,
                    });
                }
            }
        }
        let pin = &self.pin;
        let t = self.events.get_mut(&facts.lane()).ok_or(LaneError::NotReadable)?;
        if t.pinned != Some(pin.generation) {
            for &k in &t.live {
                let (Some(layer), Some(&full), Some(st)) = (t.layers.get_mut(k), t.full.get(k), stretches.get(k)) else {
                    continue;
                };
                // the edge counts the run's clock: the first item past it on that clock
                let end = match pin.edge((st.run, facts.id), st.clock(facts.clock)) {
                    Some(edge) => layer.reads().run_reads().lower_bound(edge.saturating_add(1))?.min(full),
                    None => full,
                };
                layer.own.end = end.max(layer.own.start);
            }
            t.pinned = Some(pin.generation);
        }
        Ok(&t.layers)
    }

    /// The reads of `facts`' events track in run `run` alone, not merged with its other layers: a hidden layer
    /// peeked from the sources opener (TRK-23). `run` must be open: a pin the epoch's [Runs] did not open fails.
    pub(crate) fn pinned_reads(&mut self, store: &Store, facts: &TrackFacts, run: RunId) -> Result<JoinedReads<'r>, LaneError> {
        self.joined(store, facts, run)
    }

    /// The layers of events lane `lane` as the last [Self::reads] of it left them; None before one.
    pub(crate) fn layers(&self, lane: LaneTrack) -> Option<&[EventLayer<'r>]> {
        self.events.get(&lane).map(|t| t.layers.as_slice())
    }

    /// The layers of `facts`' events track as [Self::reads] gives them, and the track's holes as they show them, in
    /// order of start: those known as the epoch began (TL-230) and the damaged chunks the layers read around (TL-232).
    pub(crate) fn reads_with_holes(&mut self, store: &Store, facts: &TrackFacts) -> Result<(&[EventLayer<'r>], &[Hole]), LaneError> {
        self.reads(store, facts)?;
        let t = self.events.get(&facts.lane()).ok_or(LaneError::NotReadable)?;
        Ok((&t.layers, &t.holes))
    }

    /// The layers and holes of `facts`' state track as [Self::reads_with_holes] gives them, and where its state is
    /// unknown: the gaps among the holes, in order and apart.
    pub(crate) fn state_reads(&mut self, store: &Store, facts: &TrackFacts) -> Result<StateReads<'_, 'r>, LaneError> {
        self.reads(store, facts)?;
        let t = self.events.get(&facts.lane()).ok_or(LaneError::NotReadable)?;
        Ok(StateReads { layers: &t.layers, holes: &t.holes, unknown: &t.unknown })
    }

    /// Lets go of events lane `lane`'s layers when a read of them failed on `damage`, a chunk they do not read around:
    /// taken again, they read around it (TL-232). False where they already do, or the lane has none.
    pub(crate) fn forget_damaged(&mut self, lane: LaneTrack, damage: &Damage) -> bool {
        let Some(t) = self.events.get(&lane) else { return false };
        if t.layers.iter().any(|l| l.damaged().iter().any(|d| d.damage == *damage)) {
            return false;
        }
        self.events.remove(&lane);
        true
    }

    /// The runs of `facts`' events track's layers, in order, as [Self::reads] gives them.
    pub(crate) fn layer_runs(&self, facts: &TrackFacts) -> impl Iterator<Item = RunId> + '_ {
        let stretches = Some(self.runs.read_by(facts.lane())).filter(|s| !s.is_empty());
        let alone = stretches.is_none().then_some(facts.run);
        stretches.into_iter().flatten().map(|s| s.run).chain(alone)
    }

    /// Gives each run with a stretch of `facts`' track to `f`, with its place on the track's clock where it counts another: a run
    /// once per stretch, but for stretches beside each other. The run of `facts` alone where no put shows the track.
    pub(crate) fn each_run(&self, facts: &TrackFacts, f: &mut dyn FnMut(RunId, Option<&LayerPlace>)) {
        let stretches = self.runs.stretches_of(facts.lane());
        if stretches.is_empty() {
            return f(facts.run, None);
        }
        let mut last = None;
        for st in stretches {
            if last.replace(st.run) != Some(st.run) {
                f(st.run, st.place.as_ref());
            }
        }
    }

    /// What each run of `facts`' track holds as its lane shows it, in the lane's order: items or samples, their first
    /// tick and their end, for an events track its chunks there (TL-143), for a series or a grid those of its run
    /// (CORE-214, TL-349); what the track and its whole run take in memory and on disk (TL-169). Reads nothing the lane
    /// does not: chunk counts and bytes come from directories and counters, a run's own directories made once.
    pub(crate) fn figures(&mut self, store: &Store, facts: &TrackFacts) -> Result<Vec<RunFigures>, LaneError> {
        let mut out = self.run_figures(store, facts)?;
        let series = matches!(facts.kind, TrackShape::Series { .. } | TrackShape::Grid { .. });
        for f in &mut out {
            f.run_bytes = self.run_bytes(store, f.run)?;
            let Some(r) = self.run_reader(f.run) else { continue };
            let t = r.track_bytes(facts.id)?;
            if series {
                f.bytes = t;
                // a grid's come with its steps
                if f.chunks.is_none() {
                    f.chunks = Some(series_chunks(r.chain_of(facts.id), facts.id)?);
                }
                continue;
            }
            // the reads count what they hold; the run's reader every block the track owns in the file
            if t.disk.is_none() {
                f.bytes.summaries_ram += r.chain_of(facts.id).summary_block_bytes(facts.id)?;
            }
            f.bytes.disk = t.disk;
        }
        Ok(out)
    }

    /// [Self::figures] but the runs' totals.
    fn run_figures(&mut self, store: &Store, facts: &TrackFacts) -> Result<Vec<RunFigures>, LaneError> {
        let live = self.runs.live.clone();
        let stopped = self.runs.stopped.contains(&facts.lane());
        if matches!(facts.kind, TrackShape::Grid { .. }) {
            let mut out: Vec<RunFigures> = Vec::new();
            for (run, part) in self.grid_parts(store, facts)? {
                let shown = part.shown();
                let items = shown.as_ref().map_or(0, |(steps, _)| steps.end - steps.start);
                let (first, end) = shown.map_or((None, None), |(_, (a, b))| (Some(Tick(a)), Some(Tick(b))));
                match out.iter_mut().find(|f| f.run == run) {
                    Some(f) => {
                        f.items += items;
                        f.first = f.first.or(first);
                        f.end = end.or(f.end);
                    }
                    None => out.push(RunFigures {
                        run,
                        live: live.contains(&run) && !stopped,
                        items,
                        first,
                        end,
                        chunks: Some(part.index.chunk_count() as u64),
                        bytes: TrackBytes::default(),
                        run_bytes: None,
                    }),
                }
            }
            return Ok(out);
        }
        if matches!(facts.kind, TrackShape::Series { .. }) {
            let s = self.series_of(store, facts)?;
            let run_of = |source: usize| s.merge.sources.get(source).map_or(facts.run, |x| x.run);
            let mut out: Vec<RunFigures> = Vec::new();
            for st in s.track.stretches() {
                let run = run_of(st.source);
                let (first, end) = (st.first_tick().map(Tick), st.last_tick().map(Tick));
                let n = st.samples().end - st.samples().start;
                match out.iter_mut().find(|f| f.run == run) {
                    Some(f) => {
                        f.items += n;
                        f.first = f.first.min(first).or(first);
                        f.end = f.end.max(end);
                    }
                    None => out.push(RunFigures {
                        run,
                        live: live.contains(&run) && !stopped,
                        items: n,
                        first,
                        end,
                        chunks: None,
                        bytes: TrackBytes::default(),
                        run_bytes: None,
                    }),
                }
            }
            return Ok(out);
        }
        let runs: Vec<RunId> = self.layer_runs(facts).collect();
        let layers = self.reads(store, facts)?;
        let mut out = Vec::with_capacity(layers.len());
        for (layer, run) in layers.iter().zip(runs) {
            let reach = layer_reach(layer);
            let explained = reach
                .and_then(|r| TickSpan::new(Tick(r.first), Tick(r.last.saturating_add(1))))
                .map(|span| layer.reads().explain(span, 1));
            let chunks = explained.as_ref().map(|e| e.total as u64);
            out.push(RunFigures {
                run,
                live: live.contains(&run) && !stopped,
                items: layer.own.end - layer.own.start,
                first: reach.map(|r| Tick(r.first)),
                end: reach.map(|r| Tick(r.end)),
                chunks: if layer.own.is_empty() { Some(0) } else { chunks },
                bytes: layer.reads().bytes(),
                run_bytes: None,
            });
        }
        Ok(out)
    }

    /// The reader of run `run` as the lanes read it: followed while written, else as the epoch opened it; None for a
    /// run being written that no series lane follows.
    fn run_reader(&self, run: RunId) -> Option<&RunReader> {
        match self.followed.get(&run) {
            Some(held) => Some(held),
            None => self.runs.open.get(&run).map(|h| &**h),
        }
    }

    /// What run `run` takes, every track of it ([RunReader::bytes]): a run being written is followed from its files
    /// from now on, its items not sealed yet taken from the writer; None when it does not open, an error when a read of
    /// it fails.
    fn run_bytes(&mut self, store: &Store, run: RunId) -> Result<Option<TrackBytes>, StoreError> {
        if !self.runs.live.contains(&run) {
            return self.run_reader(run).map(RunReader::bytes).transpose();
        }
        if let Entry::Vacant(v) = self.followed.entry(run) {
            let Ok(held) = store.read_run(run) else { return Ok(None) };
            v.insert(held);
        }
        let snap = match &mut self.snapshot {
            Some(s) => s,
            None => match store.snapshot() {
                Ok(s) => self.snapshot.insert(s),
                Err(_) => return Ok(None),
            },
        };
        let open = snap.runs.get(&run).map_or(0, |r| r.tracks.values().map(|t| t.open.held_bytes()).sum());
        let Some(held) = self.followed.get(&run) else { return Ok(None) };
        let mut bytes = held.bytes()?;
        bytes.data_ram = bytes.data_ram.saturating_add(open);
        Ok(Some(bytes))
    }

    /// The decoders of `facts`' items from `decoders`, one per layer of [Self::reads], each its run's, their floats to
    /// `digits`: chosen on first use and kept while `decoders` stay, a decoder made per run ([RunAt]) made once.
    pub(crate) fn decoders(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        (decoders, digits): (&Arc<Decoders>, Digits),
    ) -> Result<Arc<[TrackDecoder]>, LaneError> {
        if !self.chosen_from.as_ref().is_some_and(|d| Arc::ptr_eq(d, decoders)) {
            self.decoders.clear();
            self.digits.clear();
            self.chosen_from = Some(Arc::clone(decoders));
        }
        if let Some(d) = self.digits.get(&(facts.lane(), digits.get())) {
            return Ok(Arc::clone(d));
        }
        let chosen = if let Some(d) = self.decoders.get(&facts.lane()) {
            Arc::clone(d)
        } else {
            let runs: Vec<RunId> = self.layer_runs(facts).collect();
            let mut chosen = Vec::with_capacity(runs.len());
            for run in runs {
                chosen.push(self.choose(store, (run, facts.id), decoders)?);
            }
            let chosen: Arc<[TrackDecoder]> = chosen.into();
            self.decoders.insert(facts.lane(), Arc::clone(&chosen));
            chosen
        };
        let with: Arc<[TrackDecoder]> = chosen.iter().map(|d| d.clone().with_digits(digits)).collect();
        self.digits.insert((facts.lane(), digits.get()), Arc::clone(&with));
        Ok(with)
    }

    /// The decoder of track `track` in run `run` from `decoders`: a type decoded per run by the decoder made for the
    /// run, read as its reader here holds it, else as its files hold it.
    pub(crate) fn choose(&mut self, store: &Store, (run, track): (RunId, TrackId), decoders: &Decoders) -> Result<TrackDecoder, LaneError> {
        let described = self.described(store, run)?;
        let Some(def) = described.track_by_id(track) else {
            return Ok(decoders.for_type(None));
        };
        if !decoders.per_run(&def.items, &described) {
            return Ok(decoders.for_described_def(def, &described));
        }
        if let Some(reader) = self.run_reader(run) {
            return Ok(decoders.for_run_def(def, RunAt::new(run, reader)));
        }
        let held = store.read_run(run)?;
        Ok(decoders.for_run_def(def, RunAt::new(run, &held)))
    }

    /// The data of `facts`' series track per scale, from its top summaries.
    pub(crate) fn series_extents(&mut self, store: &Store, facts: &TrackFacts) -> Result<&Extents, LaneError> {
        Ok(self.series_of(store, facts)?.track.extents())
    }

    /// What the samples of `facts`' series track that a keep rule let go of lay between, as its lane last read it.
    pub(crate) fn gone_extents(&self, facts: &TrackFacts) -> Option<Extents> {
        self.series.get(&facts.lane()).map(|s| s.track.gone_extents())
    }

    /// Lays out what is left of the data that the holes of `facts`' events track let go of into `lane`, its heights on `scale`.
    pub(crate) fn event_gone(
        &mut self,
        (store, facts): (&Store, &TrackFacts),
        on: (&TimeAxis, &Clock, Option<LaneMap<'_>>),
        scale: CountScale,
        lane: &mut EventLane,
    ) {
        let Some(t) = self.events.get(&facts.lane()) else { return };
        let reads = self.gone.entry(facts.lane()).or_default();
        lane.mark_gone((store, reads), (facts.id, &t.holes), on, scale);
    }

    /// [Self::series_extents] of every sample: reads on until its range is whole, so never on the thread that draws.
    pub(crate) fn whole_series_extents(&mut self, store: &Store, facts: &TrackFacts) -> Result<&Extents, LaneError> {
        while !self.series_of(store, facts)?.track.is_range_whole() {
            self.read_range_on(facts)?;
        }
        self.series_extents(store, facts)
    }

    /// Reads on through the samples the range of `facts`' open series track does not know, a bounded number a call
    /// ([SeriesTrack::read_range_on]). Called after a layout, which said that its range was not whole: the next frame, the
    /// ranges lanes share with it, sees what this read found.
    fn read_range_on(&mut self, facts: &TrackFacts) -> Result<(), LaneError> {
        let s = self.series.get_mut(&facts.lane()).ok_or(LaneError::NotReadable)?;
        s.widened = !s.track.is_range_whole();
        if !s.widened {
            return Ok(());
        }
        if s.merge.sources.is_empty() {
            let chain = chain_in((&self.followed, self.runs), facts.run, facts.id).ok_or(LaneError::NotReadable)?;
            s.track.read_range_on(chain)?;
        } else {
            let chains = LayerChains {
                layers: &s.layers,
                merge: &s.merge,
                track: facts.id,
                followed: &self.followed,
            };
            s.track.read_range_on(&chains)?;
        }
        Ok(())
    }

    /// [Self::read_range_on] after a layout: bytes of another PC that are not here leave the lane as it was laid out. Why
    /// they are not; the view the lane reads for has asked for them.
    fn read_range_on_or_wait(&mut self, facts: &TrackFacts) -> Result<Option<Missed>, LaneError> {
        match self.read_range_on(facts) {
            Ok(()) => Ok(None),
            Err(e) => e.away(None).map(Some).ok_or(e),
        }
    }

    /// Every hole of `facts`' track its reads know of, in order of start; none for a grid of several layers.
    pub(crate) fn holes_of(&mut self, store: &Store, facts: &TrackFacts) -> Result<Vec<Hole>, LaneError> {
        match facts.kind {
            TrackShape::Events { .. } => Ok(self.reads_with_holes(store, facts)?.1.to_vec()),
            TrackShape::Series { .. } => Ok(self.series_of(store, facts)?.merge.holes.clone()),
            TrackShape::Grid { .. } if self.runs.grids.contains_key(&facts.lane()) => Ok(Vec::new()),
            TrackShape::Grid { .. } => {
                let index = self.grid(store, facts)?;
                let chain = self.alone(facts).ok_or(LaneError::NotReadable)?;
                let stretches = chain.explain_grid(facts.id, index.items(), 1)?.stretches;
                Ok(stretches.iter().filter_map(|s| damaged_hole(facts.run, s)).collect())
            }
        }
    }

    /// The mean of the cells of `facts`' grid track from its summaries; nothing for a grid of several layers, whose
    /// cells cover each other.
    pub(crate) fn grid_mean(&mut self, store: &Store, facts: &TrackFacts) -> Result<GridMeanRead, LaneError> {
        if self.runs.grids.contains_key(&facts.lane()) {
            return Ok(GridMeanRead::default());
        }
        let index = self.grid(store, facts)?;
        let chain = self.alone(facts).ok_or(LaneError::NotReadable)?;
        Ok(grid_mean(chain, &index)?)
    }

    /// The grid index of `facts`' grid track in its run alone (TL-223); a run being written is followed from its files.
    fn grid(&mut self, store: &Store, facts: &TrackFacts) -> Result<Arc<GridIndex>, LaneError> {
        if !matches!(facts.kind, TrackShape::Grid { .. }) {
            return Err(LaneError::NotReadable);
        }
        if facts.live
            && let Entry::Vacant(v) = self.followed.entry(facts.run)
        {
            v.insert(store.read_run(facts.run)?);
        }
        Ok(self.alone(facts).ok_or(LaneError::NotReadable)?.grid_index(facts.id)?)
    }

    /// Lays out `facts`' grid track into `lane`, a heat-map lane (TL-223): over its layers (TL-255), else its run
    /// alone.
    pub(crate) fn heatmap(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        input: &HeatmapLaneInput<'_>,
        lane: &mut HeatmapLane,
    ) -> Result<(), LaneError> {
        if let Some(layers) = self.runs.grids.get(&facts.lane()) {
            for l in layers.iter().filter(|l| self.runs.live.contains(&l.run)) {
                if let Entry::Vacant(v) = self.followed.entry(l.run) {
                    v.insert(store.read_run(l.run)?);
                }
            }
            let mut clocks: Vec<Option<(Clock, ClockMap)>> = Vec::with_capacity(layers.len());
            for l in layers {
                clocks.push(match &l.place {
                    Some(p) => Some(self.layer_clock(store, l.run, p, input.map)?),
                    None => None,
                });
            }
            let chains: Vec<HeatmapLayer<'_, ProjectPieces>> = layers
                .iter()
                .zip(&clocks)
                .filter_map(|(l, c)| {
                    let clock = c.as_ref().map(|(clock, map)| LayerClock { clock, map: Some(map) });
                    Some(HeatmapLayer { chain: self.run_chain(l.run, facts.id)?, owns: &l.owns, clock })
                })
                .collect();
            return Ok(eventfull_view::heatmap::layout_layers_into(&chains, facts.id, input, lane)?);
        }
        self.grid(store, facts)?;
        let chain = self.alone(facts).ok_or(LaneError::NotReadable)?;
        Ok(eventfull_view::heatmap::layout_into(chain, facts.id, input, lane)?)
    }

    /// Where run `run` lies on the track's clock where an events lane of `facts` peeks at it alone (TRK-23): none for a
    /// run on the track's clock (TL-263).
    pub(crate) fn peek_place(&self, facts: &TrackFacts, run: RunId) -> Option<LayerPlace> {
        // the lane of its own a peek opens is pinned to the run: the place is the host lane's
        let host = LaneTrack { run: None, ..facts.lane() };
        self.runs.pinned.get(&(host, run)).cloned()
    }

    /// The clock layer `run` counts, `place` putting it on the track's, and its map to the axis' clock: the layer's
    /// route, then `map`, the track's, where the track is on another clock than the axis' (TL-263).
    fn layer_clock(
        &mut self,
        store: &Store,
        run: RunId,
        place: &LayerPlace,
        map: Option<LaneMap<'_>>,
    ) -> Result<(Clock, ClockMap), LaneError> {
        let route = place.map();
        let described = self.described(store, run)?;
        let clock = described.clocks.values().find(|k| k.key() == route.from()).cloned().ok_or(LaneError::NoClock)?;
        let map = match map {
            Some(m) => route
                .then(m.map, Refit::Within(REFIT_TICKS_MAX))
                .map_err(|e| LaneError::Route(RouteRefused::Compose(e)))?,
            None => ClockMap::clone(route),
        };
        Ok((clock, map))
    }

    /// The tick of the first time step of `facts`' grid track; none when it does not open or holds none.
    pub(crate) fn grid_first(&mut self, store: &Store, facts: &TrackFacts) -> Option<i64> {
        Some(self.grid(store, facts).ok()?.ticks()?.0)
    }

    /// The tick of the first sample of `facts`' series track; none when it does not open or holds none.
    pub(crate) fn series_first(&mut self, store: &Store, facts: &TrackFacts) -> Option<i64> {
        self.series_of(store, facts).ok()?.track.first_tick()
    }

    /// Where the jumps of `facts`' lane go by `step` (TL-27): between its items, a series' samples or a grid's time
    /// steps.
    pub(crate) fn neighbours(&mut self, store: &Store, facts: &TrackFacts, step: &StepMoment<'_>) -> Result<NeighbourMoments, LaneError> {
        match facts.kind {
            TrackShape::Grid { .. } => {
                let parts: Vec<GridPart> = self.grid_parts(store, facts)?.into_iter().map(|(_, p)| p).collect();
                Ok(grid_neighbour_moments(&parts, step)?)
            }
            TrackShape::Series { .. } => {
                let s = self.series_of(store, facts)?;
                if !s.blocks_fresh {
                    series_blocks(s.track.stretches(), &mut s.blocks);
                    s.blocks_fresh = true;
                }
                Ok(series_neighbour_moments(s.track.stretches(), &s.blocks, step)?)
            }
            TrackShape::Events { spans, .. } => {
                let layers = self.reads(store, facts)?;
                Ok(event_neighbour_moments(EventLayers::Many(layers), spans, step)?)
            }
        }
    }

    /// The time steps of `facts`' grid track by the runs that own them, in order of time: its layers' (TL-255), else
    /// its run's alone.
    fn grid_parts(&mut self, store: &Store, facts: &TrackFacts) -> Result<Vec<(RunId, GridPart)>, LaneError> {
        let mut parts = Vec::new();
        let Some(layers) = self.runs.grids.get(&facts.lane()) else {
            let index = self.grid(store, facts)?;
            let owns = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).ok_or(LaneError::NotReadable)?;
            parts.push((facts.run, GridPart { index, place: None, owns }));
            return Ok(parts);
        };
        for l in layers {
            if self.runs.live.contains(&l.run)
                && let Entry::Vacant(v) = self.followed.entry(l.run)
            {
                v.insert(store.read_run(l.run)?);
            }
            let Some(chain) = self.run_chain(l.run, facts.id) else { continue };
            let index = chain.grid_index(facts.id)?;
            parts.extend(
                l.owns
                    .iter()
                    .map(|owns| (l.run, GridPart { index: Arc::clone(&index), place: l.place.clone(), owns: *owns })),
            );
        }
        parts.sort_by_key(|(_, p)| p.owns.start());
        Ok(parts)
    }

    /// The exact place of the sample or item start of `facts`' track nearest `m` of the view's clock, which sees the
    /// track's as `clock` says (TL-156); None without one.
    pub(crate) fn nearest(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        clock: &StepClock<'_>,
        m: Moment,
    ) -> Result<Option<Moment>, LaneError> {
        if matches!(facts.kind, TrackShape::Grid { .. }) {
            let index = self.grid(store, facts)?;
            return clock.nearest_moment(m, |t| Ok(grid_nearest(&index, t)));
        }
        if matches!(facts.kind, TrackShape::Series { .. }) {
            let s = self.series_of(store, facts)?;
            return Ok(eventfull_view::snap::series_nearest_moment(s.track.stretches(), clock, m));
        }
        let layers = self.reads(store, facts)?;
        Ok(eventfull_view::snap::event_nearest_moment(EventLayers::Many(layers), clock, m)?)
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
        // before the layout: the lane's range leaves room for what went
        let mut gone = core::mem::take(&mut lane.gone);
        let s = self.series.get_mut(&facts.lane()).ok_or(LaneError::NotReadable)?;
        let reads = self.gone.entry(facts.lane()).or_default();
        reads.lay(store, (facts.id, &s.merge.holes), (input.axis, input.clock, input.map), &mut gone);
        s.track.show_gone(reads, &gone);
        let s = self.series.get(&facts.lane()).ok_or(LaneError::NotReadable)?;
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
        lane.mark_holes(&s.merge.holes, input);
        lane.mark_gone(gone, input);
        lane.range_waits = self.read_range_on_or_wait(facts)?;
        Ok(())
    }

    /// Lays out `facts`' series track into the icon lane `lane` (TL-162).
    pub(crate) fn icons(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        input: &IconLaneInput<'_>,
        lane: &mut IconLane,
    ) -> Result<(), LaneError> {
        self.series_of(store, facts)?;
        let s = self.series.get(&facts.lane()).ok_or(LaneError::NotReadable)?;
        if s.merge.sources.is_empty() {
            let chain = self.alone(facts).ok_or(LaneError::NotReadable)?;
            lane.layout_series(chain, &s.track, input)?;
        } else {
            let chains = LayerChains {
                layers: &s.layers,
                merge: &s.merge,
                track: facts.id,
                followed: &self.followed,
            };
            lane.layout_series(&chains, &s.track, input)?;
        }
        lane.range_waits = lane.range_waits.max(self.read_range_on_or_wait(facts)?);
        Ok(())
    }

    /// Reads `facts`' series track as input `k` of the icon lane `lane` at each icon's tick, as `at` says (TL-162).
    pub(crate) fn icon_input(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        (k, at): (usize, super::layout::InputAt<'_>),
        lane: &mut IconLane,
    ) -> Result<(), LaneError> {
        self.series_of(store, facts)?;
        let s = self.series.get(&facts.lane()).ok_or(LaneError::NotReadable)?;
        if s.merge.sources.is_empty() {
            let chain = self.alone(facts).ok_or(LaneError::NotReadable)?;
            lane.read_input_series(k, (chain, &s.track), at)?;
        } else {
            let chains = LayerChains {
                layers: &s.layers,
                merge: &s.merge,
                track: facts.id,
                followed: &self.followed,
            };
            lane.read_input_series(k, (&chains, &s.track), at)?;
        }
        lane.range_waits = lane.range_waits.max(self.read_range_on_or_wait(facts)?);
        Ok(())
    }

    /// The chain of track `track` in run `run`: followed while written, else as the epoch opened it.
    fn run_chain(&self, run: RunId, track: TrackId) -> Option<&ChainReader<ProjectPieces>> {
        chain_in((&self.followed, self.runs), run, track)
    }

    /// The chain of `facts`' series track in its run alone: followed while written, else as the epoch opened it.
    fn alone(&self, facts: &TrackFacts) -> Option<&ChainReader<ProjectPieces>> {
        self.run_chain(facts.run, facts.id)
    }

    /// `facts`' series track, opened on first use and kept: over its current layers, else its run alone; a track of
    /// a run being written held to the run's edge.
    fn series_of(&mut self, store: &Store, facts: &TrackFacts) -> Result<&mut Series, LaneError> {
        if !matches!(facts.kind, TrackShape::Series { .. }) {
            return Err(LaneError::NotReadable);
        }
        let rule = self.follow.iter().find(|(t, _)| *t == facts.lane()).map_or_else(RangeRule::default, |(_, r)| *r);
        if self.series.get(&facts.lane()).is_some_and(|s| s.track.rule() != rule) {
            self.series.remove(&facts.lane());
        }
        if !self.series.contains_key(&facts.lane()) {
            let s = self.open_series(store, facts, rule)?;
            self.series.insert(facts.lane(), s);
        }
        let pin = &self.pin;
        let s = self.series.get_mut(&facts.lane()).ok_or(LaneError::NotReadable)?;
        if s.track.hold_to(s.live.and_then(|run| pin.edge((run, facts.id), facts.clock))) {
            s.blocks_fresh = false;
        }
        Ok(s)
    }

    /// Opens `facts`' series track, its range following its samples by `rule`; a run being written is followed from its
    /// files.
    fn open_series(&mut self, store: &Store, facts: &TrackFacts, rule: RangeRule) -> Result<Series, LaneError> {
        let live = facts.live.then_some(facts.run);
        if let Some(run) = live
            && let Entry::Vacant(v) = self.followed.entry(run)
        {
            v.insert(store.read_run(run)?);
        }
        let timeline = match &mut self.timeline {
            Some(t) => t,
            None => self.timeline.insert(store.timeline_apart(&self.runs.apart)?),
        };
        let layers = timeline.lane(facts.lane())?;
        let (merge, lacks_run) = merged(&layers, &self.followed, live, facts.id)?;
        let track = if merge.sources.is_empty() {
            SeriesTrack::open_with(self.alone(facts).ok_or(LaneError::NotReadable)?, facts.id, rule)?
        } else {
            let chains = LayerChains {
                layers: &layers,
                merge: &merge,
                track: facts.id,
                followed: &self.followed,
            };
            SeriesTrack::open_merged(&chains, facts.id, &merge, rule)?
        };
        Ok(Series {
            layers,
            merge,
            lacks_run,
            live,
            track,
            widened: false,
            blocks: Vec::new(),
            blocks_fresh: false,
        })
    }
}

/// The chain of track `track` in run `run`: of `followed` while written, else as `runs` opened it.
fn chain_in<'a>(
    (followed, runs): (&'a BTreeMap<RunId, HeldRun>, &'a Runs),
    run: RunId,
    track: TrackId,
) -> Option<&'a ChainReader<ProjectPieces>> {
    match followed.get(&run) {
        Some(held) => Some(held.chain_of(track)),
        None => Some(runs.open.get(&run)?.chain_of(track)),
    }
}

/// A series track as the widget draws it: over its layers' merge, or its run alone when the merge has no source.
pub(crate) struct Series {
    layers: Arc<TimelineTrack>,
    merge: SeriesMerge,
    /// A run of its layers was not open yet when they were merged.
    lacks_run: bool,
    /// The run being written it follows.
    live: Option<RunId>,
    track: SeriesTrack,
    /// Its range was read on after the last layout, which did not draw on what that found.
    widened: bool,
    /// Where its blocks between gaps start in its stretches (TL-27), while [Self::blocks_fresh].
    blocks: Vec<usize>,
    /// The blocks were found from its stretches as they are.
    blocks_fresh: bool,
}

impl Series {
    /// Whether its range is still being read, or became whole and no lane was drawn on it yet: read anew it would begin at
    /// the first samples again.
    fn goes_on(&self) -> bool {
        (self.widened || !self.track.is_range_whole()) && !self.lacks_run
    }

    /// Takes the new samples of `run`, followed in `followed`: its layers merged again with its newer stretches.
    fn refresh(&mut self, followed: &BTreeMap<RunId, HeldRun>, run: RunId, track: TrackId) -> Result<(), LaneError> {
        self.blocks_fresh = false;
        let chain = followed.get(&run).map(|h| h.chain_of(track)).ok_or(LaneError::NotReadable)?;
        if self.merge.sources.is_empty() {
            self.track.refresh(chain)?;
            return Ok(());
        }
        (self.merge, self.lacks_run) = merged(&self.layers, followed, Some(run), track)?;
        let chains = LayerChains { layers: &self.layers, merge: &self.merge, track, followed };
        self.track.refresh_merged(&chains, &self.merge)?;
        Ok(())
    }
}

/// `merge` without the holes of runs that are not open yet, and whether it had any.
fn without_waiting(mut merge: SeriesMerge) -> (SeriesMerge, bool) {
    let holes = merge.holes.len();
    merge.holes.retain(|h| !is_waiting(h));
    let lacks_run = merge.holes.len() < holes;
    (merge, lacks_run)
}

/// The merge of `layers`, the run `live` taken as followed in `followed` now.
fn merged(
    layers: &TimelineTrack,
    followed: &BTreeMap<RunId, HeldRun>,
    live: Option<RunId>,
    track: TrackId,
) -> Result<(SeriesMerge, bool), LaneError> {
    let Some((run, chain)) = live.and_then(|r| Some((r, followed.get(&r)?.chain_of(track)))) else {
        return Ok(without_waiting(layers.series_merge()?));
    };
    Ok(without_waiting(layers.series_merge_with(&[(run, chain)])?))
}

/// The sealed chunks of the series track `track` in `chain`, from its directory.
fn series_chunks(chain: &ChainReader<ProjectPieces>, track: TrackId) -> Result<u64, StoreError> {
    let first = chain.dropped(track)?.map_or(0, |d| d.items.end);
    let end = chain.sealed_end(track)?.items.max(first);
    Ok(chain.series_reads(track)?.explain(first..end, 1).total as u64)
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
            Some(held) => Some(held.chain_of(self.track)),
            None => self.layers.series_chain(run),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use std::sync::Arc;

    use eventfull_core::TrackId;
    use eventfull_samples::grid::{LayeredGrid, SECOND_FROM};
    use eventfull_samples::status::GrowingGrid;
    use eventfull_samples::store::SampleStore;
    use eventfull_store::{Catalogue, SeriesChain, Store};
    use eventfull_time::Tick;
    use eventfull_view::inspect::overview::RunFigures;

    use super::{Hole, HoleWhy, Readers, Runs};

    /// A run being written is followed from its files for its bytes (TL-169).
    #[test]
    fn a_run_being_written_has_its_bytes() {
        let s = eventfull_samples::store::SampleStore::new(1).expect("a sample store");
        let mut live = s.live("rx").expect("a run being written");
        // two chunks sealed and some open
        live.push(2 * eventfull_store::write::CHUNK_ITEMS_MAX as usize + 10).expect("items");
        let mut catalogue = Catalogue::new();
        catalogue.refresh(&s.store, &[]).expect("the catalogue");
        let facts = catalogue.tracks().get(live.track).expect("its facts").clone();
        let runs = Runs::open(&s.store, catalogue.tracks(), &BTreeSet::new());
        let mut readers = Readers::new(&runs);

        let figures = readers.figures(&s.store, &facts).expect("the figures");
        let f = figures.iter().find(|f| f.run == live.run()).expect("its run");
        assert!(f.run_bytes.is_some_and(|b| b.disk.is_some_and(|d| d > 0)), "the run's total: {f:?}");
        assert!(f.bytes.disk.is_some_and(|d| d > 0), "the track's blocks on disk: {f:?}");
        drop(readers);
        drop(runs);
        live.close().expect("close");
    }

    /// The holes of a damaged grid are its blocks', each over its own time at its own place, once a read found them
    /// (CORE-214).
    #[test]
    fn a_damaged_grid_has_its_blocks_holes() {
        let s = SampleStore::with_spectrogram(3).expect("a sample store");
        let track = *s.more.last().expect("the grid");
        s.damage_grid(track, false).expect("damaged");
        let mut catalogue = Catalogue::new();
        catalogue.refresh(&s.store, &[]).expect("the catalogue");
        let facts = catalogue.tracks().get(track).expect("its facts").clone();
        let runs = Runs::open(&s.store, catalogue.tracks(), &BTreeSet::new());
        let mut readers = Readers::new(&runs);
        assert_eq!(readers.holes_of(&s.store, &facts).expect("holes"), [], "nothing read it yet");

        let run = s.store.read_run(s.run).expect("the run");
        let chain = run.chain_of(track);
        let index = chain.grid_index(track).expect("its index");
        let cells: Vec<_> = index.shape().axes.iter().map(|a| 0..a.extent.0).collect();
        let read = chain.grid_cells::<f32>(&index, i64::MIN..i64::MAX, &cells, 0, |_| ());
        assert!(read.expect("read around it").unread > 0);
        let holes = readers.holes_of(&s.store, &facts).expect("holes");
        let starts: BTreeSet<u64> = index.cell_chunks().map(|(_, c)| c.first_item).collect();
        assert_eq!(holes.len(), starts.len(), "one for the blocks of all tiles over the same steps");
        assert!(holes.array_windows().all(|[a, b]| a.span.end() <= b.span.start()), "{holes:?}");
        let placed = |h: &Hole| matches!(h.why, HoleWhy::Damaged(d) if d.len > 0);
        assert!(holes.iter().all(placed), "each at its place: {holes:?}");
    }

    /// The figures of grid track `track` of `store`.
    fn grid_figures(store: &Arc<Store>, track: TrackId) -> Vec<RunFigures> {
        let mut catalogue = Catalogue::new();
        catalogue.refresh(store, &[]).expect("the catalogue");
        let facts = catalogue.tracks().get(track).expect("its facts").clone();
        let runs = Runs::open(store, catalogue.tracks(), &BTreeSet::new());
        Readers::new(&runs).figures(store, &facts).expect("the figures")
    }

    /// A grid shown from two runs has the figures of each: its steps, chunks and blocks on disk (CORE-214), with the
    /// second run on the track's clock when a file's own clock is placed on it.
    #[test]
    fn a_grids_figures_are_those_of_each_of_its_runs() {
        for placed in [false, true] {
            let grids = if placed { LayeredGrid::placed(3) } else { LayeredGrid::new(3) }.expect("two spectrograms on one track");
            let figures = grid_figures(&grids.store, grids.track);
            let runs: Vec<_> = figures.iter().map(|f| f.run).collect();
            assert_eq!(runs, grids.runs, "placed {placed}: the runs in order of time");
            for f in &figures {
                let r = grids.store.read_run(f.run).expect("the run reads");
                let index = r.chain_of(grids.track).grid_index(grids.track).expect("an index");
                let steps = index.items();
                let e = r.chain_of(grids.track).explain_grid(grids.track, steps.clone(), 1).expect("an explain");
                assert_eq!(f.items, steps.end - steps.start, "placed {placed}: every step of the run");
                assert_eq!(f.chunks, Some(e.total as u64), "placed {placed}: every chunk of the run");
                let blocks = e.bytes + e.levels.iter().flat_map(|l| &l.blocks).filter_map(|b| b.stored).sum::<u64>();
                assert!(e.bytes > 0 && f.bytes.disk.is_some_and(|d| d >= blocks), "placed {placed}: its blocks: {f:?}");
                assert!(f.run_bytes.is_some_and(|b| b.disk >= f.bytes.disk), "placed {placed}: within its run: {f:?}");
            }
            let r = grids.store.read_run(grids.runs[0]).expect("the run reads");
            let ticks = r.chain_of(grids.track).grid_index(grids.track).expect("an index").ticks().expect("steps");
            let [one, two] = figures.as_slice() else {
                panic!("two runs: {figures:?}")
            };
            let shown = (one.first, one.end);
            assert_eq!(
                shown,
                (Some(Tick(ticks.0)), Some(Tick(ticks.1))),
                "placed {placed}: the first run's first and last step"
            );
            assert!(two.first >= Some(SECOND_FROM), "placed {placed}: the second's on the track's clock");
        }
    }

    /// The figures of an events track count its late items and reach to them.
    #[test]
    fn an_events_tracks_figures_count_its_late_items() {
        let s = SampleStore::new(9).expect("sample store");
        let mut live = s.live("bus.live").expect("a live run");
        live.push_at(Tick(5_000_000)).expect("pushed");
        live.push(9).expect("pushed");
        live.push_at(Tick(1_000_000)).expect("a late item");
        let figures = grid_figures(&s.store, live.track);
        let [f] = figures.as_slice() else { panic!("one run: {figures:?}") };
        assert_eq!((f.run, f.items, f.first), (live.run(), 11, Some(Tick(1_000_000))));
    }

    /// A series has the chunks its run holds, sealed ones only while it is written (TL-349).
    #[test]
    fn a_series_figures_count_its_chunks() {
        let s = SampleStore::new(9).expect("sample store");
        let mut live = s.live_series("motor.live", SeriesChain::Own).expect("a live run");
        live.push(4_000).expect("a push");
        for track in [s.tracks[2], live.track] {
            let figures = grid_figures(&s.store, track);
            let [f] = figures.as_slice() else { panic!("one run: {figures:?}") };
            let held = s.store.read_run(f.run).expect("the run reads");
            let chain = held.chain_of(track);
            let end = chain.sealed_end(track).expect("an end").items;
            let total = chain.series_reads(track).expect("reads").explain(0..end, 1).total;
            assert!(total > 0, "sealed chunks");
            assert_eq!(f.chunks, Some(total as u64));
        }
    }

    /// A grid being written shows its open steps in memory and its sealed blocks on disk (CORE-214).
    #[test]
    fn a_grid_being_written_has_its_open_steps_in_memory() {
        let mut grid = GrowingGrid::new().expect("sample");
        let of = |grid: &GrowingGrid| grid_figures(&grid.store, grid.track).first().expect("its run").clone();
        let open = of(&grid);
        assert!(open.live && open.items > 0 && open.bytes.data_ram > 0, "open steps in memory: {open:?}");
        assert_eq!((open.chunks, open.bytes.disk), (Some(0), Some(0)), "none sealed: {open:?}");
        let run = open.run_bytes.expect("the run's total");
        assert_eq!(run.data_ram, open.bytes.data_ram, "its open steps counted once in the run");
        grid.seal().expect("sealed");
        let sealed = of(&grid);
        assert_eq!(sealed.items, open.items, "the same steps");
        assert!(sealed.chunks > Some(0) && sealed.bytes.disk > Some(0), "its chunks on disk: {sealed:?}");
    }
}
