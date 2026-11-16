//! The timeline: what a reader looks at, every track's current layers merged on read.
//!
//! A track's current pointer is a list of layers, oldest first, each a run and an optional range ([Layer]). A layer
//! reaches its range; without one, what its run's record [covers](eventfull_core::RunRecord::covers); without that,
//! the run's extent of the track, from its first item's start to its latest end, growing while the run is written.
//! The newest layer reaching a tick owns it, and an item shows when its run owns its start ([merge](crate::merge)):
//! a rerun of one range is a layer over the old run, a live run over older data loaded behind it shows both.
//!
//! A layer's run is read with its backfill runs as one: their chunks may overlap the run's in time, and the merge
//! takes overlapping chunks of one track the way it takes layers of several runs. Sealed chunks a run owns whole are
//! read whole; only a chunk across a layer edge is filtered item by item.
//!
//! Every layer of a track has a [TrackState]: its run is present, or missing and why. A missing run still owns
//! its range, so its hole shows instead of older data. Ranges are ticks of the track's clock: the clock of the newest
//! present layer's track. A layer on another clock is missing ([Missing::OtherClock]); maps between clocks are not
//! applied here.
//!
//! [Timeline::coverage] says which run owns each sub-range, [Timeline::stale] which current runs read inputs that
//! are no longer current, [Timeline::join] matches the items of one track in two runs ([lineage](crate::lineage)).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use eventfull_core::{Layer, RunId, RunRecordOwned, TrackId};
use eventfull_time::{ClockKey, Tick, TickSpan};
use ww_tape::{Block, TrackKindOwned};

use crate::error::{Refused, RunRefused, StoreError};
use crate::holds::Hold;
use crate::layout::RunDir;
use crate::live::{ChunkCache, OpenChunk, RunSnapshot, TrackSnapshot};
use crate::merge::{Owned, keep_owned, merge, owners, owns_all};
use crate::pointers::run_of;
use crate::read::{ChunkRef, Damage, EventItem, ReadMode, RunReader, read_items};
use crate::store::{Inner, StoreSnapshot};
use crate::write::{BACKFILL_DEPTH_MAX, backfill_run};

/// Most finished runs whose opened files a store keeps for its timelines; past it, one is let go for each new one.
pub const RUN_READERS_MAX: usize = 256;

/// Whether a layer's run gives the track's items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackState {
    Present,
    /// The run is named but gives nothing: it still owns its layer's range.
    Missing(Missing),
}

/// Why a layer's run gives nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// Its folder is gone: collected, or never in this run root.
    Gone,
    /// Its files read but hold no such track.
    NoTrack,
    /// Its files don't read.
    Unreadable,
    /// Its track, the layer's range or the run's covered range counts another clock than the timeline's track.
    OtherClock { clock: ClockKey },
}

/// One layer of a track as the timeline takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerView {
    pub layer: Layer,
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

/// One item of the timeline: the run holding it (a layer's run or one of its backfill runs) and the item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineItem {
    pub run: RunId,
    pub item: EventItem,
}

/// Where a merged read stopped at damage: in which run, which chunk, and the first start no longer known whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped {
    pub run: RunId,
    pub damage: Damage,
    /// Items starting at or after this tick are left out: the damaged chunk may have held some.
    pub at: i64,
}

/// The items a merged read found, and where it stopped at damage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineItems {
    /// In order of start, then run, then ordinal.
    pub items: Vec<TimelineItem>,
    pub stopped: Option<Stopped>,
}

/// A run's files opened for timelines, with each track's chunks in order of first tick.
pub(crate) struct RunIndex {
    pub reader: RunReader,
    orders: Mutex<BTreeMap<TrackId, Arc<ChunkOrder>>>,
}

/// A track's chunks of one chain in order of first tick, and how far each and every one before it reach.
struct ChunkOrder {
    chunks: Vec<ChunkRef>,
    reach: Vec<i64>,
    /// Past the latest end and the last start of every chunk
    end: Option<i64>,
}

