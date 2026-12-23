//! What the inspector's Storage section shows of a track (TL-349): its file read like a page, its chunks along time,
//! and how its columns pack.
//!
//! [`StorageReader`] reads it, off the UI's thread, and reads on where it stopped while the run is written. Everything
//! in a [`Storage`] is bounded, whatever the file's size and the track's length.

mod file;
mod joined;
mod pack;
mod time;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{
    Change, ChunksExplain, EXPLAIN_COLUMNS_MAX, HeldRun, LAYOUT_SPANS_MAX, LaneTrack, LayoutFold, PieceSources, Store, StoreError,
    Subscription, Timeline, Tracks,
};
use eventfull_time::{Clock, Tick, TickSpan};
use ww_tape::{ItemNum, ItemsOwned, Ratio64, SampleShape, TrackDefOwned, TrackKindOwned};

use file::FileFold;
pub use file::{
    FILE_CELLS_MAX, FILE_CHUNKS_MAX, FileChunk, FilePicture, FileUse, LEVEL_BLOCKS_MAX, LevelBlock, LevelStrip, Owner, SummaryLevel, Taken,
};
pub use pack::{OwnerRow, PackRow, Part};
pub use time::{OpenItems, TILE_MAP_COLUMNS, TILE_MAP_ROWS_MAX, TileMap, TimeBox, TimeStrip};

/// Strips of runs shown before the older ones are asked for.
pub const STRIPS_SHOWN: usize = 8;

/// Which track's storage is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageAsk {
    /// The track, as a lane shows it.
    pub lane: LaneTrack,
    /// The run whose file is shown.
    pub run: RunId,
    /// The strips of every run, not only the newest [`STRIPS_SHOWN`].
    pub every_run: bool,
}

/// Where a track's bytes are.
#[derive(Debug, Clone)]
pub struct Storage {
    /// The lane's clock, which every tick here counts on; None where no run read defines it.
    pub clock: Option<Clock>,
    /// The run is kept in memory: its blocks have no file.
    pub in_memory: bool,
    /// The track has a stream file of its own; else its chunks lie in the project's file.
    pub own_file: bool,
    /// The file the shown run's chunks are in.
    pub file: FilePicture,
    /// The track's summary levels along time.
    pub levels: Vec<LevelStrip>,
    /// The chunks of each run along time, the newest run first.
    pub strips: Vec<TimeStrip>,
    /// The older runs without a strip yet.
    pub older: Vec<RunId>,
    /// A grid's chunks over its axis.
    pub tiles: Option<TileMap>,
    /// How the parts pack.
    pub parts: Vec<PackRow>,
    /// What everything takes of the file.
    pub owners: Vec<OwnerRow>,
    /// What is wrong with the file, a line each.
    pub damage: Vec<String>,
}

impl Storage {
    /// The bytes of the track's own chunks.
    pub fn chunk_bytes(&self) -> u64 {
        self.taken(Owner::Chunks)
    }

    /// The bytes of the track in this file, its summaries too.
    pub fn track_bytes(&self) -> u64 {
        self.chunk_bytes() + self.taken(Owner::Summaries)
    }

    fn taken(&self, owner: Owner) -> u64 {
        self.owners.iter().find(|o| o.owner == owner).map_or(0, |o| o.taken.bytes)
    }

    /// From the first tick of any strip to the last.
    pub fn extent(&self) -> Option<(i64, i64)> {
        self.strips.iter().filter_map(TimeStrip::extent).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }
}

/// What has been walked of a file.
#[derive(Debug)]
struct Walk {
    fold: LayoutFold,
    file: FileFold,
    /// What the file looked like: whether it was pruned, how much of it is damaged, how many items it dropped
    of: (bool, usize, u64),
}

/// Reads a track's [`Storage`], and what was written since, the next time it is asked.
pub struct StorageReader {
    changes: Subscription,
    held: BTreeMap<RunId, HeldRun>,
    walk: Kept,
}

/// The walk kept, with the track and the run it is of.
type Kept = Option<(TrackId, RunId, Walk)>;

impl fmt::Debug for StorageReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StorageReader")
            .field("held", &self.held)
            .field("walk", &self.walk)
            .finish_non_exhaustive()
    }
}

impl StorageReader {
    /// A reader that has read nothing yet.
    pub fn new(store: &Store) -> Self {
        Self { changes: store.subscribe(), held: BTreeMap::new(), walk: None }
    }

