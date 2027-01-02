//! Where a timeline reads one run's track from, as streams of parts in order of first start.
//!
//! A run written here or followed gives a [TrackSnapshot]: sealed chunks in order of start, read through the chunk
//! cache, then its open chunk. A run read from its files gives its chunks sorted by first tick with how far every
//! chunk up to each reaches ([ChunkOrder], made once per opened run and track), then what a stopped writer left
//! unsealed. Each stream passes over parts outside the range read or owned by another run without reading them,
//! filters a part it reads to the items its run owns, and gives a part that doesn't read as damage ([Loaded]).
//!
//! Opened runs are kept per store ([Readers]) until the least recently used past [RUN_READERS_MAX], each only while
//! no session wrote it since ([Stamp]). Any run may be reopened and written on after its close, so a timeline checks
//! that once per run it reads.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use eventfull_core::{RunId, TrackId};
use eventfull_time::{ClockKey, ClockMap, Rounding, Tick, TickSpan};
use shrink_wrap::prelude::SerializeShrinkWrapOwned as _;
use ww_tape::DescribeOwned;

use crate::describe::Described;
use crate::error::StoreError;
use crate::files::away::unsaid;
use crate::live::{ChunkCache, ChunkLoc, OpenChunk, OpenPart, OpenStarts, TrackSnapshot};
use crate::merge::{Loaded, Owned, PartStream, Sealed, keep_owned, owned_parts, owner_at, owns_all, touches};
use crate::read::{ChunkRef, Damage, EventItem, ItemColumns, Lists, RunReader, StatePart, decode_items, overlaps};
use crate::sync::Mutex;
use crate::verdicts::{Answer, Cell, VerdictCell};

/// Most runs whose opened files a store keeps for its timelines; the least recently used goes first.
pub const RUN_READERS_MAX: usize = 256;

/// What a run is asked for: how much of it is to be open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// What its definitions say: a stream track is told by the project file where that tells it whole.
    Said,
    /// The items of one track, of a timeline that goes on to others: every file of the run is opened.
    Track(TrackId),
    /// The items of one track alone: its stream file is opened, and of the others those the project file tells too little of.
    Alone(TrackId),
    /// Every file of it.
    All,
}

impl Need {
    /// How far a run is to be opened for both.
    pub(crate) fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Said, need) | (need, Self::Said) => need,
            (a, b) if a == b => a,
            _ => Self::All,
        }
    }
}

/// A run's files opened, with each track's chunks in order of first tick.
pub(crate) struct RunIndex {
    pub reader: RunReader,
    orders: Mutex<BTreeMap<TrackId, Arc<ChunkOrder<ChunkRef>>>>,
    /// The run's definitions, series in chains of their own included, made on first ask
    described: OnceLock<Arc<Described>>,
    /// Where the run ends on each clock, read on first ask
    ends: OnceLock<Arc<BTreeMap<ClockKey, Tick>>>,
    /// The state of the run's files before they were opened, when it was still that after; None where they changed meanwhile
    files: Option<Stamp>,
    /// The store's count of readers of the run ([RunHolds]): held while this index is
    _hold: Arc<RunHold>,
}

impl RunIndex {
    /// `reader` opened of files in the state `files`; None for files that changed while they were opened.
    pub(crate) fn new(reader: RunReader, files: Option<Stamp>, hold: Arc<RunHold>) -> Self {
        let marks = reader.marks();
        Self {
            reader,
            orders: Mutex::new(marks.lock("chunk_orders"), Default::default()),
            described: OnceLock::new(),
            ends: OnceLock::new(),
            files,
            _hold: hold,
        }
    }

    /// What the run's definitions and typed items say, its series in chains of their own included: made once.
    pub(crate) fn described(&self) -> Result<Arc<Described>, StoreError> {
        if let Some(d) = self.described.get() {
            return Ok(Arc::clone(d));
        }
        let d = described_of(&self.reader)?;
        Ok(Arc::clone(self.described.get_or_init(|| d)))
    }

    /// Where the run ends on each clock its tracks count ([RunReader::ends]): read once.
    pub(crate) fn ends(&self) -> Result<Arc<BTreeMap<ClockKey, Tick>>, StoreError> {
        if let Some(e) = self.ends.get() {
            return Ok(Arc::clone(e));
        }
        let ends = Arc::new(self.reader.ends()?);
        Ok(Arc::clone(self.ends.get_or_init(|| ends)))
    }

    /// Whether the run is opened as far as `need` asks: a stream file left unopened may be the one.
    pub(crate) fn serves(&self, need: Need) -> bool {
        match need {
            Need::Said => true,
            Need::Track(track) | Need::Alone(track) => !self.reader.unopened.contains(&track),
            Need::All => self.reader.unopened.is_empty(),
        }
    }