impl ChunkOrder {
    fn new(chunks: &[ChunkRef]) -> Self {
        let mut chunks = chunks.to_vec();
        chunks.sort_by_key(|c| (c.first_tick, c.first_item));
        let mut at = i64::MIN;
        let reach = chunks
            .iter()
            .map(|c| {
                at = at.max(c.latest_end).max(c.last_tick);
                at
            })
            .collect();
        let end = chunks.iter().map(|c| c.latest_end.max(c.last_tick.saturating_add(1))).max();
        ChunkOrder { chunks, reach, end }
    }

    /// The chunks holding an item that overlaps `range`, in order of first tick.
    fn overlapping(&self, range: Option<TickSpan>) -> impl Iterator<Item = &ChunkRef> {
        let from = range.map_or(0, |r| self.reach.partition_point(|x| *x < r.start().0));
        self.chunks
            .get(from..)
            .unwrap_or_default()
            .iter()
            .take_while(move |c| range.is_none_or(|r| c.first_tick < r.end().0 || r.is_instant() && c.first_tick == r.start().0))
            .filter(move |c| range.is_none_or(|r| c.latest_end.max(c.last_tick) >= r.start().0))
    }
}

impl RunIndex {
    fn order(&self, track: TrackId) -> Arc<ChunkOrder> {
        let mut orders = self.orders.lock().expect("no panic holds the chunk orders");
        Arc::clone(
            orders
                .entry(track)
                .or_insert_with(|| Arc::new(ChunkOrder::new(self.reader.chain_of(track).chunks(track)))),
        )
    }

    /// Whether every chain of the run is finished: its files change no more.
    fn finished(&self) -> bool {
        let r = &self.reader;
        r.missing.is_empty()
            && r.failed.is_empty()
            && std::iter::once(&r.events).chain(r.series.values()).all(|c| c.finish_state().is_some())
    }
}

/// Where one source of a run's items is read from.
enum Source {
    /// A run being written, here or followed from another process.
    Snap { run: RunId, track: TrackSnapshot },
    /// A run's files.
    Chain {
        run: RunId,
        index: Arc<RunIndex>,
        track: TrackId,
        order: Arc<ChunkOrder>,
        /// What a writer that stopped left unsealed, and the ordinal of its first item
        unsealed: Option<(u64, Arc<OpenChunk>)>,
    },
}

/// The first and last start and the end of the reach of an open chunk's items.
fn open_bounds(o: &OpenChunk) -> Option<(i64, i64, i64)> {
    let (first, last) = (*o.starts.first()?, *o.starts.last()?);
    let end = o.ends.iter().copied().max().unwrap_or(last).max(last);
    Some((first, last, end))
}

impl Source {
    fn run(&self) -> RunId {
        match self {
            Source::Snap { run, .. } | Source::Chain { run, .. } => *run,
        }
    }

    /// The span from the first item's start to past the last start and the latest end; None for no items.
    fn extent(&self) -> Option<TickSpan> {
        let mut b: Option<(i64, i64)> = None;
        let mut take = |first: i64, last: i64, end: i64| {
            let end = end.max(last.saturating_add(1));
            b = Some(b.map_or((first, end), |(f, e)| (f.min(first), e.max(end))));
        };
        match self {
            Source::Snap { track, .. } => {
                if let Some(c) = track.sealed.iter().next() {
                    take(c.first_tick, c.last_tick, c.latest_end);
                }
                if let Some(end) = track.sealed.end() {
                    take(end - 1, end - 1, end);
                }
                if let Some((f, l, e)) = open_bounds(&track.open) {
                    take(f, l, e);
                }
            }
            Source::Chain { order, unsealed, .. } => {
                if let (Some(c), Some(end)) = (order.chunks.first(), order.end) {
                    take(c.first_tick, c.first_tick, end);
                }
                if let Some((f, l, e)) = unsealed.as_ref().and_then(|(_, o)| open_bounds(o)) {
                    take(f, l, e);
                }
            }
        }
        b.and_then(|(f, e)| TickSpan::new(Tick(f), Tick(e)))
    }