    /// Reads what `ask` names. It reads files: never on the thread that draws.
    ///
    /// # Errors
    ///
    /// The shown run does not read. An older one that does not says so in its strip.
    pub fn read(&mut self, store: &Store, tracks: &Tracks, ask: StorageAsk) -> Result<Storage, StoreError> {
        // a run closed, pruned or put is opened anew
        if self.changes.take().iter().any(|c| !matches!(c, Change::Track { .. })) {
            self.held.clear();
        }
        let track = ask.lane.track;
        let timeline = store.timeline_apart(tracks.apart())?;
        let mut runs: Vec<RunId> = Vec::new();
        for l in timeline.lane_layers(ask.lane).iter().rev() {
            if !runs.contains(&l.run) {
                runs.push(l.run);
            }
        }
        if !runs.contains(&ask.run) {
            runs.insert(0, ask.run);
        }
        let shown = if ask.every_run { runs.len() } else { STRIPS_SHOWN };
        let mut older = runs.split_off(runs.len().min(shown));
        // the run whose file is shown always has its strip
        if let Some(i) = older.iter().position(|r| *r == ask.run) {
            runs.push(older.remove(i));
        }
        self.held.retain(|r, _| runs.contains(r));

        let held = hold(&mut self.held, &mut self.walk, store, ask.run)?;
        let place = placed(&timeline, ask.lane, ask.run)?;
        let chain = held.chain_of(track);
        let def = chain.described().track_by_id(track);
        let walk = walk_on(&mut self.walk, held, (track, ask.run), def)?;
        let mut file = walk.file.picture(walk.fold.tail());
        for c in &mut file.chunks {
            c.ticks = place.ticks(c.ticks);
        }
        let mut levels = walk.file.levels();
        for b in levels.iter_mut().flat_map(|l| &mut l.list) {
            b.ticks = place.ticks(b.ticks);
        }
        let index = if def.is_some_and(eventfull_store::describe::is_grid) {
            Some(chain.grid_index(track)?)
        } else {
            None
        };
        let relations: Vec<String> = def.iter().flat_map(|d| &d.relations).map(|r| r.name.clone()).collect();
        let mut out = Storage {
            clock: def.and_then(|d| chain.described().clocks.get(&d.clock.get())).cloned(),
            in_memory: chain.sources().in_memory(),
            own_file: held.streams.contains_key(&track),
            file,
            levels,
            strips: Vec::new(),
            older,
            tiles: index.as_ref().and_then(|i| TileMap::of(i, &place)),
            parts: pack::rows(&walk.file, &relations, index.as_ref().and_then(|i| pack::cells_plain(i))),
            owners: pack::owners(walk.file.taken(), tracks),
            damage: chain.damage().into_iter().map(|d| StoreError::Damaged(d).to_string()).collect(),
        };
        let lane_clock = tracks.get(ask.lane).map(|f| f.clock);
        for run in runs {
            let strip = hold(&mut self.held, &mut self.walk, store, run).and_then(|held| {
                let clocks = &held.chain_of(track).described().clocks;
                if let Some(c) = clocks.values().find(|c| Some(c.key()) == lane_clock) {
                    out.clock = Some(c.clone());
                }
                let place = placed(&timeline, ask.lane, run)?;
                strip(store, (held, run, track), &place, (run == ask.run).then_some(&out.file))
            });
            let strip = strip.unwrap_or_else(|e| TimeStrip::failed(run, e.to_string()));
            out.file.mark_damaged(&strip.boxes);
            out.strips.push(strip);
        }
        Ok(out)
    }
}

/// Run `run` in `held`, read on to what was written to it since the last time; `walk` goes when it was of other files.
fn hold<'h>(held: &'h mut BTreeMap<RunId, HeldRun>, walk: &mut Kept, store: &Store, run: RunId) -> Result<&'h HeldRun, StoreError> {
    let followed = held.get_mut(&run).is_some_and(|h| {
        let after = store.refresh_held(h);
        after.failed.is_none() && !after.shared_stale && after.stale.is_empty()
    });
    if !followed {
        // a run opened anew may be of other files than those walked
        if walk.as_ref().is_some_and(|(_, r, _)| *r == run) {
            *walk = None;
        }
        held.insert(run, store.read_run(run)?);
    }
    Ok(held.get(&run).expect("held above where it was not"))
}

/// Where `run`'s ticks lie on `lane`'s clock.
fn placed(timeline: &Timeline, lane: LaneTrack, run: RunId) -> Result<time::Placed, StoreError> {
    let track = timeline.lane(lane)?;
    Ok(time::Placed(timeline.place(&track, run)?))
}

/// The walk over the file of `track` in `run`, taken on to its end.
fn walk_on<'w>(
    kept: &'w mut Kept,
    held: &HeldRun,
    (track, run): (TrackId, RunId),
    def: Option<&TrackDefOwned>,
) -> Result<&'w Walk, StoreError> {
    let chain = held.chain_of(track);
    let dropped = if def.is_some() { chain.dropped(track)? } else { None };
    let of = (chain.is_pruned(), chain.damage().len(), dropped.map_or(0, |d| d.items.end));
    let stands = |w: &(TrackId, RunId, Walk)| (w.0, w.1) == (track, run) && w.2.of == of;
    if !kept.as_ref().is_some_and(stands) {
        let numbers: BTreeSet<u32> = chain
            .described()
            .tracks
            .values()
            .filter(|d| track_def_id(d) == track)
            .map(|d| d.number.get())
            .collect();
        let file = FileFold::new(track, numbers, sample_bytes(def));
        *kept = Some((track, run, Walk { fold: LayoutFold::new(2), file, of }));
    }
    let (.., walk) = kept.as_mut().expect("set above where it was not");
    while !chain.fold_layout_with(&mut walk.fold, LAYOUT_SPANS_MAX, |s| walk.file.add(s))? {}
    Ok(walk)
}