    /// Reads what a timeline of the run's tracks asks of it before it reads an item, so that it is here when asked. A track in a
    /// stream file left unopened is passed over: nobody asked for its items yet. What does not read is left to the read
    /// that needs it.
    pub(crate) fn read_ahead(&self) {
        unsaid(|| {
            let Ok(described) = self.described() else { return };
            let own: BTreeSet<TrackId> = described.own_tracks().collect();
            let tracks: BTreeSet<TrackId> = described.tracks.values().map(crate::describe::track_def_id).collect();
            if self.serves(Need::All) {
                _ = self.ends();
            }
            let served = || tracks.difference(&own).filter(|t| self.serves(Need::Track(**t)));
            let is_events = |t: &&TrackId| {
                let def = self.reader.chain_of(**t).described().track_by_id(**t);
                def.is_some_and(|def| matches!(def.kind, ww_tape::TrackKindOwned::Events(_)))
            };
            // the lists of all of them at once: one after another each costs a way to another PC and back
            let asked = served().filter(is_events).map(|t| self.reader.chain_of(*t).ask_lists([*t], Lists::All));
            let _asked: Vec<_> = asked.collect();
            for track in served() {
                let chain = self.reader.chain_of(*track);
                match chain.described().track_by_id(*track).map(|def| &def.kind) {
                    Some(ww_tape::TrackKindOwned::Series(_)) => _ = chain.series_timeline(*track),
                    Some(ww_tape::TrackKindOwned::Events(_)) => {
                        _ = self.order(*track);
                        if chain.may_be_away() {
                            _ = chain.summary_levels(*track).map(drop);
                        }
                    }
                    Some(ww_tape::TrackKindOwned::Levels(_)) => _ = chain.chunks(*track),
                    Some(ww_tape::TrackKindOwned::Bytes | ww_tape::TrackKindOwned::Unknown(_)) | None => {}
                }
            }
        });
    }

    /// The sealed items of `track`, an events track, a series, a grid or a bank: held or dropped.
    pub(crate) fn sealed_items(&self, track: TrackId) -> Result<u64, StoreError> {
        let chain = self.reader.chain_of(track);
        if chain.described().track_by_id(track).is_some_and(crate::describe::is_grid) {
            return Ok(chain.grid_index(track)?.sealed_end());
        }
        Ok(chain.last_chunk(track)?.map_or(0, |c| c.end_item()))
    }

    pub(crate) fn order(&self, track: TrackId) -> Result<Arc<ChunkOrder<ChunkRef>>, StoreError> {
        if let Some(o) = self.orders.held("no panic holds the chunk orders").get(&track) {
            return Ok(Arc::clone(o));
        }
        let order = Arc::new(ChunkOrder::new(self.reader.chain_of(track).chunks(track)?.iter()));
        // a race made it first: both are the same, the one kept is taken
        Ok(Arc::clone(self.orders.held("no panic holds the chunk orders").entry(track).or_insert(order)))
    }
}

/// What `run`'s definitions and typed items say: its shared chain's, and the definitions of each track in a stream
/// file of its own, which may be there alone, with its clock: a run of such tracks only has no shared chain to define
/// them. The shared chain's own, not a copy, unless a stream file adds a track.
pub(crate) fn described_of(run: &RunReader) -> Result<Arc<Described>, StoreError> {
    let mut d = run.events.described_shared();
    let mut streams: Vec<(TrackId, &Described)> = run.streams.iter().map(|(t, chain)| (*t, chain.described())).collect();
    if let Some(beside) = &run.beside {
        let unopened = run.unopened.iter().filter(|t| !run.streams.contains_key(t));
        streams.extend(unopened.map(|t| (*t, &**beside)));
    }
    streams.retain(|(track, says)| d.track_by_id(*track).is_none() && says.track_by_id(*track).is_some());
    if !streams.is_empty() {
        take_stream_defs(Arc::make_mut(&mut d), streams, &run.numbers)?;
    }
    Ok(d)
}

/// The numbers the project file gives a run's tracks that have stream files of their own, by track: given as each was
/// added, among those of the run's other tracks.
pub(crate) type StreamNumbers = BTreeMap<TrackId, u32>;

/// Take into `d`, a run's own definitions in the project file, those of its tracks `streams`, each from the definitions
/// that hold it ([take_stream_def]). A track has its number of `numbers`; those without one come after every other
/// track, in the order of the numbers their stream files give them: a file that does not say when they were added.
/// Refused at the first that does not take, those before it taken.
pub(crate) fn take_stream_defs(d: &mut Described, streams: Vec<(TrackId, &Described)>, numbers: &StreamNumbers) -> Result<(), StoreError> {
    let own = |track: TrackId, says: &Described| says.track_by_id(track).map(|def| def.number.get());
    let (told, mut untold): (Vec<_>, Vec<_>) = streams.into_iter().partition(|(track, _)| numbers.contains_key(track));
    untold.sort_by_key(|(track, says)| (own(*track, says), *track));
    let mut taken = Ok(());
    for (track, says) in told.into_iter().chain(untold) {
        let number = numbers.get(&track).copied();
        taken = taken.and(take_stream_def(d, track, (says, number)));
    }
    taken
}