    /// Read the parts of this source overlapping `range` whose starts run `slot` owns some of, items filtered to
    /// those it owns; source number `ix`. Stops at the first damaged part and says where.
    fn read(
        &self,
        ix: usize,
        slot: usize,
        range: Option<TickSpan>,
        owned: &[Owned],
        cache: &ChunkCache,
        out: &mut Reading,
    ) -> Result<(), StoreError> {
        let mut take = |first: i64, last: i64, read: &mut ReadPart<'_>| {
            if !touches(owned, slot, first, last) || out.stopped.is_some_and(|s| s.at <= first) {
                return Ok::<bool, StoreError>(true);
            }
            let mut items = Vec::new();
            if let Some(damage) = read(&mut items)? {
                out.stop(Stopped { run: self.run(), damage, at: first });
                return Ok(false);
            }
            if !owns_all(owned, slot, first, last) {
                keep_owned(&mut items, owned, slot);
            }
            out.parts.push((ix, items));
            Ok(true)
        };
        match self {
            Source::Snap { track, .. } => {
                let chunks: Box<dyn Iterator<Item = &crate::ChunkLoc>> = match range {
                    Some(r) => Box::new(track.sealed.reaching(r.start().0)),
                    None => Box::new(track.sealed.iter()),
                };
                for c in chunks {
                    if let Some(r) = range {
                        if c.first_tick >= r.end().0 && !(r.is_instant() && c.first_tick == r.start().0) {
                            break;
                        }
                        if c.latest_end.max(c.last_tick) < r.start().0 {
                            continue;
                        }
                    }
                    let mut read = |items: &mut Vec<EventItem>| {
                        let Some(bytes) = cache.chunk(c)? else {
                            return Ok(Some(Damage { source: 0, offset: c.offset, len: u64::from(c.len) }));
                        };
                        let block = Block::read(&bytes).map_err(StoreError::Block)?;
                        read_items(&block, 0, range, items).map(|()| None)
                    };
                    if !take(c.first_tick, c.last_tick, &mut read)? {
                        return Ok(());
                    }
                }
                if let Some((f, l, _)) = open_bounds(&track.open) {
                    let first = track.sealed.items();
                    take(f, l, &mut |items| {
                        track.open.items(first, range, items);
                        Ok(None)
                    })?;
                }
            }
            Source::Chain { index, track, order, unsealed, .. } => {
                let chain = index.reader.chain_of(*track);
                for c in order.overlapping(range) {
                    if !take(c.first_tick, c.last_tick, &mut |items| chain.chunk_items(c, range, items))? {
                        return Ok(());
                    }
                }
                if let Some((first, open)) = unsealed
                    && let Some((f, l, _)) = open_bounds(open)
                {
                    take(f, l, &mut |items| {
                        open.items(*first, range, items);
                        Ok(None)
                    })?;
                }
            }
        }
        Ok(())
    }
}

/// Reads one part's items into the vector given; the damage where it stopped.
type ReadPart<'a> = dyn FnMut(&mut Vec<EventItem>) -> Result<Option<Damage>, StoreError> + 'a;

/// Whether run `slot` owns a tick from `first` to `last`, both included.
fn touches(owned: &[Owned], slot: usize, first: i64, last: i64) -> bool {
    let mut i = owned.partition_point(|o| o.span.end().0 <= first);
    while let Some(o) = owned.get(i)
        && o.span.start().0 <= last
    {
        if o.run == slot {
            return true;
        }
        i += 1;
    }
    false
}

/// The parts a merged read took, and where it stopped.
#[derive(Default)]
struct Reading {
    parts: Vec<(usize, Vec<EventItem>)>,
    stopped: Option<Stopped>,
}

impl Reading {
    fn stop(&mut self, s: Stopped) {
        if self.stopped.is_none_or(|old| s.at < old.at) {
            self.stopped = Some(s);
        }
    }
}

