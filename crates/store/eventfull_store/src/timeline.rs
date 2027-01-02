//! The timeline: what a reader looks at, every track's current layers merged on read.
//!
//! A track's current pointer is a list of layers, oldest first, each a run and an optional range ([Layer]). A layer
//! reaches its range; without one, what its run's record [covers](eventfull_core::RunRecord::covers); without that,
//! the run's extent of the track, from its first item's start to its latest end, growing while the run is written.
//! The newest layer reaching a tick owns it, and an item shows when its run owns its start:
//! a rerun of one range is a layer over the old run, a live run over older data loaded behind it shows both.
//!
//! A layer's run is read with its backfill run as one: its chunks may overlap the run's and each other in time, and
//! the merge takes overlapping chunks of one track the way it takes layers of several runs. A read is a [Cursor]: it
//! decodes a chunk once its first start is due, from its first item that may show, and makes each item when it hands
//! it out, in batches. It holds about one chunk per source where chunks don't overlap, and allocates at most about
//! [StoreOptions::read_alloc_bytes_max](crate::StoreOptions::read_alloc_bytes_max) bytes however deep they do: past it, a chunk
//! is let go and decoded again from its next item when due ([Cursor::stats] counts it).
//!
//! A read of a small range costs a decode of every chunk reaching into it: about [TimelineTrack::overlap_depth]
//! chunks where a backfill run's chunks overlap. Each is read whole from its file, and its lz4 payloads column, when
//! it has one, is decompressed whole; its times are read in place and only the items in the range are made.
//! [Cursor::stats] counts the decodes, the bytes read and those decompressed.
//! [TimelineTrack::overlap_depth] says how deep a track's chunks overlap. Runs written by v0.10.x may have nested
//! backfill runs; they read as well.
//!
//! Every layer of a track has a [TrackState]. A run that gives nothing ([Missing]) still owns its reach, so its
//! hole shows instead of older data: its range, else what its run record says it covers, else every tick. A layer whose
//! backfill run is gone is [TrackState::Partial]. A read reports every hole in its range ([Hole]): a missing layer's
//! owned ticks, a partial layer's, and a damaged chunk's, and goes on with what is whole.
//!
//! Ranges are ticks of the track's clock: the clock of the newest present layer's track. A layer on another clock,
//! or whose range or covered range counts another, is placed on the track's clock through the route of the project's
//! [clock graph](crate::ClockGraph) between them: its reach, its gaps and its items. The route is the graph's as the
//! timeline first needs it, so a moved map moves its layers on the next timeline. A layer on a clock with no two-way
//! route is [Missing::OtherClock], one whose track names no known clock [Missing::UnknownClock]. A read by another clock's range goes through a map: [TimelineTrack::items_through].
//!
//! A [Timeline] keeps the layers of one moment, as the project's puts gave them, and reads a run when a track of it is
//! first built: a run written here is snapshotted then, one track at a time. A [TimelineTrack] holds every run it
//! reads, whatever puts come since.
//!
//! A timeline may keep the layers of some projects apart ([LaneTrack]): each part of a track is then a
//! track of its own, read by [Timeline::lane].
//!
//! [Timeline::coverage] says which run owns each sub-range, [Timeline::stale] which current runs read inputs that
//! are no longer current, [Timeline::join] matches the items of one track in two runs ([lineage](crate::lineage)).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock, Weak};

use eventfull_core::{ClockSpan, Eviction, FactRef, ItemRef, Layer, ProjectId, RunId, RunRecordOwned, TrackId};
use eventfull_time::{ClockKey, ClockMap, Tick, TickSpan};
use ww_tape::TrackKindOwned;

use crate::apart::LaneTrack;
use crate::clock_graph::ClockGraph;
use crate::clock_names::ClockNames;
use crate::error::{Refused, StoreError};
use crate::files::away::{apart, whole};
use crate::held_bytes::of_list;
use crate::hidden::Hidden;
use crate::item_name::{ItemName, ProvisionalItem};
use crate::keep_hole::{Gone, KeepHole};
use crate::kept_timeline::{KeptTracks, LaneLayers, Taken};
use crate::merge::{Engine, Out, Owned, PartStream, ReadStats, owners};
use crate::outline::{Outline, OutlineRun};
use crate::parts::{Need, RunIndex, Source, Stamp};
use crate::read::{Damage, EventItem, OpenStreams, RunReader};
use crate::store::Inner;
use crate::store::{backfill_of, run_of};
use crate::sync::Mutex;
use crate::timeline_series::SeriesAt;
use crate::write::backfill_run;

/// Most backfill runs below a run that a read follows. A run written now has at most one; v0.10.x gave a backfill
/// run's late items a backfill run of its own, up to 4 deep, and those runs still read.
pub(crate) const NESTED_BACKFILL_DEPTH_MAX: u8 = 4;

/// Whether a layer's run gives the track's items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackState {
    Present,
    /// The run gives its items, but backfill run `backfill` of it doesn't: late items may be missing.
    Partial {
        backfill: RunId,
        why: Missing,
    },
    /// The run is named but gives nothing: it still owns its layer's reach.
    Missing(Missing),
    /// The run's track was pruned ([Store::prune_track](crate::Store::prune_track)): its summaries and its reach read
    /// from its head, its items are gone. It owns its layer's reach, a [HoleWhy::Pruned] hole for item reads.
    Pruned,
}

impl TrackState {
    /// Whether the run gives items: present or partial.
    pub fn gives(self) -> bool {
        matches!(self, Self::Present | Self::Partial { .. })
    }

    /// Whether the run's chain is read for the track: it gives items, or summaries alone once pruned.
    pub fn reads(self) -> bool {
        self.gives() || self == Self::Pruned
    }
}

/// Why a run gives nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Missing {
    /// Its folder is gone: collected, removed, or never in this run root.
    Gone,
    /// Its files read but hold no such track.
    NoTrack,
    /// Its files don't read.
    Unreadable,
    /// Its track, the layer's range or the run's covered range counts another clock than the timeline's track, and no
    /// two-way route of the clock graph joins the two.
    OtherClock { clock: ClockKey },
    /// Its track names a clock its files don't define.
    UnknownClock,
    /// Its series track holds samples of another element or channel count than the newest layer's.
    OtherShape,
    /// Its track was pruned ([Store::prune_track](crate::Store::prune_track)): a backfill run's items are gone.
    Pruned,
    /// It is still being opened, or its files are on another PC: only of a timeline made inside
    /// [RunOpener::read](crate::RunOpener::read), which says so of each run and gives the others.
    Away(crate::Missed),
}

/// One layer of a track as the timeline takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerView {
    /// The run shown.
    pub run: RunId,
    /// What of it is shown: a range, or everything it holds.
    pub range: Option<ClockSpan>,
    /// The put that shows it; None for a run read alone ([Timeline::join]) or shown by a pin.
    pub put: Option<FactRef>,
    /// Another put of the track was made at once with this one: readers name both.
    pub concurrent: bool,
    pub state: TrackState,
    /// The ticks the layer reaches; None when it reaches none.
    pub reach: Option<TickSpan>,
}

/// A run owning a sub-range, and its state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner {
    pub run: RunId,
    pub state: TrackState,
}

/// A sub-range of a coverage query and the run that owns it; None where no layer reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Covered {
    pub span: TickSpan,
    pub owner: Option<Owner>,
}

/// One item of the timeline: its name, the layer it shows in, and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineItem {
    /// An [eventfull_core::ItemRef] for an item of a sealed chunk, a provisional name for one still open
    /// ([crate::item_name]); it names the run holding the item, a layer's run or one of its backfill runs.
    pub name: ItemName,
    /// The run of the layer it shows in: the item's run, or the run that is a backfill run of.
    pub layer: RunId,
    pub start: i64,
    /// The start for an instant.
    pub end: i64,
    pub flags: u32,
    pub payload: Vec<u8>,
    /// Read from a damaged chunk where its group or payload failed a check: may be wrong.
    pub suspect: bool,
}

impl TimelineItem {
    /// The run holding the item.
    pub fn run(&self) -> RunId {
        self.name.run()
    }
}

/// Ticks a read gives no items for though a layer owns them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hole {
    /// The run of the layer owning the ticks.
    pub layer: RunId,
    /// The run whose items are not there: the layer's run or one of its backfill runs.
    pub run: RunId,
    /// Where items would start; the whole tick line for a missing run that reaches it.
    pub span: TickSpan,
    pub why: HoleWhy,
}

/// Why a read has a hole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoleWhy {
    /// The layer's run gives nothing.
    Missing(Missing),
    /// A backfill run of the layer's run gives nothing: late items in these ticks may be missing.
    Backfill(Missing),
    /// A chunk doesn't read.
    Damaged(Damage),
    /// The layer's run's track was pruned ([Store::prune_track](crate::Store::prune_track)): its items are gone, its
    /// summaries read.
    Pruned,
    /// The layer's run recorded nothing here ([EventsWriter::gap](crate::EventsWriter::gap)), and no layer below it
    /// owns these ticks.
    Gap,
    /// A memory bound dropped the layer's run's items here ([MemoryBound::dropping](crate::MemoryBound::dropping)): the
    /// whole stretch dropped, the bound and the wall times of its first and last drop. The layer still owns the ticks.
    Evicted(Eviction),
    /// A keep rule of the track let go of items that started here, of the layer's run or of its backfill run
    /// ([Store::dropped_by_rules](crate::Store::dropped_by_rules)): which rule, and why. The layer still owns the ticks. Late
    /// items go by their own numbers, so where a backfill run's went, items of the layer's run may still be there.
    Dropped(KeepHole),
}

/// Items and holes of one step of a [Cursor], each in order of start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Batch {
    pub items: Vec<TimelineItem>,
    pub holes: Vec<Hole>,
}

/// Every item and hole of a read, collected.
pub type TimelineItems = Batch;

/// The whole tick line: what a missing run without range, covers or extent reaches.
pub(crate) fn every_tick() -> TickSpan {
    TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("ordered")
}