/// Take into `d` the definition of track `track` that the definitions of its stream file `stream` hold, with its
/// clock, as number `number`, else the one after the highest of `d`, unless `d` defines the track already or `stream`
/// does not yet.
pub(crate) fn take_stream_def(d: &mut Described, track: TrackId, (stream, number): (&Described, Option<u32>)) -> Result<(), StoreError> {
    if d.track_by_id(track).is_some() {
        return Ok(());
    }
    let Some(def) = stream.track_by_id(track) else { return Ok(()) };
    let mut def = def.clone();
    // clock numbers are each file's own: the clock under the shared chain's number for it, else a free one
    if let Some(c) = stream.clocks.get(&def.clock.get()) {
        let number = if let Some(n) = d.clock_of_key(c.key()) {
            n
        } else {
            let free = (1..=u32::MAX).find(|n| !d.holds_clock(*n)).expect("fewer clocks than numbers");
            let mut clock = crate::describe::clock_to_tape(free, c);
            // as the track below: the stream file's clocks are its run's
            if let crate::describe::TrackOwner::Of(o) = d.owner() {
                clock.owner = o.0;
            }
            let clock = DescribeOwned::Clock(clock);
            d.take(&clock.to_ww_bytes_owned().map_err(StoreError::Encode)?)?;
            free
        };
        def.clock = ww_tape::ClockNum::try_new(number).expect("clock numbers start at 1");
    }
    // track numbers are each file's own too: the stream file's number may be another track's in the shared chain
    let after = || d.tracks.keys().next_back().map_or(Some(1), |n| n.checked_add(1));
    let free = || (1..=u32::MAX).find(|n| !d.tracks.contains_key(n)).expect("fewer tracks than numbers");
    // a damaged file may name a number twice, or the highest one
    let number = number.filter(|n| !d.tracks.contains_key(n)).or_else(after).unwrap_or_else(free);
    def.number = ww_tape::TrackNum::try_new(number).expect("track numbers start at 1");
    // a stream file's definitions name no owner: the piece's, the run's, which the shared chain names
    if let crate::describe::TrackOwner::Of(o) = d.owner() {
        def.owner = o.0;
    }
    d.take(&DescribeOwned::Track(def).to_ww_bytes_owned().map_err(StoreError::Encode)?)?;
    Ok(())
}

/// What a [ChunkOrder] needs of a chunk.
pub(crate) trait ChunkTicks: Clone {
    /// First start, last start, latest end and first item.
    fn ticks(&self) -> (i64, i64, i64, u64);
}

impl ChunkTicks for ChunkRef {
    fn ticks(&self) -> (i64, i64, i64, u64) {
        (self.first_tick, self.last_tick, self.latest_end, self.first_item)
    }
}

impl ChunkTicks for ChunkLoc {
    fn ticks(&self) -> (i64, i64, i64, u64) {
        (self.first_tick, self.last_tick, self.latest_end, self.first_item)
    }
}

/// A track's chunks in order of first tick, and how far each and every one before it reach.
#[derive(Debug)]
pub(crate) struct ChunkOrder<C> {
    chunks: Vec<C>,
    reach: Vec<i64>,
    /// Past the latest end and the last start of every chunk
    end: Option<i64>,
    /// The most chunks whose starts share one tick
    depth: usize,
}

impl<C: ChunkTicks> ChunkOrder<C> {
    pub(crate) fn new<'a>(chunks: impl Iterator<Item = &'a C>) -> Self
    where
        C: 'a,
    {
        let mut chunks: Vec<C> = chunks.cloned().collect();
        chunks.sort_by_key(|c| {
            let (first, _, _, item) = c.ticks();
            (first, item)
        });
        let mut at = i64::MIN;
        let reach = chunks
            .iter()
            .map(|c| {
                let (_, last, end, _) = c.ticks();
                at = at.max(end).max(last);
                at
            })
            .collect();
        let end = chunks
            .iter()
            .map(|c| {
                let (_, last, end, _) = c.ticks();
                end.max(last.saturating_add(1))
            })
            .max();
        // each chunk holds starts from its first to its last tick, both included: at one tick starts come before ends.
        // No tick past the last start is named: the last tick has none
        let mut edges: Vec<(i64, bool)> = Vec::with_capacity(chunks.len() * 2);
        for c in &chunks {
            let (first, last, _, _) = c.ticks();
            edges.push((first, false));
            edges.push((last.max(first), true));
        }
        edges.sort_unstable();
        let (mut at, mut depth) = (0usize, 0usize);
        for (_, ends) in edges {
            if ends {
                at -= 1;
            } else {
                at += 1;
                depth = depth.max(at);
            }
        }
        Self { chunks, reach, end, depth }
    }

    /// The most chunks whose starts share one tick: 1 for chunks that follow each other (2 where a tick's items
    /// were cut into two), more where they overlap; 0 for none. A merge holds that many chunks of the track there.
    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    /// The chunks, in order of first tick, then first item.
    pub(crate) fn chunks(&self) -> &[C] {
        &self.chunks
    }

    /// The index of the first chunk that, or a chunk before it, reaches `tick` or later.
    fn reaching(&self, tick: i64) -> usize {
        self.reach.partition_point(|x| *x < tick)
    }
}

/// One run's share of [RunHolds]: each reader of the run holds it.
#[derive(Debug, Default)]
pub(crate) struct RunHold;

/// The readers a store has out of each run, kept or not: a compact removes no run a reader holds.
#[derive(Default)]
pub(crate) struct RunHolds(BTreeMap<RunId, Arc<RunHold>>);

impl RunHolds {
    /// Run `id`'s share, for a reader of it to hold.
    pub(crate) fn hold(&mut self, id: RunId) -> Arc<RunHold> {
        Arc::clone(self.0.entry(id).or_default())
    }

    /// Whether a reader holds run `id` now.
    pub(crate) fn held(&self, id: RunId) -> bool {
        self.0.get(&id).is_some_and(|h| Arc::strong_count(h) > 1)
    }
}

/// What a kept reader of a run was opened at: the number of sessions closed on the run then, of its tracks pruned,
/// of the project's compacts, and of the pieces dropped of its memory-only tracks. A run's bytes in the project file
/// change only while a writer writes it, and each such session ends with a close; a prune replaces a stream file by
/// its head; a compact writes the project file anew, every run's bytes at other places; a reader of a memory-only
/// track holds the pieces it found until it is opened again. Then whether the run was being written: a refresh counts a
/// close before it has read the run's last pieces, and a run opened between the two lacks them. Last, how often a stream
/// file changed that the closed run was opened short from ([ShortRuns](crate::short::ShortRuns)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Stamp(pub u64, pub usize, pub u64, pub u64, pub bool, pub u64);