/// A run as a track's layer reads it: the run, its backfill runs, and its state.
pub(crate) struct RunAt {
    pub run: RunId,
    pub state: TrackState,
    sources: Vec<Source>,
    /// The track's number in a run where it is a series
    series: Option<u32>,
    clock: Option<ClockKey>,
    /// The run record, when the run's files carry one
    pub record: Option<RunRecordOwned>,
}

impl RunAt {
    fn missing(run: RunId, why: Missing) -> Self {
        RunAt {
            run,
            state: TrackState::Missing(why),
            sources: Vec::new(),
            series: None,
            clock: None,
            record: None,
        }
    }

    /// The span the run's items of the track take: of every source together.
    pub(crate) fn extent(&self) -> Option<TickSpan> {
        self.sources.iter().filter_map(Source::extent).reduce(TickSpan::hull)
    }

    /// The run's items of the track overlapping `range`, every tick owned by it: what the run itself holds.
    pub(crate) fn items(&self, range: Option<TickSpan>, cache: &ChunkCache) -> Result<TimelineItems, StoreError> {
        let all = [Owned {
            span: TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("ordered"),
            run: 0,
        }];
        read_merged(std::slice::from_ref(self), &all, range, cache)
    }
}

/// The items of `runs` overlapping `range`, each from the run that owns its start in `owned`.
fn read_merged(runs: &[RunAt], owned: &[Owned], range: Option<TickSpan>, cache: &ChunkCache) -> Result<TimelineItems, StoreError> {
    if let Some(number) = runs.iter().filter(|r| r.state == TrackState::Present).find_map(|r| r.series) {
        return Err(StoreError::Refused(Refused::WrongKind { number }));
    }
    let mut reading = Reading::default();
    let mut ids = Vec::new();
    for (slot, r) in runs.iter().enumerate() {
        if r.state != TrackState::Present {
            continue;
        }
        for s in &r.sources {
            ids.push(s.run());
            s.read(ids.len() - 1, slot, range, owned, cache, &mut reading)?;
        }
    }
    let mut items: Vec<TimelineItem> = Vec::new();
    for (ix, item) in merge(reading.parts) {
        let run = *ids.get(ix).expect("parts name their sources");
        if reading.stopped.is_some_and(|s| item.start >= s.at) {
            continue;
        }
        // damage can make two chunks claim one item: it shows once
        if items
            .last()
            .is_some_and(|l| l.run == run && l.item.ordinal == item.ordinal && l.item.start == item.start)
        {
            continue;
        }
        items.push(TimelineItem { run, item });
    }
    Ok(TimelineItems { items, stopped: reading.stopped })
}

/// One track of a timeline: its layers, the run owning each tick, and its items merged on read.
pub struct TimelineTrack {
    pub id: TrackId,
    /// The clock its ticks count; None when no layer's run is present.
    pub clock: Option<ClockKey>,
    /// Oldest first.
    pub layers: Vec<LayerView>,
    runs: Vec<RunAt>,
    owned: Vec<Owned>,
    cache: Arc<ChunkCache>,
}

impl core::fmt::Debug for TimelineTrack {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TimelineTrack")
            .field("id", &self.id)
            .field("clock", &self.clock)
            .field("layers", &self.layers)
            .finish_non_exhaustive()
    }
}

impl TimelineTrack {
    /// The sub-ranges of `range` and the run owning each, in order, gaps where no layer reaches: the whole of
    /// `range` is covered by the spans. An instant `range` gives the owner of its tick.
    pub fn coverage(&self, range: TickSpan) -> Vec<Covered> {
        let mut out = Vec::new();
        let instant = range.is_instant();
        let mut at = range.start();
        let from = self.owned.partition_point(|o| o.span.end() <= range.start());
        for o in self.owned.get(from..).unwrap_or_default() {
            if o.span.start() >= range.end() && !(instant && o.span.start() == range.start()) {
                break;
            }
            let Some(span) = o.span.intersect(range) else { continue };
            if instant && !o.span.contains(range.start()) {
                continue;
            }
            if span.start() > at {
                out.push(Covered {
                    span: TickSpan::new(at, span.start()).expect("ordered"),
                    owner: None,
                });
            }
            let run = self.runs.get(o.run).expect("owned spans name the track's runs");
            out.push(Covered { span, owner: Some(Owner { run: run.run, state: run.state }) });
            at = span.end();
        }
        if at < range.end() || (instant && out.is_empty()) {
            out.push(Covered {
                span: TickSpan::new(at, range.end()).expect("ordered"),
                owner: None,
            });
        }
        out
    }