/// A run as a track's layer reads it: the run, its backfill runs, and its state.
pub(crate) struct RunAt {
    pub run: RunId,
    pub state: TrackState,
    sources: Vec<Source>,
    /// The track's series in a run where it is a series
    pub(crate) series: Option<SeriesAt>,
    /// The ticks a track read apart from this timeline takes in the run, on its clock: a grid's time steps, read by its
    /// own index ([crate::ChainReader::grid_index]), or a bank's stretches, read signal by signal
    apart: Option<TickSpan>,
    pub clock: Option<ClockKey>,
    /// The run record as its files hold it, what it covers on the name of its clock
    pub record: Option<Arc<RunRecordOwned>>,
    /// The stretches the run recorded nothing over on the track, as its entries say: in order, apart
    gaps: Vec<TickSpan>,
    /// The gap of a state track no write ended: to the run's end when it is closed, else to the end of the tick line
    open_gap: Option<TickSpan>,
    /// The stretches of the track a memory bound dropped, as its entries say: in order, apart
    evicted: Vec<Eviction>,
    /// The stretches keep rules let go of, of the run and its backfill runs, each run's in order of item number
    dropped: Vec<(RunId, KeepHole)>,
    /// The ticks of what the run covers that its record's covered parts leave out, on its covered range's clock: in
    /// order, apart
    covers_gaps: Vec<TickSpan>,
    /// For a run missing, what it covered on each clock as the project's references recorded it: where its hole ends
    recorded: Vec<ClockSpan>,
    /// The maps from other clocks than the track's that the layers of the run count to the track's: of its track's
    /// clock, its covered range's, its layers' ranges'
    routes: Vec<(ClockKey, Arc<ClockMap>)>,
}

/// The ids the backfill runs of run `run`, of record `record`, have: the first its own, the next that one's.
pub(crate) fn backfill_ids(run: RunId, record: &RunRecordOwned) -> Vec<RunId> {
    let mut record = Cow::Borrowed(record);
    let mut ids = Vec::with_capacity(usize::from(NESTED_BACKFILL_DEPTH_MAX));
    let mut parent = run;
    for _ in 0..NESTED_BACKFILL_DEPTH_MAX {
        record = Cow::Owned(backfill_run(&record, parent));
        let Some(id) = crate::write::run_id(&record, run.nonce) else {
            break;
        };
        ids.push(id);
        parent = id;
    }
    ids
}

impl RunAt {
    /// Where the run's items of the track are read from: its own, then its backfill runs' in order.
    pub(crate) fn sources(&self) -> &[Source] {
        &self.sources
    }

    /// About how many bytes its lists take; its record is the store's, and its opened runs count themselves.
    fn held_bytes(&self) -> usize {
        let open = |s: &Source| match s {
            Source::Chain { unsealed: Some((_, open)), .. } => usize::try_from(open.held_bytes()).unwrap_or(usize::MAX),
            _ => 0,
        };
        of_list(&self.sources)
            + self.sources.iter().map(open).sum::<usize>()
            + of_list(&self.gaps)
            + of_list(&self.evicted)
            + of_list(&self.dropped)
            + of_list(&self.covers_gaps)
            + of_list(&self.recorded)
            + of_list(&self.routes)
    }

    fn missing(run: RunId, why: Missing) -> Self {
        Self {
            run,
            state: TrackState::Missing(why),
            sources: Vec::new(),
            series: None,
            apart: None,
            clock: None,
            record: None,
            gaps: Vec::new(),
            open_gap: None,
            evicted: Vec::new(),
            dropped: Vec::new(),
            covers_gaps: Vec::new(),
            recorded: Vec::new(),
            routes: Vec::new(),
        }
    }

    /// The map from clock `clock` to the track's; None for the track's own clock or one with no route.
    fn map_from(&self, clock: ClockKey) -> Option<&Arc<ClockMap>> {
        self.routes.iter().find(|(c, _)| *c == clock).map(|(_, m)| m)
    }

    /// The map from the clock of the run's track to the track's; None when it counts the track's.
    pub(crate) fn route(&self) -> Option<&Arc<ClockMap>> {
        self.clock.and_then(|c| self.map_from(c))
    }

    /// Its gaps, the stretches a memory bound dropped and the ticks its covered parts leave out, placed on the
    /// track's clock by their routes.
    fn place(&mut self) {
        if let Some(m) = self.route().cloned() {
            self.gaps = crate::placed::spans_on(&m, &self.gaps);
            self.open_gap = self.open_gap.and_then(|g| crate::placed::span_on(&m, g));
            self.evicted.retain_mut(|e| {
                let span = crate::placed::span_on(&m, e.span);
                e.span = span.unwrap_or(e.span);
                span.is_some()
            });
            self.dropped.retain_mut(|(_, h)| {
                let span = crate::placed::span_on(&m, h.span);
                h.span = span.unwrap_or(h.span);
                span.is_some()
            });
        }
        let covers = self.record.as_ref().and_then(|r| r.covers);
        if let Some(m) = covers.and_then(|c| self.map_from(c.clock)).cloned() {
            self.covers_gaps = crate::placed::spans_on(&m, &self.covers_gaps);
        }
    }

    /// The backfill runs read with it.
    fn backfills(&self) -> Vec<RunId> {
        self.sources.iter().map(Source::run).filter(|run| *run != self.run).collect()
    }

    /// Whether `run` is this run or one of the backfill runs read with it.
    pub(crate) fn holds(&self, run: RunId) -> bool {
        self.run == run || self.sources.iter().any(|s| s.run() == run)
    }

    /// Whether the run reads the same while it is closed: whole, with no map from another clock and no items dropped.
    fn is_settled(&self) -> bool {
        matches!(self.state, TrackState::Present | TrackState::Pruned) && self.routes.is_empty() && self.lost().next().is_none()
    }

    /// Whether the run gives the track's items from chunks or a snapshot: an events track.
    pub(crate) fn has_sources(&self) -> bool {
        !self.sources.is_empty()
    }

    /// The stretches the run has nothing over on a track counting `clock`: its [gaps](Self::gaps), and where its
    /// record covers separate parts on that clock, the ticks between them. In order, apart.
    fn gaps_on(&self, clock: Option<ClockKey>) -> Cow<'_, [TickSpan]> {
        let covers = self.record.as_ref().and_then(|r| r.covers);
        let on = covers.is_some_and(|c| clock.is_none_or(|k| k == c.clock) || self.map_from(c.clock).is_some());
        let covers_gaps = if on { self.covers_gaps.as_slice() } else { &[] };
        if covers_gaps.is_empty() && self.open_gap.is_none() {
            return Cow::Borrowed(&self.gaps);
        }
        let gaps = union(&self.gaps, self.open_gap.as_slice());
        Cow::Owned(union(&gaps, covers_gaps))
    }

    /// The gaps its entries say, and where one starts that no write ended.
    pub(crate) fn said_gaps(&self) -> (&[TickSpan], Option<Tick>) {
        (&self.gaps, self.open_gap.map(|g| g.start()))
    }

    /// The parts of its gaps on a track counting `clock` that a layer reaching `reach` shows: those within it, and the
    /// whole of an open gap when only the run's items say how far it reaches (`ranged` false), past them all.
    fn gaps_in(&self, clock: Option<ClockKey>, reach: TickSpan, ranged: bool) -> Vec<TickSpan> {
        let mut gaps: Vec<TickSpan> = self.gaps_on(clock).iter().filter_map(|g| g.intersect(reach)).collect();
        if let Some(open) = self.open_gap.filter(|_| !ranged) {
            gaps = union(&gaps, &[open]);
        }
        gaps
    }

    /// Whether its record says what the run covers.
    fn is_covered(&self) -> bool {
        self.record.as_ref().is_some_and(|r| r.covers.is_some())
    }

    /// Take the open gap from `from` on of a state track: ended by its first item starting there or later, else at
    /// `end`, past the run's last tick when it is closed.
    fn take_open_gap(&mut self, from: Tick, end: impl FnOnce(&Self) -> Option<i64>) {
        if let Some(at) = self.sources.iter().filter_map(|s| s.state_from(from.0)).min() {
            self.gaps = union(&self.gaps, TickSpan::new(from, Tick(at)).filter(|g| !g.is_instant()).as_slice());
            return;
        }
        let end = end(self).unwrap_or(i64::MAX);
        self.open_gap = TickSpan::new(from, Tick(end)).filter(|g| !g.is_instant());
    }

    /// The stretches a memory bound dropped and those keep rules let go of, each with the run that lost it.
    fn lost(&self) -> impl Iterator<Item = (RunId, TickSpan, HoleWhy)> + '_ {
        let evicted = self.evicted.iter().map(|e| (self.run, e.span, HoleWhy::Evicted(*e)));
        evicted.chain(self.dropped.iter().map(|(run, h)| (*run, h.span, HoleWhy::Dropped(*h))))
    }

    /// The item numbers keep rules let go of, of the track in run `run`.
    pub(crate) fn gone_of(&self, run: RunId) -> Gone {
        Gone::of(self.dropped.iter().filter(|(r, _)| *r == run).map(|(_, h)| h))
    }

    /// The span the run's items of the track take on the track's clock: of every source together, and the stretches
    /// a memory bound dropped or a keep rule let go of.
    pub(crate) fn extent(&self) -> Option<TickSpan> {
        let lost = self.lost().map(|(_, span, _)| span);
        self.held_extent().into_iter().chain(lost).reduce(TickSpan::hull)
    }

    /// The span of the stretches keep rules let go of, on the track's clock; none where none went.
    pub(crate) fn extent_dropped(&self) -> Option<TickSpan> {
        self.dropped.iter().map(|(_, h)| h.span).reduce(TickSpan::hull)
    }

    /// [Self::extent] without what was dropped.
    fn held_extent(&self) -> Option<TickSpan> {
        let series = self.series.as_ref().and_then(|s| s.extent);
        let own = self
            .sources
            .iter()
            .filter_map(Source::extent)
            .chain(series)
            .chain(self.apart)
            .reduce(TickSpan::hull);
        match self.route() {
            Some(m) => own.and_then(|s| crate::placed::span_on(m, s)),
            None => own,
        }
    }

    /// Push a hole for each stretch the run lost to a memory bound or a keep rule within `owned`, ticks
    /// its layer owns, and `range` (an instant one takes the stretches holding its tick). None for a run giving
    /// nothing: its hole says so already.
    pub(crate) fn lost_holes(&self, owned: TickSpan, range: Option<TickSpan>, holes: &mut Vec<Hole>) {
        if !self.state.gives() {
            return;
        }
        for (run, span, why) in self.lost() {
            let Some(span) = span.intersect(owned) else { continue };
            let span = match range {
                Some(q) if q.is_instant() => {
                    if !span.contains(q.start()) {
                        continue;
                    }
                    q
                }
                Some(q) => match span.intersect(q) {
                    Some(s) if !s.is_instant() => s,
                    _ => continue,
                },
                None if span.is_instant() => continue,
                None => span,
            };
            holes.push(Hole { layer: self.run, run, span, why });
        }
    }
}