impl Stamp {
    /// Whether the run was being written.
    pub(crate) fn is_changing(self) -> bool {
        self.4
    }
}

/// The opened runs a store keeps, see the [module docs](self).
#[derive(Default)]
pub(crate) struct Readers {
    /// Each run's index, its last use, and the stamp of its files taken before it was opened
    runs: BTreeMap<RunId, (Arc<RunIndex>, u64, Stamp)>,
    order: BTreeMap<u64, RunId>,
    uses: u64,
    /// The timeline's layers and tracks kept between questions: a run let go here is let go of there
    pub(crate) timelines: crate::kept_timeline::KeptTimelines,
}

impl Readers {
    /// Run `id` as kept, and the stamp its files had: it may be used while they still do.
    pub(crate) fn get(&mut self, id: RunId) -> Option<(Arc<RunIndex>, Stamp)> {
        let (index, used, stamp) = self.runs.get_mut(&id)?;
        self.order.remove(used);
        self.uses += 1;
        *used = self.uses;
        self.order.insert(self.uses, id);
        Some((Arc::clone(index), *stamp))
    }

    /// Keep `index` of run `id`, with the stamp of its files taken before it was opened.
    pub(crate) fn put(&mut self, id: RunId, index: Arc<RunIndex>, stamp: Stamp) {
        // opened by another thread meanwhile, and further
        let is_whole = |(kept, _, was): &(Arc<RunIndex>, u64, Stamp)| *was == stamp && kept.serves(Need::All);
        if !index.serves(Need::All) && self.runs.get(&id).is_some_and(is_whole) {
            return;
        }
        self.remove(id);
        while self.runs.len() >= RUN_READERS_MAX
            && let Some((_, old)) = self.order.pop_first()
        {
            self.runs.remove(&old);
        }
        self.uses += 1;
        self.order.insert(self.uses, id);
        self.runs.insert(id, (index, self.uses, stamp));
    }

    /// Let every kept run go.
    pub(crate) fn clear(&mut self) {
        self.runs.clear();
        self.order.clear();
        self.timelines.clear();
    }

    pub(crate) fn remove(&mut self, id: RunId) {
        if let Some((_, used, _)) = self.runs.remove(&id) {
            self.order.remove(&used);
        }
        self.timelines.let_go(id);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.runs.len()
    }
}

/// Where one run's items of a track are read from.
#[derive(Clone)]
pub(crate) enum Source {
    /// A run being written, here or followed from another process.
    Snap {
        run: RunId,
        track: TrackSnapshot,
        cache: Arc<ChunkCache>,
    },
    /// A run's files.
    Chain {
        run: RunId,
        index: Arc<RunIndex>,
        track: TrackId,
        order: Arc<ChunkOrder<ChunkRef>>,
        /// What a writer that stopped left unsealed, and the ordinal of its first item
        unsealed: Option<(u64, Arc<OpenChunk>)>,
        /// Ordinals of the unsealed items that may be wrong, sorted: a state track's items whose state a lost block
        /// of puts may have ended early
        suspect: Arc<[u64]>,
        /// A state track's items: payloads read by range when a read reaches them (TL-194)
        state: Option<Arc<StatePart>>,
    },
}

/// The first and last start and the end of the reach of a state track's items: each ends where it starts.
fn state_bounds(part: &StatePart) -> Option<(i64, i64, i64)> {
    part.extent().map(|(first, last)| (first, last, last))
}

/// The first and last start and the end of the reach of an open chunk's items.
fn open_bounds(o: &OpenChunk) -> Option<(i64, i64, i64)> {
    let (first, last) = (*o.starts.first()?, *o.starts.last()?);
    let end = o.ends.iter().copied().max().unwrap_or(last).max(last);
    Some((first, last, end))
}

/// The span from the first start to past the last start and the latest end: to the last tick where that is the last
/// start, which the owner of a span ending there owns ([Owned::span]).
fn part_span(first: i64, last: i64, end: i64) -> TickSpan {
    let end = end.max(last.saturating_add(1));
    TickSpan::new(Tick(first), Tick(end.max(first))).expect("the end is past the first start")
}

impl Source {
    /// The items the source's files hold for good: the sealed ones, of a state track its puts.
    pub(crate) fn kept_items(&self) -> Result<u64, StoreError> {
        match self {
            Self::Snap { track, .. } => Ok(track.kept_items()),
            Self::Chain { state: Some(part), .. } => Ok(part.len() as u64),
            Self::Chain { index, track, .. } => index.sealed_items(*track),
        }
    }

    pub(crate) fn run(&self) -> RunId {
        match self {
            Self::Snap { run, .. } | Self::Chain { run, .. } => *run,
        }
    }