    /// The runs owning some tick, each once, in order of their newest layer, newest first.
    pub fn current(&self) -> Vec<RunId> {
        let mut out: Vec<RunId> = Vec::new();
        for l in self.layers.iter().rev() {
            if !out.contains(&l.layer.run)
                && self
                    .runs
                    .iter()
                    .position(|r| r.run == l.layer.run)
                    .is_some_and(|i| self.owned.iter().any(|o| o.run == i))
            {
                out.push(l.layer.run);
            }
        }
        out
    }

    /// The items overlapping `range` (all for None), each from the run owning its start, in order of start, then
    /// run, then ordinal. Refused for a series track. Stops at the first damaged chunk and says where.
    pub fn items(&self, range: Option<TickSpan>) -> Result<TimelineItems, StoreError> {
        read_merged(&self.runs, &self.owned, range, &self.cache)
    }

    pub(crate) fn run_at(&self, run: RunId) -> Option<&RunAt> {
        self.runs.iter().find(|r| r.run == run)
    }
}

/// Every track's current layers merged on read, at one moment, holding every run it reads; see the
/// [module docs](self).
pub struct Timeline {
    inner: Arc<Inner>,
    snap: StoreSnapshot,
    layers: BTreeMap<TrackId, Vec<Layer>>,
    /// Runs read that the snapshot doesn't hold: backfill runs, runs joined
    holds: Mutex<BTreeMap<RunId, Hold>>,
    built: Mutex<BTreeMap<TrackId, Arc<TimelineTrack>>>,
}

impl core::fmt::Debug for Timeline {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Timeline").field("layers", &self.layers).finish_non_exhaustive()
    }
}

impl Timeline {
    pub(crate) fn new(inner: Arc<Inner>, snap: StoreSnapshot, layers: BTreeMap<TrackId, Vec<Layer>>) -> Self {
        Timeline {
            inner,
            snap,
            layers,
            holds: Mutex::default(),
            built: Mutex::default(),
        }
    }

    /// The store snapshot this timeline reads.
    pub fn snapshot(&self) -> &StoreSnapshot {
        &self.snap
    }