/// One track of a timeline: its layers, the run owning each tick, the runs it holds; read through a [Cursor].
pub struct TimelineTrack {
    pub id: TrackId,
    /// The project kept apart whose layers it takes alone; none for the layers of every other project.
    pub project: Option<ProjectId>,
    /// The clock its ticks count; None when no layer's run gives items.
    pub clock: Option<ClockKey>,
    /// Oldest first.
    pub layers: Vec<LayerView>,
    runs: Vec<RunAt>,
    owned: Arc<[Owned]>,
    /// The ticks of a layer's reach its run's gaps leave to no owner, each with its run: sorted, apart
    gap_holes: Arc<[(TickSpan, RunId)]>,
    /// [StoreOptions::read_alloc_bytes_max](crate::StoreOptions::read_alloc_bytes_max)
    read_alloc_bytes_max: usize,
    /// Made on first ask
    outline: OnceLock<Arc<Outline>>,
}

impl core::fmt::Debug for TimelineTrack {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TimelineTrack")
            .field("id", &self.id)
            .field("project", &self.project)
            .field("clock", &self.clock)
            .field("layers", &self.layers)
            .finish_non_exhaustive()
    }
}

impl TimelineTrack {
    /// The runs it reads: its layers' and their backfill runs, a run once per source.
    pub(crate) fn reads(&self) -> impl Iterator<Item = RunId> + '_ {
        self.runs.iter().flat_map(|r| core::iter::once(r.run).chain(r.sources.iter().map(Source::run)))
    }

    /// The sub-ranges of `range` and the run owning each, in order, gaps where no layer reaches: the spans cover
    /// all of `range`. An instant `range` gives the owner of its tick.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the spans it builds are ordered.
    pub fn coverage(&self, range: TickSpan) -> Vec<Covered> {
        self.outline().coverage(range)
    }

    /// The runs owning some tick, each once, in order of their newest layer, newest first.
    pub fn current(&self) -> Vec<RunId> {
        self.outline().current().to_vec()
    }

    /// What is asked of it that reads no item: made once.
    pub(crate) fn outline(&self) -> &Arc<Outline> {
        self.outline.get_or_init(|| {
            let of = |r: &RunAt| OutlineRun {
                run: r.run,
                state: r.state,
                extent: r.extent(),
                has_record: r.record.is_some(),
            };
            let runs = self.runs.iter().map(of).collect();
            let backfills = self.runs.iter().flat_map(RunAt::backfills).collect();
            let layers = self.layers.iter().map(|l| l.run);
            Arc::new(Outline::new(self.clock, (runs, backfills), Arc::clone(&self.owned), layers))
        })
    }

    /// The opened runs it holds, a run once per source read from its files.
    pub(crate) fn opened(&self) -> impl Iterator<Item = (RunId, &Arc<RunIndex>)> {
        self.runs.iter().flat_map(|r| {
            let chains = r.sources.iter().filter_map(|s| match s {
                Source::Chain { run, index, .. } => Some((*run, index)),
                Source::Snap { .. } => None,
            });
            chains.chain(r.series.iter().map(|s| (r.run, &s.index)))
        })
    }

    /// About how many bytes it takes beside its opened runs, its records and its outline.
    pub(crate) fn held_bytes(&self) -> usize {
        size_of::<Self>()
            + of_list(&self.layers)
            + of_list(&self.runs)
            + self.runs.iter().map(RunAt::held_bytes).sum::<usize>()
            + size_of_val(&*self.gap_holes)
    }

    /// Push the holes of the run in `slot` over the ticks it owns within `range`: its state's where it gives no
    /// items, then the stretches a memory bound dropped of it.
    fn run_holes(&self, slot: usize, range: Option<TickSpan>, holes: &mut Vec<Hole>) {
        let r = self.runs.get(slot).expect("slots name the track's runs");
        let why = match r.state {
            TrackState::Present => None,
            TrackState::Partial { backfill, why } => Some((backfill, HoleWhy::Backfill(why))),
            TrackState::Missing(m) => Some((r.run, HoleWhy::Missing(m))),
            TrackState::Pruned => Some((r.run, HoleWhy::Pruned)),
        };
        for o in self.owned.iter().filter(|o| o.run == slot) {
            if let Some((run, why)) = why {
                let span = match range {
                    Some(q) => match o.span.intersect(q) {
                        Some(s) if !q.is_instant() || o.span.contains(q.start()) => Some(s),
                        _ => None,
                    },
                    None => Some(o.span),
                };
                if let Some(span) = span.filter(|s| !s.is_instant() || range.is_some_and(TickSpan::is_instant)) {
                    holes.push(Hole { layer: r.run, run, span, why });
                }
            }
            r.lost_holes(o.span, range, holes);
        }
    }

    /// The holes of `range` (all for None) known without reading a chunk, in order of start: where a layer's run
    /// gives no items by its state, where a memory bound dropped them, where it recorded nothing. A read adds the
    /// [Damaged](HoleWhy::Damaged) ones it finds ([Self::cursor]). An instant `range` gives those holding its tick.
    pub fn holes(&self, range: Option<TickSpan>) -> Vec<Hole> {
        let mut holes = Vec::new();
        for slot in 0..self.runs.len() {
            self.run_holes(slot, range, &mut holes);
        }
        for &(gap, run) in self.gap_holes.iter() {
            let span = match range {
                Some(q) => match gap.intersect(q) {
                    Some(s) if q.is_instant() && gap.contains(q.start()) => s,
                    Some(s) if !s.is_instant() => s,
                    _ => continue,
                },
                None => gap,
            };
            holes.push(Hole { layer: run, run, span, why: HoleWhy::Gap });
        }
        holes.sort_by_key(|h| h.span.start());
        holes
    }

    /// A read of the items overlapping `range` (all for None), each from the run owning its start, in order of
    /// start, then run, then ordinal; an instant `range` at `t` gives the items that contain `t`. Refused for a
    /// series track.
    pub fn cursor(self: &Arc<Self>, range: Option<TickSpan>) -> Result<Cursor, StoreError> {
        if let Some(number) = self.runs.iter().filter(|r| r.state.reads()).find_map(|r| r.series.as_ref().map(|s| s.number)) {
            return Err(StoreError::Refused(Refused::WrongKind { number }));
        }
        let mut streams: Vec<Box<dyn PartStream>> = Vec::new();
        let mut sources = Vec::new();
        for (slot, r) in self.runs.iter().enumerate().filter(|(_, r)| r.state.gives()) {
            for s in &r.sources {
                streams.push(s.stream(slot, range, Arc::clone(&self.owned), r.route().cloned()));
                sources.push((s.run(), r.run, r.gone_of(s.run())));
            }
        }
        let holes = self.holes(range);
        Ok(Cursor {
            track: Arc::clone(self),
            engine: Engine::new(streams, self.read_alloc_bytes_max),
            sources,
            holes: holes.into(),
            peeked: None,
            done: false,
        })
    }

    /// Tells `h` which items and holes its reads give: two tracks of one identity that tell the same give the same, but for what
    /// reads find bad ([Self::faults]). What changes in the store once the track is taken does not change what it tells.
    pub(crate) fn mark(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (self.clock, &self.owned, &self.gap_holes, self.runs.len()).hash(h);
        for r in &self.runs {
            (r.run, r.state, &r.evicted, &r.dropped, r.sources.len()).hash(h);
            let route = r.route().map(|m| (m.from(), m.to(), m.segments(), m.is_one_way()));
            route.hash(h);
            for s in &r.sources {
                s.mark(h);
            }
        }
    }

    /// Parts of its runs that reads found bad so far: it only grows while the track is held.
    pub(crate) fn faults(&self) -> u64 {
        self.runs.iter().flat_map(|r| &r.sources).map(Source::faults).sum()
    }

    /// Whether its items are samples, cells or levels, which no [cursor](Self::cursor) gives: a series, a grid or a bank in
    /// one of its runs.
    pub(crate) fn has_other_than_items(&self) -> bool {
        self.runs.iter().any(|r| r.state.reads() && (r.series.is_some() || r.apart.is_some()))
    }

    /// Whether one read over ticks `from..to` with what lies around them reads no more chunks than two reads around them.
    pub(crate) fn reads_over(&self, from: Tick, to: Tick) -> bool {
        let gives = self.runs.iter().filter(|r| r.state.gives());
        !gives
            .into_iter()
            .any(|r| r.route().is_some() || r.sources.iter().any(|s| s.starts_part_in(from.0, to.0)))
    }

    /// Every item and hole of `range` collected: a [Self::cursor] read to its end. For a bounded range; a read of a
    /// large track takes [Cursor::next_batch] steps.
    pub fn items(self: &Arc<Self>, range: Option<TickSpan>) -> Result<TimelineItems, StoreError> {
        self.cursor(range)?.collect()
    }

    /// The span of the items or samples the track shows: of each run, from its first to its last there is so far, within
    /// the ticks it owns. None when it shows none.
    ///
    /// The [reach](LayerView::reach) of a run says where it is put, for one being recorded every tick to come too. Where
    /// a newer run hides a run's last or first items, the span goes to where the newer one's ticks start or end.
    pub fn extent(&self) -> Option<TickSpan> {
        let held: Vec<Option<TickSpan>> = self.runs.iter().map(|r| r.held_extent().filter(|_| r.state.gives())).collect();
        let shown = |o: &Owned| held.get(o.run).copied().flatten()?.intersect(o.span).filter(|s| !s.is_instant());
        self.owned.iter().filter_map(shown).reduce(TickSpan::hull)
    }

    /// The most sealed chunks of one run whose starts share one tick, over the runs a read of this track takes: 1 or
    /// 2 for chunks that follow each other, more where a backfill run's chunks overlap. A read holds that many chunks
    /// there, and decodes some again when they take more than
    /// [StoreOptions::read_alloc_bytes_max](crate::StoreOptions::read_alloc_bytes_max); an application may offer
    /// [straighten](crate::Store::straighten) for a deep one.
    pub fn overlap_depth(&self) -> usize {
        self.runs
            .iter()
            .filter(|r| r.state.gives())
            .flat_map(|r| &r.sources)
            .map(Source::overlap_depth)
            .max()
            .unwrap_or(0)
    }

    /// The runs each layer's run is read from: itself and its backfill runs, by run, in the order of [Self::layers].
    pub(crate) fn source_runs(&self) -> Vec<(RunId, TrackState, Vec<RunId>)> {
        self.runs.iter().map(|r| (r.run, r.state, r.sources.iter().map(Source::run).collect())).collect()
    }

    pub(crate) fn run_at(&self, run: RunId) -> Option<&RunAt> {
        self.runs.iter().find(|r| r.run == run)
    }

    /// Where layer `run` lies on the track's clock when its run counts the track on another clock (TL-263): its route;
    /// None for a layer on the track's own clock and a run that is no layer of it.
    pub fn place(&self, run: RunId) -> Option<crate::LayerPlace> {
        self.run_at(run)?.route().map(|m| crate::LayerPlace::new(Arc::clone(m)))
    }

    /// The runs it reads, in slot order: what [Owned::run] counts.
    pub(crate) fn runs(&self) -> &[RunAt] {
        &self.runs
    }

    /// The owner of every tick, sorted.
    pub(crate) fn owned(&self) -> &[Owned] {
        &self.owned
    }

    /// The owner of every tick with the extent of each run in `extents` taken instead of the one it had when the
    /// track was built: for a layer reaching its run's extent, of a run read on since.
    pub(crate) fn owned_with(&self, extents: &[(RunId, Option<TickSpan>)]) -> Vec<Owned> {
        let mut reaches = Vec::with_capacity(self.layers.len());
        for l in &self.layers {
            let Some(slot) = self.runs.iter().position(|r| r.run == l.run) else {
                continue;
            };
            let Some(r) = self.runs.get(slot) else { continue };
            let extent = extents.iter().find(|(run, _)| *run == r.run).map_or_else(|| r.extent(), |(_, e)| *e);
            push_reach(&mut reaches, layer_reach(l.range, r, self.clock, extent).1, slot, &r.gaps_on(self.clock));
        }
        owners(&reaches)
    }
}