    /// The span from the first item's start to past the last start and the latest end; None for no items.
    pub(crate) fn extent(&self) -> Option<TickSpan> {
        let mut spans: Vec<TickSpan> = Vec::with_capacity(2);
        match self {
            Self::Snap { track, .. } => {
                if let (Some(first), Some(end)) = (track.sealed.first_tick(), track.sealed.end()) {
                    spans.push(part_span(first, first, end));
                }
                if let Some((f, l, e)) = open_bounds(&track.open) {
                    spans.push(part_span(f, l, e));
                }
            }
            Self::Chain { order, unsealed, state, .. } => {
                if let (Some(c), Some(end)) = (order.chunks.first(), order.end) {
                    spans.push(part_span(c.first_tick, c.first_tick, end));
                }
                if let Some((f, l, e)) = unsealed.as_ref().and_then(|(_, o)| open_bounds(o)) {
                    spans.push(part_span(f, l, e));
                }
                if let Some((f, l, e)) = state.as_deref().and_then(state_bounds) {
                    spans.push(part_span(f, l, e));
                }
            }
        }
        spans.into_iter().reduce(TickSpan::hull)
    }

    /// The first start at `t` or later of a state track's items, none of them in a chunk.
    pub(crate) fn state_from(&self, t: i64) -> Option<i64> {
        match self {
            Self::Snap { track, .. } => track.open.starts.get(track.open.starts.partition_point(|s| *s < t)).copied(),
            Self::Chain { state, .. } => state.as_deref().and_then(|p| p.first_from(t)),
        }
    }

    /// Tells `h` which items it holds: two sources of a run's track that tell the same hold the same items, but for what reads
    /// find bad ([Self::faults]). It tells only what was noted as the source was taken, nothing the store counts since, so a
    /// source never says what a later one of other items says.
    pub(crate) fn mark(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        self.run().hash(h);
        match self {
            Self::Snap { track, .. } => {
                0u8.hash(h);
                track.mark(h);
            }
            Self::Chain { index, order, unsealed, suspect, state, .. } => {
                1u8.hash(h);
                match index.files {
                    Some(files) => files.hash(h),
                    // which state of the files it read nobody can say: it tells what no other source does
                    None => ("once", crate::store::Session::place()).hash(h),
                }
                let last = order.chunks.last().map(ChunkTicks::ticks);
                (order.chunks.len(), order.end, last).hash(h);
                unsealed.as_ref().map(|(first, open)| (*first, open.len())).hash(h);
                suspect.hash(h);
                state.as_deref().map(|p| (p.len(), p.extent())).hash(h);
            }
        }
    }

    /// Parts of it that reads found bad so far: it only grows while the source lives.
    pub(crate) fn faults(&self) -> u64 {
        match self {
            Self::Snap { track, .. } => u64::from(track.sealed.bad_chunks()),
            Self::Chain { index, track, .. } => index.reader.chain_of(*track).faults_found(*track),
        }
    }

    /// Whether a sealed chunk or a put of it starts from tick `from` to before tick `to` of its own clock: what a read over
    /// both sides reads in vain.
    pub(crate) fn starts_part_in(&self, from: i64, to: i64) -> bool {
        fn starts_in<C: ChunkTicks>(order: &ChunkOrder<C>, from: i64, to: i64) -> bool {
            let at = order.chunks.partition_point(|c| c.ticks().0 < from);
            order.chunks.get(at).is_some_and(|c| c.ticks().0 < to)
        }
        let chunk = match self {
            Self::Snap { track, .. } => starts_in(&track.sealed.by_start(), from, to),
            Self::Chain { order, .. } => starts_in(order, from, to),
        };
        chunk || self.state_from(from).is_some_and(|put| put < to)
    }

    /// The most sealed chunks of this source whose starts share one tick ([ChunkOrder::depth]).
    pub(crate) fn overlap_depth(&self) -> usize {
        match self {
            Self::Snap { track, .. } => track.sealed.by_start().depth(),
            Self::Chain { order, .. } => order.depth(),
        }
    }

    /// This source's parts that overlap `range` and that run `slot` of `owned` owns some starts of, as a stream. The
    /// source counts the clock `map` takes to the track's ([placed](crate::placed)); its track's own without one.
    pub(crate) fn stream(
        &self,
        slot: usize,
        range: Option<TickSpan>,
        owned: Arc<[Owned]>,
        map: Option<Arc<ClockMap>>,
    ) -> Box<dyn PartStream> {
        let read = match (&map, range) {
            (Some(m), Some(r)) => match crate::placed::source_range(m, r) {
                Some(read) => Some(read),
                None => return Box::new(NoParts),
            },
            _ => range,
        };
        let filter = Arc::new(Filter { range, read, owned, slot, map });
        let range = read;
        match self {
            Self::Snap { track, cache, .. } => {
                let at = if track.sealed.is_ordered() {
                    SnapAt::Listed(range.map_or((0, 0), |r| track.sealed.locate(r.start().0)))
                } else {
                    let order = track.sealed.by_start();
                    let at = range.map_or(0, |r| order.reaching(r.start().0));
                    SnapAt::Sorted(order, at)
                };
                Box::new(SnapStream {
                    track: track.clone(),
                    cache: Arc::clone(cache),
                    at,
                    filter,
                    open: true,
                })
            }
            Self::Chain { index, track, order, unsealed, suspect, state, .. } => {
                let at = range.map_or(0, |r| order.reaching(r.start().0));
                Box::new(ChainStream {
                    index: Arc::clone(index),
                    track: *track,
                    order: Arc::clone(order),
                    at,
                    filter,
                    unsealed: unsealed.clone(),
                    suspect: Arc::clone(suspect),
                    state: state.clone(),
                })
            }
        }
    }
}

/// A stream of no parts: a source whose map takes none of its ticks into the range read.
struct NoParts;

impl PartStream for NoParts {
    fn next_first(&mut self) -> Option<i64> {
        None
    }

    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        Ok(None)
    }
}