    /// The tracks with a current pointer, in order of id.
    pub fn tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.layers.keys().copied()
    }

    /// The layers of `track`'s current pointer as journaled, oldest first; empty when it has none.
    pub fn layers(&self, track: TrackId) -> &[Layer] {
        self.layers.get(&track).map_or(&[], Vec::as_slice)
    }

    /// Track `track` as its layers give it; one with no pointer has no layers and covers nothing. Built once per
    /// timeline: its runs' files are opened outside every lock a writer or another reader takes.
    pub fn track(&self, track: TrackId) -> Result<Arc<TimelineTrack>, StoreError> {
        if let Some(t) = self.built.lock().expect("no panic holds the built tracks").get(&track) {
            return Ok(Arc::clone(t));
        }
        let t = Arc::new(self.build(track, self.layers(track))?);
        let mut built = self.built.lock().expect("no panic holds the built tracks");
        Ok(Arc::clone(built.entry(track).or_insert(t)))
    }

    /// The sub-ranges of `range` on `track` and the run owning each ([TimelineTrack::coverage]).
    pub fn coverage(&self, track: TrackId, range: TickSpan) -> Result<Vec<Covered>, StoreError> {
        Ok(self.track(track)?.coverage(range))
    }

    fn build(&self, track: TrackId, layers: &[Layer]) -> Result<TimelineTrack, StoreError> {
        let mut runs: Vec<RunAt> = Vec::new();
        let mut slots = Vec::with_capacity(layers.len());
        for l in layers {
            let slot = match runs.iter().position(|r| r.run == l.run) {
                Some(i) => i,
                None => {
                    runs.push(self.run_at(l.run, track)?);
                    runs.len() - 1
                }
            };
            slots.push(slot);
        }
        let clock = slots
            .iter()
            .rev()
            .filter_map(|s| runs.get(*s))
            .find(|r| r.state == TrackState::Present)
            .and_then(|r| r.clock);
        if let Some(c) = clock {
            for r in &mut runs {
                if let Some(other) = r.clock.filter(|k| *k != c) {
                    r.state = TrackState::Missing(Missing::OtherClock { clock: other });
                }
            }
        }
        let mut views = Vec::with_capacity(layers.len());
        let mut reaches = Vec::with_capacity(layers.len());
        for (l, slot) in layers.iter().zip(&slots) {
            let r = runs.get(*slot).expect("slots name runs");
            let (state, reach) = layer_reach(l, r, clock);
            views.push(LayerView { layer: *l, state, reach });
            reaches.push((reach, *slot));
        }
        Ok(TimelineTrack {
            id: track,
            clock,
            layers: views,
            owned: owners(&reaches),
            runs,
            cache: Arc::clone(&self.inner.cache),
        })
    }

    /// Hold `run` for as long as this timeline lives, unless its snapshot does; false when its folder is gone.
    fn hold(&self, run: RunId) -> Result<bool, StoreError> {
        if self.snap.holds_run(run) || self.holds.lock().expect("no panic holds the holds").contains_key(&run) {
            return Ok(true);
        }
        match self.inner.holds.take(run) {
            Ok(h) => {
                self.holds.lock().expect("no panic holds the holds").insert(run, h);
                Ok(true)
            }
            Err(StoreError::Runs(RunRefused::NotFound { .. })) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Run `run` as a layer of `track` reads it, with its backfill runs.
    pub(crate) fn run_at(&self, run: RunId, track: TrackId) -> Result<RunAt, StoreError> {
        if !self.hold(run)? {
            return Ok(RunAt::missing(run, Missing::Gone));
        }
        let mut at = RunAt {
            run,
            state: TrackState::Present,
            sources: Vec::new(),
            series: None,
            clock: None,
            record: None,
        };
        if let Some(live) = self.snap.runs.get(&run).filter(|s| s.backfill.is_some() || self.inner.writes(run)) {
            // a run written here: its backfill runs ride inside its snapshot
            let mut s: Option<&RunSnapshot> = Some(live);
            while let Some(snap) = s {
                if let Some(t) = snap.tracks.get(&track) {
                    at.clock = at.clock.or(t.clock);
                    at.sources.push(Source::Snap { run: snap.run, track: t.clone() });
                }
                s = snap.backfill.as_deref();
            }
            at.record = self.inner.record_of(run);
            if at.sources.is_empty()
                && let Ok(index) = self.inner.run_index(run)
            {
                // a series track: its snapshot holds events tracks only
                self.add_source(&mut at, run, track, &index);
            }
        } else {
            let index = match self.inner.run_index(run) {
                Ok(i) => i,
                Err(_) => return Ok(RunAt::missing(run, Missing::Unreadable)),
            };
            at.record = run_of(&index.reader).cloned();
            if let Some(r) = &at.record {
                self.inner.lock_records().entry(run).or_insert_with(|| r.clone());
            }
            self.add_source(&mut at, run, track, &index);
            // backfill runs, by the ids their records give
            let mut record = at.record.clone();
            let mut parent = run;
            for _ in 0..BACKFILL_DEPTH_MAX {
                let Some(rec) = record.take() else { break };
                let b = backfill_run(&rec, parent);
                let Some(id) = b.run_id(run.nonce) else { break };
                if !self.hold(id)? {
                    break;
                }
                let Ok(bi) = self.inner.run_index(id) else { break };
                self.add_source(&mut at, id, track, &bi);
                record = Some(b);
                parent = id;
            }
        }
        if at.sources.is_empty() && at.series.is_none() {
            at.state = TrackState::Missing(Missing::NoTrack);
        }
        Ok(at)
    }

    /// Add run `id`'s source of `track` to `at`: its snapshot while it is followed, else its files.
    fn add_source(&self, at: &mut RunAt, id: RunId, track: TrackId, index: &Arc<RunIndex>) {
        if let Some(t) = self.snap.runs.get(&id).and_then(|s| s.tracks.get(&track)) {
            at.clock = at.clock.or(t.clock);
            at.sources.push(Source::Snap { run: id, track: t.clone() });
            return;
        }
        let chain = index.reader.chain_of(track);
        let Some(def) = chain.described().track_by_id(track) else {
            if !chain.chunks(track).is_empty() {
                at.sources.push(Source::Chain {
                    run: id,
                    index: Arc::clone(index),
                    track,
                    order: index.order(track),
                    unsealed: None,
                });
            }
            return;
        };
        at.clock = at.clock.or_else(|| chain.described().clocks.get(&def.clock.0).map(eventfull_time::Clock::key));
        if matches!(def.kind, TrackKindOwned::Series(_)) {
            at.series = Some(def.number.0);
            return;
        }
        let unsealed = chain.unsealed(track).map(|(first, o)| (first, Arc::new(o)));
        at.sources.push(Source::Chain {
            run: id,
            index: Arc::clone(index),
            track,
            order: index.order(track),
            unsealed,
        });
    }

    pub(crate) fn cache(&self) -> &ChunkCache {
        &self.inner.cache
    }
}

/// A layer's state and reach: its range, or what its run covers, or the run's extent; a range on another clock than
/// `clock` reaches nothing.
fn layer_reach(l: &Layer, r: &RunAt, clock: Option<ClockKey>) -> (TrackState, Option<TickSpan>) {
    let other = |c: ClockKey| clock.is_some_and(|k| k != c);
    if let Some(range) = l.range {
        if other(range.clock) {
            return (TrackState::Missing(Missing::OtherClock { clock: range.clock }), None);
        }
        return (r.state, Some(range.span));
    }
    if let Some(covers) = r.record.as_ref().and_then(|rec| rec.covers) {
        if other(covers.clock) {
            return (TrackState::Missing(Missing::OtherClock { clock: covers.clock }), None);
        }
        return (r.state, Some(covers.span));
    }
    match r.state {
        TrackState::Present => (r.state, r.extent()),
        TrackState::Missing(_) => (r.state, None),
    }
}

impl Inner {
    /// Run `id`'s run record: as begun or read before, else from its files; None when they carry none.
    pub(crate) fn record_of(&self, id: RunId) -> Option<RunRecordOwned> {
        if let Some(r) = self.lock_records().get(&id) {
            return Some(r.clone());
        }
        let index = self.run_index(id).ok()?;
        let r = run_of(&index.reader).cloned()?;
        self.lock_records().insert(id, r.clone());
        Some(r)
    }

    /// Run `id`'s files opened: kept for later timelines once every chain is finished, at most [RUN_READERS_MAX].
    /// The files are read outside the lock of the kept set.
    pub(crate) fn run_index(&self, id: RunId) -> Result<Arc<RunIndex>, StoreError> {
        if let Some(i) = self.lock_readers().get(&id) {
            return Ok(Arc::clone(i));
        }
        let reader = RunReader::open_with(&RunDir::new(&self.roots.runs, id), ReadMode::Prefix, Arc::clone(self.files()))?;
        let index = Arc::new(RunIndex { reader, orders: Mutex::default() });
        if index.finished() {
            let mut readers = self.lock_readers();
            if readers.len() >= RUN_READERS_MAX {
                readers.pop_first();
            }
            return Ok(Arc::clone(readers.entry(id).or_insert(index)));
        }
        Ok(index)
    }
}