/// A read of a [TimelineTrack], see [TimelineTrack::cursor]. It holds the track, and so its runs, while it lives.
pub struct Cursor {
    track: Arc<TimelineTrack>,
    engine: Engine<Box<dyn PartStream>>,
    /// Each stream's run and its layer's run, and the numbers of its items that are gone
    sources: Vec<(RunId, RunId, Gone)>,
    /// Holes of missing and partial layers, by start, each handed out before the first item starting after it
    holes: std::collections::VecDeque<Hole>,
    /// What the engine gave and is not handed out yet
    peeked: Option<Out>,
    /// The engine gave everything
    done: bool,
}

impl core::fmt::Debug for Cursor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Cursor").field("sources", &self.sources).finish_non_exhaustive()
    }
}

impl Cursor {
    /// The next items and holes in order of start, at most about `max` of both together; None once the read is done.
    /// A part that fails to load ends the batch: what was found before it comes first, and the next call tries it
    /// again and gives the error when it fails again. A read whose parts came out of order gives that error from
    /// then on ([Refused::PartsOutOfOrder]).
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: every stream names a source.
    pub fn next_batch(&mut self, max: NonZeroUsize) -> Result<Option<Batch>, StoreError> {
        let mut b = Batch::default();
        while b.items.len() + b.holes.len() < max.get() {
            if self.peeked.is_none() && !self.done {
                match self.engine.next() {
                    Ok(Some(o)) => self.peeked = Some(o),
                    Ok(None) => self.done = true,
                    Err(e) if b.items.is_empty() && b.holes.is_empty() => return Err(e),
                    Err(_) => break,
                }
            }
            let next = match &self.peeked {
                Some(Out::Item { item, .. }) => Some(item.start),
                Some(Out::Damaged { spans, .. }) => Some(spans.first().map_or(i64::MIN, |s| s.start().0)),
                None => None,
            };
            if let Some(h) = self.holes.front()
                && next.is_none_or(|n| h.span.start().0 <= n)
            {
                b.holes.extend(self.holes.pop_front());
                continue;
            }
            match self.peeked.take() {
                Some(Out::Item { source, item, open, own }) => {
                    let (run, layer, gone) = self.sources.get(source).expect("streams name sources");
                    if open.is_none() && gone.has(item.ordinal) {
                        continue;
                    }
                    let (run, layer) = (*run, *layer);
                    let track = self.track.id;
                    let name = match open {
                        None => ItemName::Sealed(ItemRef { run, track, ordinal: item.ordinal }),
                        Some(open) => {
                            let own = own.unwrap_or((item.start, item.end));
                            ItemName::Provisional(ProvisionalItem::new(run, track, own, &item, &open))
                        }
                    };
                    let EventItem { start, end, flags, payload, suspect, .. } = item;
                    b.items.push(TimelineItem { name, layer, start, end, flags, payload, suspect });
                }
                Some(Out::Damaged { source, spans, damage }) => {
                    let (run, layer, _) = *self.sources.get(source).expect("streams name sources");
                    b.holes
                        .extend(spans.into_iter().map(|span| Hole { layer, run, span, why: HoleWhy::Damaged(damage) }));
                }
                None => break,
            }
        }
        Ok((!b.items.is_empty() || !b.holes.is_empty()).then_some(b))
    }

    /// Every item and hole left, collected.
    pub fn collect(mut self) -> Result<TimelineItems, StoreError> {
        let mut all = Batch::default();
        let step = const { NonZeroUsize::new(4096).expect("not zero") };
        while let Some(b) = self.next_batch(step)? {
            all.items.extend(b.items);
            all.holes.extend(b.holes);
        }
        Ok(all)
    }

    /// What this read decoded and held so far: about one chunk per source when chunks don't overlap, at most about
    /// [StoreOptions::read_alloc_bytes_max](crate::StoreOptions::read_alloc_bytes_max) bytes when they do.
    pub fn stats(&self) -> ReadStats {
        self.engine.stats()
    }
}

/// Every track's layers merged on read, of one moment of the project; see the [module docs](self).
pub struct Timeline {
    inner: Hidden<Arc<Inner>>,
    layers: Arc<LaneLayers>,
    built: Mutex<BTreeMap<LaneTrack, Arc<TimelineTrack>>>,
    /// The runs this timeline opened: each is checked against its files once per timeline, not once per track
    opened: Mutex<BTreeMap<RunId, Arc<RunIndex>>>,
    /// The clock graph routing layers on another clock to their track's, made when a track first needs it; None for
    /// a timeline that routes none
    graph: Option<OnceLock<Arc<ClockGraph>>>,
    /// The names of the runs' clocks, as of the first run read
    names: OnceLock<Arc<ClockNames>>,
    /// The tracks the store keeps of this state of the project; not held, so a run they alone read can be let go of
    kept: Weak<KeptTracks>,
}

impl core::fmt::Debug for Timeline {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Timeline").field("tracks", &self.layers.len()).finish_non_exhaustive()
    }
}

impl Timeline {
    /// The timeline of `inner` as of now, the layers of each project in `apart` kept apart.
    pub(crate) fn now(inner: &Arc<Inner>, apart: &crate::Apart) -> Self {
        let (layers, tracks) = inner.kept_layers(apart);
        Self::new(Arc::clone(inner), layers).keeping(&tracks)
    }

    pub(crate) fn new(inner: Arc<Inner>, layers: Arc<LaneLayers>) -> Self {
        let marks = inner.marks();
        Self {
            inner: inner.into(),
            layers,
            built: Mutex::new(marks.lock("timeline.built"), Default::default()),
            opened: Mutex::new(marks.lock("timeline.opened"), Default::default()),
            graph: Some(OnceLock::new()),
            names: OnceLock::new(),
            kept: Weak::new(),
        }
    }

    /// This timeline taking its settled tracks from `kept`, and leaving there those it builds.
    pub(crate) fn keeping(mut self, kept: &Arc<KeptTracks>) -> Self {
        self.kept = Arc::downgrade(kept);
        self
    }

    /// A timeline whose layers on another clock than their track's are [Missing::OtherClock], routes or not, each clock
    /// under its key: what the clock graph reads map tracks through.
    pub(crate) fn without_routes(inner: Arc<Inner>, layers: Arc<LaneLayers>) -> Self {
        Self { graph: None, ..Self::new(inner, layers) }
    }

    /// What the runs' clocks go by; every one by its key for a timeline that routes none.
    pub(crate) fn names(&self) -> &Arc<ClockNames> {
        self.names.get_or_init(|| {
            if self.graph.is_some() {
                self.inner.clock_names()
            } else {
                Arc::default()
            }
        })
    }