/// Which items a stream gives: those overlapping the range whose start its run owns.
struct Filter {
    /// The range read, on the track's clock
    range: Option<TickSpan>,
    /// The source ticks whose items may overlap `range`: `range` itself without `map`
    read: Option<TickSpan>,
    owned: Arc<[Owned]>,
    slot: usize,
    /// The source's clock to the track's; None when the source counts the track's clock
    map: Option<Arc<ClockMap>>,
}

/// What a filter makes of a part whose items start from `first` to `last` and reach `reach`.
enum Verdict {
    /// Every later part starts past the range.
    Past,
    /// Nothing of it shows.
    Skip,
    Read,
}

impl Filter {
    fn verdict(&self, first: i64, last: i64, reach: i64) -> Verdict {
        if let Some(r) = self.read {
            let past = if r.is_instant() { first > r.start().0 } else { first >= r.end().0 };
            if past {
                return Verdict::Past;
            }
            if reach < r.start().0 {
                return Verdict::Skip;
            }
        }
        match self.starts_on(first, last) {
            Some((first, last)) if touches(&self.owned, self.slot, first, last) => Verdict::Read,
            _ => Verdict::Skip,
        }
    }

    /// The first and last tick of the track's clock that starts from `first` to `last` of the source take, rounded
    /// outward; None where the map takes none of them.
    fn starts_on(&self, first: i64, last: i64) -> Option<(i64, i64)> {
        let last = last.max(first);
        let Some(m) = &self.map else { return Some((first, last)) };
        // no span holds the last tick: the one before it stands for it, and the end is counted as taken
        let at_end = last == i64::MAX;
        let starts = TickSpan::new(Tick(if at_end { first.min(i64::MAX - 1) } else { first }), Tick(last.saturating_add(1)));
        let on = crate::placed::span_on(m, starts.expect("ordered")).filter(|s| !s.is_instant())?;
        Some((on.start().0, if at_end { on.end().0 } else { on.end().0 - 1 }))
    }

    /// Source tick `t` on the track's clock, rounded down; None where the map takes it nowhere.
    fn on_track(&self, t: i64) -> Option<i64> {
        match &self.map {
            Some(m) => m.segment_at(Tick(t)).and_then(|s| s.map(Tick(t), Rounding::Floor)).map(|t| t.0),
            None => Some(t),
        }
    }

    /// A tick of the track's clock no item starting at source tick `t` or later maps before ([crate::placed::first_on]).
    fn first_on(&self, t: Option<i64>) -> Option<i64> {
        match &self.map {
            Some(m) => t.map(|t| crate::placed::first_on(m, t)),
            None => t,
        }
    }

    /// A part whose items start from `first` to `last` that doesn't read: a hole over the starts its run owns.
    fn damaged(&self, first: i64, last: i64, damage: Damage) -> Loaded {
        let starts = self.starts_on(first, last);
        let starts = starts.and_then(|(a, b)| TickSpan::new(Tick(a), Tick(b.saturating_add(1))));
        let spans = starts.map(|s| owned_parts(&self.owned, self.slot, s, self.range));
        Loaded::Damaged { spans: spans.unwrap_or_default(), damage }
    }

    /// Whether an item starting at a tick shows, of a part whose items start from `first` to `last`: its run owns
    /// the tick.
    fn shows(&self, first: i64, last: i64) -> impl Fn(i64) -> bool + '_ {
        let all = self
            .starts_on(first, last)
            .is_some_and(|(first, last)| owns_all(&self.owned, self.slot, first, last));
        move |t| {
            all || self
                .on_track(t)
                .and_then(|t| owner_at(&self.owned, t))
                .and_then(|i| self.owned.get(i))
                .is_some_and(|o| o.run == self.slot)
        }
    }

    /// `items` of the source on the track's clock: those the map takes somewhere that overlap the range.
    fn placed(&self, mut items: ItemColumns) -> ItemColumns {
        if let Some(m) = &self.map {
            items.map_times(|start, end| {
                let (start, end, _) = crate::placed::item_times(m, start, end)?;
                overlaps(start.0, end.0, self.range).then_some((start.0, end.0))
            });
        }
        items
    }

    /// The open items `open`, numbered from `first_ordinal`, as a part.
    fn open(&self, open: &Arc<OpenChunk>, first_ordinal: u64) -> Loaded {
        let mut items = Vec::new();
        open.items(first_ordinal, self.read, &mut items);
        self.open_items(items, open_bounds(open), OpenPart::chunk(first_ordinal, Arc::clone(open)))
    }

    /// Items `items` of the open part `open`, whose first and last start and reach are `bounds`: those of the range
    /// read.
    fn open_items(&self, mut items: Vec<EventItem>, bounds: Option<(i64, i64, i64)>, open: OpenPart) -> Loaded {
        let Some((f, l, _)) = bounds else {
            return Loaded::Items {
                items: self.placed(ItemColumns::from_items(items, 0)),
                open: None,
                again: None,
            };
        };
        if self.map.is_some() {
            let shows = self.shows(f, l);
            items.retain(|i| shows(i.start));
        } else if !owns_all(&self.owned, self.slot, f, l) {
            keep_owned(&mut items, &self.owned, self.slot);
        }
        Loaded::Items {
            items: self.placed(ItemColumns::from_items(items, 0)),
            open: Some(Arc::new(open)),
            again: None,
        }
    }
}

/// The first start of a part that shows, of the next sealed chunk and of the open items: None for neither.
fn next_of(sealed: Option<i64>, open: Option<i64>) -> Option<i64> {
    match (sealed, open) {
        (Some(s), Some(o)) => Some(s.min(o)),
        (s, o) => s.or(o),
    }
}