/// The plain bytes of a sample of `def`.
fn sample_bytes(def: Option<&TrackDefOwned>) -> file::SampleBytes {
    let each = def.and_then(|d| {
        let (TrackKindOwned::Series(s), ItemsOwned::Numbers { element, .. }) = (&d.kind, &d.items) else {
            return None;
        };
        if !s.axes.is_empty() {
            return None;
        }
        let lanes = SampleShape::new(*element, s.channels.0).lanes()?;
        Some(u64::from(element.container_bits()) * u64::from(lanes) / 8)
    });
    each.map_or(file::SampleBytes::Unknown, file::SampleBytes::Each)
}

/// The strip of `track` in `run`.
fn strip(
    store: &Store,
    (held, run, track): (&HeldRun, RunId, TrackId),
    place: &time::Placed,
    file: Option<&FilePicture>,
) -> Result<TimeStrip, StoreError> {
    let chain = held.chain_of(track);
    let explain = explain(store, (held, run, track))?;
    let mut strip = explain.map_or_else(
        || TimeStrip {
            run,
            boxes: Vec::new(),
            open: None,
            dropped: Vec::new(),
            pruned: false,
            failed: None,
        },
        |e| TimeStrip::of(run, &e, place, file),
    );
    strip.pruned = chain.is_pruned();
    let evicted = store.evicted(run, track);
    strip.dropped = evicted.iter().map(|e| place.ticks((e.span.start().0, e.span.end().0))).collect();
    if let Some(d) = chain.dropped(track)?.filter(|_| evicted.is_empty()) {
        strip
            .dropped
            .push(place.ticks((d.last_tick_dropped, d.first_tick_held.unwrap_or(d.last_tick_dropped))));
    }
    Ok(strip)
}

/// The chunks of `track` in `run` in at most [`EXPLAIN_COLUMNS_MAX`] groups; None for a track without items.
fn explain(store: &Store, (held, run, track): (&HeldRun, RunId, TrackId)) -> Result<Option<ChunksExplain>, StoreError> {
    let chain = held.chain_of(track);
    let series = match chain.described().track_by_id(track) {
        Some(d) if eventfull_store::describe::is_grid(d) => {
            let steps = chain.grid_index(track)?.items();
            return chain.explain_grid(track, steps, EXPLAIN_COLUMNS_MAX).map(Some);
        }
        Some(TrackDefOwned { kind: TrackKindOwned::Series(s), .. }) => Some(s.period),
        _ => None,
    };
    if let Some(period) = series {
        let first = chain.dropped(track)?.map_or(0, |d| d.items.end);
        let end = chain.sealed_end(track)?.items.max(first);
        let mut explain = chain.series_reads(track)?.explain(first..end, EXPLAIN_COLUMNS_MAX);
        explain.open = open_samples(store, (run, track), period, explain.groups.last().map_or(first, |g| g.ordinals.1));
        return Ok(Some(explain));
    }
    // a run being written keeps its newest items in memory alone
    let live = store.snapshot()?;
    let reads = match live.runs.get(&run).and_then(|r| r.tracks.get(&track)) {
        Some(t) => t.reads(Arc::clone(store.cache()))?,
        None => chain.event_reads(track)?,
    };
    let Some(((first, last), end)) = reads.extent().zip(reads.latest_end()) else {
        return Ok(None);
    };
    let span = TickSpan::new(Tick(first), Tick(last.max(end).saturating_add(1)));
    Ok(span.map(|s| reads.explain(s, EXPLAIN_COLUMNS_MAX)))
}

/// The samples from number `from` on that the writer of `run` has in no chunk yet: how many, the first one's tick and
/// the last one's.
fn open_samples(store: &Store, (run, track): (RunId, TrackId), period: Ratio64, from: u64) -> Option<(u64, i64, i64)> {
    let all = store.open_series(run)?;
    let open = all.get(&track)?;
    let samples = open.samples();
    // those a seal wrote since the frames were taken are in a chunk
    let first = samples.start.max(from);
    let last = samples.end.checked_sub(1).filter(|l| *l >= first)?;
    let tick = |i| open.grid().tick(period, ItemNum::new(i));
    Some((samples.end - first, tick(first)?, tick(last)?))
}