    /// The clock graph; None for a timeline that routes none.
    fn graph(&self) -> Result<Option<&Arc<ClockGraph>>, StoreError> {
        let Some(cell) = &self.graph else { return Ok(None) };
        if let Some(g) = cell.get() {
            return Ok(Some(g));
        }
        let g = Arc::new(self.inner.clock_graph()?);
        Ok(Some(cell.get_or_init(|| g)))
    }

    /// The two-way map from clock `from` to clock `to` for the data of run `run` ([ClockGraph::route_for]); None without
    /// one, or for a timeline that routes none.
    pub(crate) fn route(&self, run: RunId, from: ClockKey, to: ClockKey) -> Result<Option<Arc<ClockMap>>, StoreError> {
        let Some(graph) = self.graph()? else { return Ok(None) };
        Ok(graph.route_for(run, from, to).ok().map(|r| r.map).filter(|m| !m.is_one_way()).map(Arc::new))
    }

    /// The routes to clock `clock` of each run's clocks that differ: its track's, its covered range's, the ranges of
    /// its layers in `layers` (by slot `slots`), and what a missing run covered when nothing on `clock`.
    fn add_routes(&self, runs: &mut [RunAt], layers: &[Layer], slots: &[usize], clock: ClockKey) -> Result<(), StoreError> {
        // runs without maps of their own share a clock's route
        let mut found: BTreeMap<(Option<RunId>, ClockKey), Option<Arc<ClockMap>>> = BTreeMap::new();
        // the other clocks of each run's ranges, gathered in one pass over the layers
        let mut ranges: Vec<Vec<ClockKey>> = vec![Vec::new(); runs.len()];
        for (l, slot) in layers.iter().zip(slots) {
            if let Some(c) = l.range.map(|c| c.clock).filter(|c| *c != clock)
                && let Some(of) = ranges.get_mut(*slot)
            {
                of.push(c);
            }
        }
        for (r, ranges) in runs.iter_mut().zip(ranges) {
            let covers = r.record.as_ref().and_then(|rec| rec.covers).map(|c| c.clock);
            let recorded = if r.recorded.iter().any(|s| s.clock == clock) {
                Vec::new()
            } else {
                r.recorded.clone()
            };
            let mut want: Vec<ClockKey> = r.clock.into_iter().chain(covers).chain(ranges).chain(recorded.iter().map(|s| s.clock)).collect();
            want.sort_unstable();
            want.dedup();
            for c in want.into_iter().filter(|c| *c != clock) {
                let by = self.graph()?.is_some_and(|g| g.has_own_maps(r.run)).then_some(r.run);
                let map = if let Some(m) = found.get(&(by, c)) {
                    m.clone()
                } else {
                    let m = self.route(r.run, c, clock)?;
                    found.insert((by, c), m.clone());
                    m
                };
                if let Some(m) = map {
                    r.routes.push((c, m));
                }
            }
        }
        Ok(())
    }

    /// The store it reads.
    pub(crate) fn store(&self) -> &Arc<Inner> {
        &self.inner
    }