/// Whether the open items come before the next sealed chunk: their first start is earlier.
fn open_first(sealed: Option<i64>, open: Option<i64>) -> bool {
    open.is_some_and(|o| sealed.is_none_or(|s| o < s))
}

/// A sealed chunk of a snapshot read through `cache` as a part, decoded again the same way when let go.
fn snap_chunk(cache: &Arc<ChunkCache>, track: &TrackSnapshot, c: &ChunkLoc, filter: &Arc<Filter>) -> Result<Loaded, StoreError> {
    let id = track.id;
    let read = move |cache: &ChunkCache, cell: &Cell, c: &ChunkLoc, filter: &Filter, from: usize| -> Result<Loaded, StoreError> {
        let parsed = match cache.checked(id, c, cell)? {
            Ok(parsed) => parsed,
            Err(damage) => return Ok(filter.damaged(c.first_tick, c.last_tick, damage)),
        };
        let items = decode_items(&parsed, from, filter.read, &filter.shows(c.first_tick, c.last_tick))?;
        Ok(Loaded::Items { items: filter.placed(items), open: None, again: None })
    };
    let cell = track.sealed.cell(c);
    let mut loaded = read(cache, &cell, c, filter, 0)?;
    if let Loaded::Items { again, .. } = &mut loaded {
        let (cache, c, filter, held) = (Arc::clone(cache), c.clone(), Arc::clone(filter), cell.clone());
        *again = Some(Sealed {
            again: Box::new(move |from| read(&cache, &cell, &c, &filter, from)),
            readable: Box::new(move || held.get().answer(false) == Answer::Read),
        });
    }
    Ok(loaded)
}

/// Where a [SnapStream] is among its sealed chunks.
enum SnapAt {
    /// The list's own place: its order is order of start
    Listed((usize, usize)),
    /// An index into the chunks sorted by start, for a list whose chunks overlap
    Sorted(Arc<ChunkOrder<ChunkLoc>>, usize),
}

/// A [Source::Snap] as a stream.
struct SnapStream {
    track: TrackSnapshot,
    cache: Arc<ChunkCache>,
    at: SnapAt,
    filter: Arc<Filter>,
    /// The open chunk is still to come
    open: bool,
}

impl SnapStream {
    fn chunk(&self) -> Option<&ChunkLoc> {
        match &self.at {
            SnapAt::Listed(pos) => self.track.sealed.at(*pos),
            SnapAt::Sorted(order, i) => order.chunks.get(*i),
        }
    }

    fn step(&mut self) {
        match &mut self.at {
            SnapAt::Listed(pos) => *pos = self.track.sealed.after(*pos),
            SnapAt::Sorted(_, i) => *i += 1,
        }
    }

    fn end(&mut self) {
        match &mut self.at {
            SnapAt::Listed(pos) => *pos = (usize::MAX, 0),
            SnapAt::Sorted(order, i) => *i = order.chunks.len(),
        }
    }

    /// The first start of the next sealed chunk that shows, passing over those that don't.
    fn next_sealed(&mut self) -> Option<i64> {
        while let Some(c) = self.chunk() {
            match self.filter.verdict(c.first_tick, c.last_tick, c.latest_end.max(c.last_tick)) {
                Verdict::Read => return Some(c.first_tick),
                Verdict::Skip => self.step(),
                Verdict::Past => self.end(),
            }
        }
        None
    }

    /// The first start of the open items when they show and are still to come.
    fn next_open(&mut self) -> Option<i64> {
        if self.open
            && let Some((f, l, e)) = open_bounds(&self.track.open)
            && matches!(self.filter.verdict(f, l, e), Verdict::Read)
        {
            return Some(f);
        }
        self.open = false;
        None
    }
}

impl PartStream for SnapStream {
    fn next_first(&mut self) -> Option<i64> {
        let (sealed, open) = (self.next_sealed(), self.next_open());
        self.filter.first_on(next_of(sealed, open))
    }

    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        let (sealed, open) = (self.next_sealed(), self.next_open());
        if open_first(sealed, open) {
            self.open = false;
            return Ok(Some(self.filter.open(&self.track.open, self.track.sealed.items())));
        }
        let Some(c) = self.chunk() else { return Ok(None) };
        let loaded = snap_chunk(&self.cache, &self.track, c, &self.filter)?;
        // stepped past only once loaded: a failed load is tried again
        self.step();
        Ok(Some(loaded))
    }
}

/// A chunk of a run's files as a part, decoded again the same way when let go.
fn chain_chunk(index: &Arc<RunIndex>, track: TrackId, c: &ChunkRef, filter: &Arc<Filter>) -> Result<Loaded, StoreError> {
    let read = move |index: &RunIndex, c: &ChunkRef, filter: &Filter, from: usize| -> Result<Loaded, StoreError> {
        let shows = filter.shows(c.first_tick, c.last_tick);
        Ok(match index.reader.chain_of(track).chunk_columns(track, c, from, filter.read, &shows)? {
            Err(damage) => filter.damaged(c.first_tick, c.last_tick, damage),
            Ok(items) => Loaded::Items { items: filter.placed(items), open: None, again: None },
        })
    };
    let mut loaded = read(index, c, filter, 0)?;
    if let Loaded::Items { again, .. } = &mut loaded {
        let readable = index.reader.chain_of(track).readable(track, c)?;
        let (index, c, filter) = (Arc::clone(index), *c, Arc::clone(filter));
        *again = Some(Sealed {
            again: Box::new(move |from| read(&index, &c, &filter, from)),
            readable,
        });
    }
    Ok(loaded)
}