    /// The tracks with a current pointer in the part of the projects not kept apart, in order of id.
    pub fn tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.lanes().filter(|l| l.project.is_none()).map(|l| l.track)
    }

    /// The parts of tracks with a current pointer, in order of track, then project: one per track when no project is
    /// kept apart.
    pub fn lanes(&self) -> impl Iterator<Item = LaneTrack> + '_ {
        self.layers.iter().filter(|(_, l)| !l.is_empty()).map(|(t, _)| *t)
    }

    /// The layers of `track` as the puts gave them, oldest first, in the part of the projects not kept apart; empty
    /// when it has none.
    pub fn layers(&self, track: TrackId) -> &[Layer] {
        self.lane_layers(LaneTrack::of(track))
    }

    /// The layers of part `lane` of a track, oldest first; empty when it has none.
    pub fn lane_layers(&self, lane: LaneTrack) -> &[Layer] {
        self.layers.get(&lane).map_or(&[], |l| l.as_slice())
    }

    /// Track `track` as its layers give it, in the part of the projects not kept apart ([Self::lane]).
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the built tracks (a poisoned lock).
    pub fn track(&self, track: TrackId) -> Result<Arc<TimelineTrack>, StoreError> {
        self.lane(LaneTrack::of(track))
    }

    /// Part `lane` of a track as its layers give it; one with no pointer has no layers and covers nothing. Built once
    /// per timeline, its runs read then; no lock a writer or another reader takes is held while files are read.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the built tracks (a poisoned lock).
    pub fn lane(&self, lane: LaneTrack) -> Result<Arc<TimelineTrack>, StoreError> {
        if let Some(t) = self.built.held("no panic holds the built tracks").get(&lane) {
            return Ok(Arc::clone(t));
        }
        let kept = self.kept.upgrade();
        let t = if let Some(t) = kept.as_ref().and_then(|k| k.get(lane)) {
            t
        } else {
            // a run whose bytes are away is no missing one, and a track made without it is not kept
            let t = Arc::new(whole(|| self.build(lane, self.lane_layers(lane)))?);
            if let Some(k) = kept.filter(|_| self.is_settled(&t)) {
                self.inner.lock_readers().keep_track(&k, lane, &t);
            }
            t
        };
        let mut built = self.built.held("no panic holds the built tracks");
        Ok(Arc::clone(built.entry(lane).or_insert(t)))
    }

    /// The outline of `track` in the part of the projects not kept apart: as the store keeps it, else of the track
    /// ([Self::track]).
    pub(crate) fn outline(&self, track: TrackId) -> Result<Arc<Outline>, StoreError> {
        let lane = LaneTrack::of(track);
        if let Some(outline) = self.kept.upgrade().and_then(|k| k.outline(lane)) {
            return Ok(outline);
        }
        Ok(Arc::clone(self.lane(lane)?.outline()))
    }

    /// Where run `run` of `track` lies on the track's clock when it counts the track on another clock (TL-263): its
    /// route, for a layer ([TimelineTrack::place]) and for a run the track's layers hide alike. None for a run on the
    /// track's clock, a track without one, and a run whose clock has no two-way route to it.
    ///
    /// # Errors
    ///
    /// The clock graph did not read.
    pub fn place(&self, track: &TimelineTrack, run: RunId) -> Result<Option<crate::LayerPlace>, StoreError> {
        if let Some(p) = track.place(run) {
            return Ok(Some(p));
        }
        let (Some(to), Some(from)) = (track.clock, self.inner.track_clock(run, track.id)) else {
            return Ok(None);
        };
        if from == to {
            return Ok(None);
        }
        Ok(self.route(run, from, to)?.map(crate::LayerPlace::new))
    }

    /// The sub-ranges of `range` on `track` and the run owning each ([TimelineTrack::coverage]).
    pub fn coverage(&self, track: TrackId, range: TickSpan) -> Result<Vec<Covered>, StoreError> {
        Ok(self.track(track)?.coverage(range))
    }

    /// Whether `track` reads the same until the project's next entry: each run it reads is closed in the project's
    /// file, whole, and on the track's clock. A map track another clock is routed through may grow with no entry.
    fn is_settled(&self, track: &TimelineTrack) -> bool {
        self.is_in_file(track.id)
            && track.runs.iter().all(RunAt::is_settled)
            && track.layers.iter().all(|l| l.range.is_none_or(|r| Some(r.clock) == track.clock))
            && track.reads().all(|id| self.is_closed(id))
    }

    /// Whether `track` has its data in the project's files.
    fn is_in_file(&self, track: TrackId) -> bool {
        let project = self.inner.project.inner();
        project.path().is_some() && !project.memory_tracks().runs_by_track().contains_key(&track)
    }

    /// Whether run `id` is closed in the project's file, and nobody writes it.
    fn is_closed(&self, id: RunId) -> bool {
        self.inner.live_of(id).is_none()
            && self.inner.followed_of(id).is_none()
            && self.inner.unsaved_store(id).is_none()
            && self.inner.with_run_state(id, eventfull_core::RunState::is_closed).unwrap_or(false)
    }

    /// The store's kept tracks, where run `at` gives `track` the same until the project's next entry.
    fn keeping_of(&self, at: &RunAt, track: TrackId) -> Option<Arc<KeptTracks>> {
        let runs = || std::iter::once(at.run).chain(at.sources.iter().map(Source::run));
        let is_settled = at.is_settled() && self.is_in_file(track) && runs().all(|id| self.is_closed(id));
        self.kept.upgrade().filter(|_| is_settled)
    }

    fn build(&self, lane: LaneTrack, layers: &[Layer]) -> Result<TimelineTrack, StoreError> {
        let track = lane.track;
        // a layer's range counts the clock that its run defines
        let named = |l: &Layer| Layer { range: l.range.map(|r| self.names().span(l.run, r)), ..l.clone() };
        let layers: &[Layer] = &layers.iter().map(named).collect::<Vec<_>>();
        let mut runs: Vec<RunAt> = Vec::new();
        let mut slot_of: BTreeMap<RunId, usize> = BTreeMap::new();
        let mut slots = Vec::with_capacity(layers.len());
        for l in layers {
            let slot = if let Some(i) = slot_of.get(&l.run) {
                *i
            } else {
                runs.push(self.run_or_away(l.run, track)?);
                slot_of.insert(l.run, runs.len() - 1);
                runs.len() - 1
            };
            slots.push(slot);
        }
        let clock = track_clock(&runs, &slots);
        if let Some(k) = clock {
            self.add_routes(&mut runs, layers, &slots, k)?;
        }
        check_clocks(&mut runs, clock);
        runs.iter_mut().for_each(RunAt::place);
        check_shapes(&mut runs, &slots);
        let mut views = Vec::with_capacity(layers.len());
        let mut reaches = Vec::with_capacity(layers.len());
        let mut gapped = Vec::new();
        for (l, slot) in layers.iter().zip(&slots) {
            let r = runs.get(*slot).expect("slots name runs");
            let (state, reach) = layer_reach(l.range, r, clock, r.extent());
            views.push(LayerView {
                run: l.run,
                range: l.range,
                put: l.put(),
                concurrent: l.concurrent,
                state,
                reach,
            });
            let gaps = r.gaps_on(clock);
            push_reach(&mut reaches, reach, *slot, &gaps);
            if let Some(reach) = reach {
                let ranged = l.range.is_some() || r.is_covered();
                gapped.extend(r.gaps_in(clock, reach, ranged).into_iter().map(|span| Owned { span, run: *slot }));
            }
        }
        let owned: Arc<[Owned]> = owners(&reaches).into();
        let gap_holes = unowned(gapped, &owned)
            .into_iter()
            .map(|o| (o.span, runs.get(o.run).expect("slots name runs").run))
            .collect();
        Ok(TimelineTrack {
            id: track,
            project: lane.project,
            clock,
            layers: views,
            gap_holes,
            owned,
            runs,
            read_alloc_bytes_max: self.inner.options.read_alloc_bytes_max,
            outline: OnceLock::new(),
        })
    }

    /// Run `run` alone as a track of its own: every tick its, its backfill runs with it; what a join reads.
    pub(crate) fn run_track(&self, run: RunId, track: TrackId) -> Result<Arc<TimelineTrack>, StoreError> {
        let r = whole(|| self.run_at(run, track))?;
        let mut runs = vec![r];
        let clock = track_clock(&runs, &[0]);
        check_clocks(&mut runs, clock);
        let state = runs.first().map_or(TrackState::Missing(Missing::Gone), |r| r.state);
        let owned: Arc<[Owned]> = vec![Owned { span: every_tick(), run: 0 }].into();
        let layers = vec![LayerView {
            run,
            range: None,
            put: None,
            concurrent: false,
            state,
            reach: Some(every_tick()),
        }];
        Ok(Arc::new(TimelineTrack {
            id: track,
            project: None,
            clock,
            layers,
            owned,
            gap_holes: Arc::from([]),
            runs,
            read_alloc_bytes_max: self.inner.options.read_alloc_bytes_max,
            outline: OnceLock::new(),
        }))
    }

    /// Run `run` alone as a track of its own ([Self::run_track]), the stretches it recorded nothing over told as holes.
    pub(crate) fn pinned_track(&self, run: RunId, track: TrackId) -> Result<Arc<TimelineTrack>, StoreError> {
        let mut t = self.run_track(run, track)?;
        let gaps: Vec<TickSpan> = t.runs.iter().flat_map(|r| r.gaps_in(t.clock, every_tick(), false)).collect();
        if !gaps.is_empty() {
            let t = Arc::get_mut(&mut t).expect("a track just made is held once");
            t.gap_holes = gaps.into_iter().map(|g| (g, run)).collect();
        }
        Ok(t)
    }

    /// The holes of run `run` alone on `track` its entries say, ticks of the run's clock, in order: where it recorded
    /// nothing, a state's value unknown there ([HoleWhy::Gap]), and where its items were dropped. For a
    /// track no put shows, whose [TimelineTrack::holes] there are none.
    pub fn run_holes(&self, run: RunId, track: TrackId) -> Result<Vec<Hole>, StoreError> {
        let at = self.run_at(run, track)?;
        let gaps = at.gaps_in(at.clock, every_tick(), false).into_iter();
        let mut holes: Vec<Hole> = gaps.map(|span| Hole { layer: run, run, span, why: HoleWhy::Gap }).collect();
        at.lost_holes(every_tick(), None, &mut holes);
        holes.sort_by_key(|h| h.span.start());
        Ok(holes)
    }

    /// The span run `run`'s items of `track` take, on the track's clock; None for a track without items.
    ///
    /// # Errors
    ///
    /// The run does not read.
    pub fn run_extent(&self, run: RunId, track: TrackId) -> Result<Option<ClockSpan>, StoreError> {
        if let Some(Taken(extent)) = self.kept.upgrade().and_then(|k| k.extent(run, track)) {
            return Ok(extent);
        }
        let at = self.run_at(run, track)?;
        let extent = at.clock.zip(at.extent()).map(|(clock, span)| ClockSpan { clock, span });
        if let Some(kept) = self.keeping_of(&at, track) {
            self.inner.lock_readers().timelines.put_extent(&kept, ((run, track), &at.backfills()), extent);
        }
        Ok(extent)
    }

    /// The items of `track` run `run` and its backfill runs hold for good: the sealed ones, of a state track its puts.
    /// None when not all of them can be read.
    pub(crate) fn kept_items(&self, run: RunId, track: TrackId) -> Result<Option<u64>, StoreError> {
        if let Some(items) = self.kept.upgrade().and_then(|k| k.items(run, track)) {
            return Ok(Some(items));
        }
        let at = self.run_at(run, track)?;
        let items = self.items_of(&at, track)?;
        if let Some(items) = items
            && let Some(kept) = self.keeping_of(&at, track)
        {
            self.inner.lock_readers().timelines.put_items(&kept, ((run, track), &at.backfills()), items);
        }
        Ok(items)
    }

    /// [Self::kept_items] of `track` in the run read as `at`.
    fn items_of(&self, at: &RunAt, track: TrackId) -> Result<Option<u64>, StoreError> {
        match at.state {
            TrackState::Missing(Missing::NoTrack) => return Ok(Some(0)),
            TrackState::Missing(_) | TrackState::Partial { .. } => return Ok(None),
            _ => {}
        }
        // a series or grid is read from the run's chain, and has no backfill run
        if at.sources.is_empty() {
            return self.run_index(at.run)?.sealed_items(track).map(Some);
        }
        let mut items = 0u64;
        for s in &at.sources {
            items = items.saturating_add(s.kept_items()?);
        }
        Ok(Some(items))
    }

    /// [Self::run_at], or inside [RunOpener::read](crate::RunOpener::read) a run that gives nothing yet where it is still
    /// being opened or its bytes are away: the other runs of the track do not wait for it.
    fn run_or_away(&self, run: RunId, track: TrackId) -> Result<RunAt, StoreError> {
        if crate::RunOpener::of(&self.inner).is_none() {
            return self.run_at(run, track);
        }
        let (at, away) = apart(|| self.run_at(run, track));
        let Some(why) = away else { return at };
        let mut missing = RunAt::missing(run, Missing::Away(why));
        // what is known of it says where its hole lies
        missing.record = at.ok().and_then(|at| at.record);
        Ok(missing)
    }

    /// Run `run` as a layer of `track` reads it, with its backfill runs.
    pub(crate) fn run_at(&self, run: RunId, track: TrackId) -> Result<RunAt, StoreError> {
        if !self.inner.holds(run) || self.inner.run_state(run).is_some_and(|r| r.hidden || r.removed) {
            let mut at = RunAt::missing(run, Missing::Gone);
            let recorded = self.inner.project.inner().with_model(|m| m.recorded_extents(run));
            at.recorded = recorded.into_iter().map(|s| self.names().span(run, s)).collect();
            return Ok(at);
        }
        let said = |r: &eventfull_core::RunState| {
            (r.gaps.get(&track).cloned().unwrap_or_default(), r.open_gaps.get(&track).copied(), r.is_closed())
        };
        let (gaps, open_gap, closed) = self.inner.with_run_state(run, said).unwrap_or_default();
        let mut at = RunAt {
            run,
            state: TrackState::Present,
            sources: Vec::new(),
            series: None,
            apart: None,
            clock: None,
            record: None,
            gaps,
            open_gap: None,
            evicted: self.inner.evicted(run, track),
            dropped: Vec::new(),
            covers_gaps: Vec::new(),
            recorded: Vec::new(),
            routes: Vec::new(),
        };
        if let Some(live) = self.inner.live_of(run) {
            // a run written here: its backfill runs ride inside it, snapshotted now, this track only
            at.record = self.inner.record_of(run);
            let mut l = Some(live);
            // the last run of the chain written here, and its record
            let (mut last, mut record) = (run, at.record.clone());
            while let Some(r) = l {
                if r.run != run {
                    record = record.map(|rec| Arc::new(backfill_run(&rec, last)));
                    last = r.run;
                }
                if let Some(t) = r.track_snapshot(track) {
                    at.clock = at.clock.or(t.clock);
                    at.sources.push(Source::Snap { run: r.run, track: t, cache: Arc::clone(&self.inner.cache) });
                }
                l = r.backfill();
            }
            // a reopened run takes its backfill run again only at its first late item: until then it is read closed
            if let Some(record) = record {
                self.add_backfills_after(&mut at, track, (last, &record))?;
            }
            if at.sources.is_empty()
                && let Ok(index) = self.run_index(run)
            {
                // a series track: from its chain, its open frames after its chunks (Inner::run_index)
                Self::add_source(&mut at, run, track, &index);
                // a bank's open changes too, up to where its writer said that every change is in
                if let Some(open) = self.inner.live_of(run).and_then(|l| l.bank_ticks(track)) {
                    at.apart = Some(at.apart.map_or(open, |sealed| sealed.hull(open)));
                }
            }
        } else {
            let index = match self.run_index_for(run, Need::Track(track)) {
                Ok(i) => i,
                // a run of another format is no hole: its data is there, this build doesn't read it
                Err(StoreError::Runs(e)) if e.is_other_format() => return Err(StoreError::Runs(e)),
                Err(_) => return Ok(RunAt::missing(run, Missing::Unreadable)),
            };
            at.record = run_of(&index.reader).map(|r| self.inner.learn_record(run, r));
            match self.inner.followed_of(run).and_then(|f| f.tracks.get(&track).cloned()) {
                // a run another process writes: its events tracks as last read, its series from the file
                Some(t) => {
                    at.clock = at.clock.or(t.clock);
                    at.sources.push(Source::Snap { run, track: t, cache: Arc::clone(&self.inner.cache) });
                }
                None => Self::add_source(&mut at, run, track, &index),
            }
            self.add_backfills(&mut at, track)?;
        }
        // after the sources: an entry comes before its bytes go, so whatever a source lacks is in a hole by now. What it still
        // has of one is left out by its numbers
        let runs: BTreeSet<RunId> = at.sources.iter().map(Source::run).chain([run]).collect();
        for r in runs {
            at.dropped.extend(self.inner.dropped_by_rules(r, track).into_iter().map(|h| (r, h)));
        }
        // a track the run's entries name and no block defines holds no data: present and empty
        // a memory-only track whose every piece was dropped holds its evicted hole still
        let added = || self.inner.run_state(run).is_some_and(|r| r.tracks.contains(&track)) || at.lost().next().is_some();
        if at.sources.is_empty() && at.series.is_none() && at.apart.is_none() && at.state.gives() && !added() {
            at.state = TrackState::Missing(Missing::NoTrack);
        }
        if let Some(from) = open_gap {
            at.take_open_gap(from, |at| {
                let ends = self.run_index(run).ok().filter(|_| closed)?.reader.ends().ok()?;
                ends.get(&at.clock?).map(|last| last.0.saturating_add(1))
            });
        }
        // covered parts that break their rules: the record doesn't say what the run covers
        match at.record.as_ref().map(|r| r.covers_gaps()).transpose() {
            Ok(gaps) => at.covers_gaps = gaps.unwrap_or_default(),
            Err(_) => at.state = TrackState::Missing(Missing::Unreadable),
        }
        // last: what is above asks the run's files by its keys
        at.clock = at.clock.map(|key| self.names().name(run, key));
        if let Some(record) = at.record.as_mut()
            && let Some(covers) = record.covers
        {
            let named = self.names().span(run, covers);
            if named != covers {
                Arc::make_mut(record).covers = Some(named);
            }
        }
        Ok(at)
    }

    /// The backfill runs of `at`'s run, by the ids their records give: each one the project holds
    /// is read, or makes the layer partial. A run under such an id whose files don't note it as the backfill run of
    /// the one before ends the list.
    fn add_backfills(&self, at: &mut RunAt, track: TrackId) -> Result<(), StoreError> {
        let Some(record) = at.record.clone() else { return Ok(()) };
        self.add_backfills_after(at, track, (at.run, &record))
    }

    /// [Self::add_backfills] from run `after` of `at`'s chain, of record `record`, on: those of its backfill runs this
    /// process doesn't write.
    fn add_backfills_after(&self, at: &mut RunAt, track: TrackId, (after, record): (RunId, &RunRecordOwned)) -> Result<(), StoreError> {
        let mut parent = after;
        for id in backfill_ids(after, record) {
            if self.inner.live_of(id).is_some() {
                break;
            }
            let Some(state) = self.inner.run_state(id) else { break };
            if state.hidden || state.removed {
                at.state = TrackState::Partial { backfill: id, why: Missing::Gone };
                return Ok(());
            }
            let index = match self.run_index_for(id, Need::Track(track)) {
                Ok(index) => index,
                Err(StoreError::Runs(e)) if e.is_other_format() => return Err(StoreError::Runs(e)),
                Err(_) => {
                    at.state = TrackState::Partial { backfill: id, why: Missing::Unreadable };
                    return Ok(());
                }
            };
            // a run made by a producer under the derived id is not a backfill run: the store's note says which is
            if backfill_of(&index.reader) != Some(parent) {
                break;
            }
            Self::add_source(at, id, track, &index);
            parent = id;
        }
        Ok(())
    }

    /// Add run `id`'s source of `track` to `at`: its snapshot while it is followed, else its files. A track pruned in
    /// the layer's run makes the layer [TrackState::Pruned], its chain read for its reach and summaries; one pruned
    /// in a backfill run makes it partial.
    fn add_source(at: &mut RunAt, id: RunId, track: TrackId, index: &Arc<RunIndex>) {
        if !index.reader.pruned.contains(&track) {
            return Self::add_chain(at, id, track, index);
        }
        if id != at.run {
            at.state = TrackState::Partial { backfill: id, why: Missing::Pruned };
            return;
        }
        Self::add_chain(at, id, track, index);
        if at.state == TrackState::Present {
            at.state = TrackState::Pruned;
        }
    }

    /// [Self::add_source] of a chain as it reads.
    fn add_chain(at: &mut RunAt, id: RunId, track: TrackId, index: &Arc<RunIndex>) {
        // the stream file the run's description names for the track: gone, or there and not read
        let stream = eventfull_core::ChainRef::Stream(track);
        // a backfill run that gives nothing leaves the run's own items
        let is_backfill = id != at.run;
        let nothing = |why| {
            if is_backfill {
                TrackState::Partial { backfill: id, why }
            } else {
                TrackState::Missing(why)
            }
        };
        if index.reader.missing.contains(&stream) {
            at.state = nothing(Missing::Gone);
            return;
        }
        if index.reader.failed.iter().any(|(c, _)| *c == stream) {
            at.state = nothing(Missing::Unreadable);
            return;
        }
        let chain = index.reader.chain_of(track);
        let Some(def) = chain.described().track_by_id(track) else {
            if chain.has_chunks(track) {
                let Ok(order) = index.order(track) else {
                    at.state = nothing(Missing::Unreadable);
                    return;
                };
                at.sources.push(Source::Chain {
                    run: id,
                    index: Arc::clone(index),
                    track,
                    order,
                    unsealed: None,
                    suspect: Arc::from([]),
                    state: None,
                });
            }
            return;
        };
        at.clock = at.clock.or_else(|| chain.described().clocks.get(&def.clock.get()).map(eventfull_time::Clock::key));
        if crate::describe::is_grid(def) {
            // a grid has no series timeline: its index gives its extent, the first step's tick to the last's
            match chain.grid_index(track) {
                Ok(g) => at.apart = g.ticks().and_then(|(a, b)| TickSpan::new(Tick(a), Tick(b.saturating_add(1)))),
                Err(_) => at.state = TrackState::Missing(Missing::Unreadable),
            }
            return;
        }
        if let TrackKindOwned::Levels(_) = def.kind {
            // a bank's changes are of its signals, read signal by signal: its chunks give its extent, quiet ones too
            match chain.levels_ticks(track) {
                Ok(span) => at.apart = span,
                Err(_) => at.state = TrackState::Missing(Missing::Unreadable),
            }
            return;
        }
        if matches!(def.kind, TrackKindOwned::Series(_)) {
            // a series has no backfill run: its layer's run gives it, from its chain, kept open
            if at.series.is_none() {
                match SeriesAt::of(index, track, def) {
                    Some(series) => at.series = Some(series),
                    None => at.state = TrackState::Missing(Missing::Unreadable),
                }
            }
            return;
        }
        // a state track's items are puts, in no chunk: they read as an open part, each payload when a read reaches it
        let (unsealed, suspect, state) = match chain.state_part(track) {
            Ok(Some(part)) => (None, Arc::from(part.suspect.as_slice()), Some(Arc::new(part))),
            Ok(None) => (chain.unsealed(track).map(|(first, o)| (first, Arc::new(o))), Arc::from([]), None),
            Err(_) => {
                at.state = nothing(Missing::Unreadable);
                return;
            }
        };
        let Ok(order) = index.order(track) else {
            at.state = nothing(Missing::Unreadable);
            return;
        };
        at.sources.push(Source::Chain {
            run: id,
            index: Arc::clone(index),
            track,
            order,
            unsealed,
            suspect,
            state,
        });
    }

    pub(crate) fn inner(&self) -> &Inner {
        &self.inner
    }

    /// Run `id`'s files opened, as this timeline first opened them ([Inner::run_index]).
    fn run_index(&self, id: RunId) -> Result<Arc<RunIndex>, StoreError> {
        self.run_index_for(id, Need::All)
    }

    /// [Self::run_index], opened at least as far as `need` asks.
    fn run_index_for(&self, id: RunId, need: Need) -> Result<Arc<RunIndex>, StoreError> {
        if let Some(i) = self.opened.held("no panic holds the opened runs").get(&id).filter(|i| i.serves(need)) {
            return Ok(Arc::clone(i));
        }
        let index = self.inner.run_index_for(id, need)?;
        let mut opened = self.opened.held("no panic holds the opened runs");
        let kept = opened.entry(id).or_insert_with(|| Arc::clone(&index));
        // one opened less far gives way
        if !kept.serves(need) {
            *kept = index;
        }
        Ok(Arc::clone(kept))
    }
}

/// The clock of the track: of the newest run giving items whose track names a known clock.
fn track_clock(runs: &[RunAt], slots: &[usize]) -> Option<ClockKey> {
    slots.iter().rev().filter_map(|s| runs.get(*s)).filter(|r| r.state.gives()).find_map(|r| r.clock)
}

/// Mark the runs whose clock the track's `clock` can't take: a run giving items with no known clock is
/// [Missing::UnknownClock], one on another clock with no route to it [Missing::OtherClock]. A run whose files hold no
/// data of the track (its manifest lists it, no piece defines it) gives no items and needs no clock.
fn check_clocks(runs: &mut [RunAt], clock: Option<ClockKey>) {
    let gives = |r: &RunAt| r.state.gives() && (r.clock.is_some() || !r.sources.is_empty() || r.series.is_some() || r.apart.is_some());
    for r in runs.iter_mut().filter(|r| gives(r)) {
        match (r.clock, clock) {
            (None, _) => r.state = TrackState::Missing(Missing::UnknownClock),
            (Some(c), Some(k)) if c != k && r.map_from(c).is_none() => {
                r.state = TrackState::Missing(Missing::OtherClock { clock: c });
            }
            _ => {}
        }
    }
}

/// The shape of the series of the newest run giving one: a series run of another shape is [Missing::OtherShape].
fn check_shapes(runs: &mut [RunAt], slots: &[usize]) {
    let newest = slots
        .iter()
        .rev()
        .filter_map(|s| runs.get(*s))
        .filter(|r| r.state.gives())
        .find_map(|r| r.series.as_ref());
    let Some(shape) = newest.map(|s| s.shape) else { return };
    for r in runs.iter_mut().filter(|r| r.state.gives()) {
        if r.series.as_ref().is_some_and(|s| s.shape != shape) {
            r.state = TrackState::Missing(Missing::OtherShape);
        }
    }
}