/// A [Source::Chain] as a stream.
struct ChainStream {
    index: Arc<RunIndex>,
    track: TrackId,
    order: Arc<ChunkOrder<ChunkRef>>,
    at: usize,
    filter: Arc<Filter>,
    unsealed: Option<(u64, Arc<OpenChunk>)>,
    suspect: Arc<[u64]>,
    state: Option<Arc<StatePart>>,
}

impl ChainStream {
    fn next_sealed(&mut self) -> Option<i64> {
        while let Some(c) = self.order.chunks.get(self.at) {
            match self.filter.verdict(c.first_tick, c.last_tick, c.latest_end.max(c.last_tick)) {
                Verdict::Read => return Some(c.first_tick),
                Verdict::Skip => self.at += 1,
                Verdict::Past => self.at = self.order.chunks.len(),
            }
        }
        None
    }

    fn next_open(&mut self) -> Option<i64> {
        let bounds = match (&self.unsealed, &self.state) {
            (_, Some(part)) => state_bounds(part),
            (Some((_, open)), None) => open_bounds(open),
            (None, None) => None,
        };
        if let Some((f, l, e)) = bounds
            && matches!(self.filter.verdict(f, l, e), Verdict::Read)
        {
            return Some(f);
        }
        (self.unsealed, self.state) = (None, None);
        None
    }
}

impl PartStream for ChainStream {
    fn next_first(&mut self) -> Option<i64> {
        let (sealed, open) = (self.next_sealed(), self.next_open());
        self.filter.first_on(next_of(sealed, open))
    }

    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        let (sealed, open) = (self.next_sealed(), self.next_open());
        if open_first(sealed, open) {
            if let Some(part) = self.state.clone() {
                // taken once read: a read that fails is tried again
                let chain = self.index.reader.chain_of(self.track);
                let (part, items) = chain.state_part_items(self.track, part, self.filter.read, true)?;
                (self.unsealed, self.state) = (None, None);
                let bounds = state_bounds(&part);
                return Ok(Some(self.filter.open_items(
                    items,
                    bounds,
                    OpenPart { first_ordinal: 0, starts: OpenStarts::State(part) },
                )));
            }
            let (first, open) = self.unsealed.take().expect("next_open found the unsealed items");
            let mut loaded = self.filter.open(&open, first);
            if let Loaded::Items { items, .. } = &mut loaded
                && !self.suspect.is_empty()
            {
                items.mark_suspect(&self.suspect);
            }
            return Ok(Some(loaded));
        }
        let Some(c) = self.order.chunks.get(self.at) else { return Ok(None) };
        let loaded = chain_chunk(&self.index, self.track, c, &self.filter)?;
        // stepped past only once loaded: a failed load is tried again
        self.at += 1;
        Ok(Some(loaded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(root: &std::path::Path) -> Arc<RunIndex> {
        let (path, project) = crate::project::unit_projects::project_at(root);
        project.close().expect("close");
        Arc::new(RunIndex::new(
            RunReader::open(&path, RunId { record: [0; 16], nonce: 0 }, crate::ReadMode::Prefix)
                .expect("a run the project doesn't hold reads as an empty run"),
            None,
            Arc::new(RunHold),
        ))
    }

    /// A chunk of the ticks given: first start, last start, latest end, first item.
    impl ChunkTicks for (i64, i64, i64, u64) {
        fn ticks(&self) -> (i64, i64, i64, u64) {
            *self
        }
    }

    /// The tick after the last one does not exist (FEED-7).
    #[test]
    fn chunks_that_end_at_the_last_tick_are_counted() {
        const LAST: i64 = i64::MAX;
        let depth = |chunks: &[(i64, i64, i64, u64)]| ChunkOrder::new(chunks.iter()).depth();
        assert_eq!(depth(&[(LAST, LAST, LAST, 0)]), 1, "one item at the last tick");
        assert_eq!(depth(&[(LAST, LAST, LAST, 0), (LAST, LAST, LAST, 1), (LAST, LAST, LAST, 2)]), 3, "several there");
        assert_eq!(depth(&[(0, 5, LAST, 0), (6, LAST, LAST, 1)]), 1, "spans that end there, one after the other");
        assert_eq!(depth(&[(0, 5, 5, 0), (5, 9, 9, 1), (10, 12, 12, 2)]), 2, "a tick cut into two chunks");
        assert_eq!(depth(&[]), 0, "no chunk");
    }

    #[test]
    fn the_least_recently_used_run_goes_first() {
        let root = tempfile::tempdir().expect("scratch");
        let mut r = Readers::default();
        let id = |n: usize| RunId { record: [0; 16], nonce: n as u64 + 1 };
        let i = index(root.path());
        let stamp = Stamp(0, 0, 0, 0, false, 0);
        for n in 0..RUN_READERS_MAX {
            r.put(id(n), Arc::clone(&i), stamp);
        }
        assert!(r.get(id(0)).is_some(), "used again");
        r.put(id(RUN_READERS_MAX), Arc::clone(&i), stamp);
        assert_eq!(r.len(), RUN_READERS_MAX);
        assert!(r.get(id(0)).is_some(), "kept: used last but one");
        assert!(r.get(id(1)).is_none(), "the least recently used went");
    }
}