/// A layer's state and reach: its `range`, or what its run covers, or `extent`, the run's. A run giving nothing reaches
/// what the references recorded it covered on `clock` (on its one clock when `clock` is none), else every tick: no
/// older data shows through it. A range on another clock than `clock` reaches its image through the run's route from
/// that clock, every tick without one.
fn layer_reach(range: Option<ClockSpan>, r: &RunAt, clock: Option<ClockKey>, extent: Option<TickSpan>) -> (TrackState, Option<TickSpan>) {
    let other = |c: ClockKey| clock.is_some_and(|k| k != c);
    let covers = r.record.as_ref().and_then(|rec| rec.covers);
    if let Some(b) = range.or(covers) {
        if other(b.clock) {
            return match r.map_from(b.clock) {
                Some(m) => (r.state, crate::placed::span_on(m, b.span)),
                None => (TrackState::Missing(Missing::OtherClock { clock: b.clock }), Some(every_tick())),
            };
        }
        return (r.state, Some(b.span));
    }
    match r.state {
        TrackState::Missing(_) => {
            let recorded = match (clock, r.recorded.as_slice()) {
                (Some(k), spans) => spans
                    .iter()
                    .find(|s| s.clock == k)
                    .map(|s| Some(s.span))
                    .or_else(|| spans.iter().find_map(|s| r.map_from(s.clock).map(|m| crate::placed::span_on(m, s.span)))),
                (None, [one]) => Some(Some(one.span)),
                (None, _) => None,
            };
            (r.state, recorded.unwrap_or_else(|| Some(every_tick())))
        }
        _ => (r.state, extent),
    }
}

/// The ticks of `a` or `b`, each sorted and apart: sorted and apart.
fn union(a: &[TickSpan], b: &[TickSpan]) -> Vec<TickSpan> {
    let mut all: Vec<TickSpan> = a.iter().chain(b).copied().collect();
    all.sort_unstable_by_key(|s| s.start());
    let mut out: Vec<TickSpan> = Vec::with_capacity(all.len());
    for s in all {
        match out.last_mut() {
            Some(last) if s.start() <= last.end() => *last = last.hull(s),
            _ => out.push(s),
        }
    }
    out
}

/// Push the pieces of `reach` outside `gaps` (in order, apart) as layers of run slot `slot`: a run owns no tick it
/// recorded nothing over.
fn push_reach(reaches: &mut Vec<(Option<TickSpan>, usize)>, reach: Option<TickSpan>, slot: usize, gaps: &[TickSpan]) {
    let Some(mut rest) = reach.filter(|_| !gaps.is_empty()) else {
        reaches.push((reach, slot));
        return;
    };
    for g in gaps {
        if g.end() <= rest.start() {
            continue;
        }
        if g.start() >= rest.end() {
            break;
        }
        if g.start() > rest.start() {
            reaches.push((TickSpan::new(rest.start(), g.start()), slot));
        }
        match TickSpan::new(g.end(), rest.end()) {
            Some(r) if g.end() < rest.end() => rest = r,
            _ => return,
        }
    }
    reaches.push((Some(rest), slot));
}

/// The ticks of `spans` that `owned` (sorted, apart) leaves to no owner, sorted by start.
fn unowned(spans: Vec<Owned>, owned: &[Owned]) -> Vec<Owned> {
    let mut out = Vec::new();
    for s in spans {
        let mut at = s.span.start();
        let from = owned.partition_point(|o| o.span.end() <= at);
        for o in owned.get(from..).unwrap_or_default() {
            if o.span.start() >= s.span.end() {
                break;
            }
            if o.span.start() > at {
                out.push(Owned {
                    span: TickSpan::new(at, o.span.start()).expect("ordered"),
                    run: s.run,
                });
            }
            at = at.max(o.span.end());
        }
        if at < s.span.end() {
            out.push(Owned {
                span: TickSpan::new(at, s.span.end()).expect("ordered"),
                run: s.run,
            });
        }
    }
    out.sort_by_key(|o| (o.span.start(), o.run));
    out.dedup();
    out
}

impl Inner {
    /// Run `id`'s run record: as begun or read before, else from its files; None when they carry none.
    pub(crate) fn record_of(&self, id: RunId) -> Option<Arc<RunRecordOwned>> {
        let kept = self.lock_readers().record(id);
        if let Some(r) = kept {
            return Some(r);
        }
        let stamp = self.run_stamp(id);
        let known = self.lock_readers().definitions(id, stamp);
        if let Some(record) = known.as_ref().and_then(|d| d.run.as_ref()) {
            return Some(self.learn_record(id, record));
        }
        let index = self.run_index_for(id, Need::Said).ok()?;
        Some(self.learn_record(id, run_of(&index.reader)?))
    }

    /// Run `id`'s files opened, kept for later timelines ([crate::opened_runs]), and opened again once its
    /// files changed: any run may be written on after its close. Inside [RunOpener::read](crate::RunOpener::read) the
    /// store's threads open it.
    pub(crate) fn run_index(&self, id: RunId) -> Result<Arc<RunIndex>, StoreError> {
        self.run_index_for(id, Need::All)
    }

    /// [Self::run_index], opened at least as far as `need` asks.
    pub(crate) fn run_index_for(&self, id: RunId, need: Need) -> Result<Arc<RunIndex>, StoreError> {
        match crate::RunOpener::of(self) {
            Some(opener) => opener.index(self, id, need),
            None => self.open_index(id, need),
        }
    }

    /// [Self::run_index], opened on this thread where it is not kept. Files are read outside the lock of the kept set.
    ///
    /// A track's items open every file of the run, unless a run kept open for its definitions has the track at hand. Those of
    /// a track alone ([Need::Alone]) open its own. A run open in part is opened further: of the files it left unopened those needed
    /// are opened, and no other is read again.
    pub(crate) fn open_index(&self, id: RunId, need: Need) -> Result<Arc<RunIndex>, StoreError> {
        let stamp = self.run_stamp(id);
        let part = self.opened_part(id, stamp);
        if let Some(index) = part.as_ref().filter(|index| index.serves(need)) {
            return Ok(Arc::clone(index));
        }
        let which = match need {
            _ if stamp.is_changing() => OpenStreams::All,
            Need::Said => OpenStreams::Untold,
            Need::Alone(track) => OpenStreams::With(track),
            Need::Track(_) | Need::All => OpenStreams::All,
        };
        let further = part.map(|part| self.open_further(id, &part.reader, which)).transpose()?.flatten();
        // its files changed meanwhile: what the part read of them is old
        let reader = match further.filter(|_| self.run_stamp(id) == stamp) {
            Some(reader) => reader,
            None => self.open_run_with_series(id, which)?,
        };
        let files = Some(stamp).filter(|stamp| self.run_stamp(id) == *stamp);
        let index = Arc::new(RunIndex::new(reader, files, self.hold(id)));
        if !stamp.is_changing() {
            self.opens.note(id, stamp, &index);
            let bytes = index.held_bytes();
            self.lock_readers().put(id, (Arc::clone(&index), bytes), stamp);
        }
        Ok(index)
    }

    /// Run `id` as somebody has it open with its files at `stamp`, however far; none for one being written.
    pub(crate) fn opened_part(&self, id: RunId, stamp: Stamp) -> Option<Arc<RunIndex>> {
        if stamp.is_changing() {
            return None;
        }
        self.kept_index(id, stamp).or_else(|| self.opens.known(id, stamp))
    }

    /// Run `id` as the store keeps it opened, when its files had `stamp`.
    pub(crate) fn kept_index(&self, id: RunId, stamp: Stamp) -> Option<Arc<RunIndex>> {
        let index = self.lock_readers().get(id).filter(|(_, was)| *was == stamp).map(|(index, _)| index)?;
        self.count_opened(id, &index);
        Some(index)
    }

    /// Count anew what run `id`, kept open as `index`, takes: outside the lock of the kept set.
    pub(crate) fn count_opened(&self, id: RunId, index: &Arc<RunIndex>) {
        let bytes = index.held_bytes();
        self.lock_readers().counted(id, (index, bytes));
    }

    /// The state of the files of run `id`. They change only while this process writes the run: its closes count each session
    /// that did, its prunes each stream file replaced by its head, the compacts each project file written anew. Those of
    /// another PC change too as they are listed, where a closed run was opened short ([crate::short]).
    pub(crate) fn run_stamp(&self, id: RunId) -> Stamp {
        let compacts = self.project.inner().compacts();
        let dropped = self.project.inner().pieces_dropped(id) + self.unsaved_dropped(id);
        let is_changing = self.is_changing(id);
        self.short.look(&*self.options.files);
        let renewals = self.short.renewals(id);
        self.with_run_state(id, |r| Stamp(r.closes, r.pruned.len(), compacts, dropped, is_changing, renewals))
            .unwrap_or(Stamp(0, 0, compacts, dropped, is_changing, renewals))
    }

    /// Whether run `id` is being written, here or by the process this one follows.
    pub(crate) fn is_changing(&self, id: RunId) -> bool {
        self.writes(id) || self.followed_of(id).is_some()
    }

    /// Run `id` read from its files, one written here with its series' open frames.
    pub(crate) fn open_run_with_series(&self, id: RunId, which: OpenStreams) -> Result<RunReader, StoreError> {
        // taken before its chain, so a seal between leaves no frame out
        let live = self.live_of(id);
        let open = live.as_ref().map(|l| l.series_snapshot());
        let banks = live.map(|l| l.banks_open());
        let mut reader = self.open_run(id, which)?;
        reader.set_open_banks(banks.unwrap_or_default());
        if let Some(open) = open {
            reader.set_open_series(open)?;
        }
        Ok(reader)
    }
}
