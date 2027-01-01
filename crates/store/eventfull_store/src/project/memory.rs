//! A project kept in memory ([ProjectFile::memory](crate::ProjectFile::memory)): its pieces are memory tapes, one per
//! piece, cut by bytes, the oldest dropped once they hold more than the project's [MemoryBound], or kept until it spills.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use eventfull_core::{EntryRef, EvictedOwned, EvictedTrack, PathEditOwned, ProjectModel, RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::ByteSource;
use ww_tape::sink::MemError;
#[cfg(test)]
use ww_tape::sink::MemPieces;

use super::own_chains::{Items, OwnAsk, OwnChains, OwnKey, OwnTold};
use super::own_copy::SentAs;
use crate::error::StoreError;
use crate::live::{LiveRun, MemoryHome};
use crate::sink::{MemTapes, SinkError};

/// The bound of a memory project ([ProjectFile::memory](crate::ProjectFile::memory)).
///
/// It bounds the bytes of the project's pieces, and [MemoryBound::when_full] says what happens past it: the oldest
/// pieces are dropped, or, for a project kept whole, new data is refused until it spills to disk
/// ([Store::spill](crate::Store::spill)).
///
/// Dropping, held bytes stay at most the bound plus the piece being written. A piece is cut at
/// [ProjectOptions::memory_cut_bytes](crate::ProjectOptions::memory_cut_bytes), else at
/// [ProjectOptions::cut](crate::ProjectOptions::cut) bytes, but never past an eighth of the bound or
/// [MEMORY_PIECE_BYTES_MAX], counted past the definitions it carries at its head; the bound counts whole pieces, those
/// definitions too. What the writer and each reader in the process keep per chunk, block, record or piece (verdict
/// cells, group sums, chunk lists, directories, caches) goes when its piece is dropped, so the process's memory stops
/// growing once the bound is first reached, but for the entry ww_tape keeps for each piece ever cut (CORE-99). The
/// bound does not cover what stays per track or per definition, the caches' own bounds
/// ([ChunkCache](crate::ChunkCache), [SERIES_BLOCKS_KEPT](crate::SERIES_BLOCKS_KEPT)) filled with pieces held, the
/// open chunks, the entries kept for undo, what the writer keeps of a state track's puts to show them live (about 48 bytes a put and its item, until
/// the piece after its own is dropped), the memory ww_tape takes for a piece past its bytes (blocks of 2 MiB), live
/// snapshots a caller keeps (each holds what it names), nor the pieces a reader not refreshed since a drop still holds: a
/// [MemoryChain](crate::MemoryChain) lets go of them at its next rescan.
///
/// Dropping stops before the first piece with data of a run that a path or an older version of one names
/// ([ProjectModel::runs_of_paths](eventfull_core::ProjectModel::runs_of_paths)): the pieces are one chain, so none goes
/// from its middle. Once the pieces from there on hold more than the bound, new data is refused
/// ([RunRefused::KeptByPath](crate::RunRefused::KeptByPath)) until no version names such a run or the project spills;
/// past three quarters of it the project shows as [MemoryHeld::warned].
///
/// The pieces of memory-only tracks ([SeriesChain::Memory](crate::SeriesChain::Memory)) are not among them: their own bound
/// drops the oldest whatever a path names, so a table with a column on such a track loses its first rows.
///
/// The pieces of a track in a chain of its own ([SeriesChain::Pieces](crate::SeriesChain::Pieces),
/// [EventsChain::Pieces](crate::EventsChain::Pieces)) are among them: the oldest finished piece of any chain goes first. A keep
/// rule of such a track lets go of its pieces before, and the bound stands above it.
///
/// Each piece carries the project's state, which the bound counts in each: so the state takes at most a quarter of the bound,
/// or [ProjectOptions::state_bytes_max](crate::ProjectOptions::state_bytes_max) where that is less. A call that adds to it
/// past that is refused ([Refused::StateFull](crate::Refused::StateFull)).
///
/// Kept whole, a piece is cut at those bytes or an eighth of the bound, whichever is less. A spill copies whole pieces into
/// the file, so they are no smaller than they need to be; the pieces after it are cut as those of a project file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryBound {
    /// Bytes the project's pieces may hold, at least [MEMORY_BYTES_MIN].
    pub bytes_max: u64,
    /// What happens past [Self::bytes_max].
    pub when_full: WhenFull,
}

/// What a memory project does once its pieces hold its [MemoryBound::bytes_max].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WhenFull {
    /// The oldest pieces are dropped, up to the first a path needs ([MemoryBound]).
    #[default]
    DropOldest,
    /// Nothing is dropped: past the bound a write of data is refused ([Refused::MemoryFull](crate::Refused::MemoryFull))
    /// until a spill frees the memory; a run's entries, its close among them, still go in. Past `warn_bytes` the
    /// project shows as [MemoryHeld::warned]; the write that passes it raises the store's subscribers, as every write
    /// does.
    Keep {
        /// Bytes past which the project shows as warned, at most the bound.
        warn_bytes: u64,
    },
}

impl MemoryBound {
    /// A bound of `bytes_max` that drops the oldest pieces past it.
    pub const fn dropping(bytes_max: u64) -> Self {
        Self { bytes_max, when_full: WhenFull::DropOldest }
    }

    /// A bound of `bytes_max` that keeps every piece and refuses data past it, warned past `warn_bytes`.
    pub const fn keeping(bytes_max: u64, warn_bytes: u64) -> Self {
        Self { bytes_max, when_full: WhenFull::Keep { warn_bytes } }
    }

    /// Bytes of state its pieces carry at most: a quarter of the bound.
    pub(crate) const fn state_bytes_max(self) -> u64 {
        self.bytes_max / 4
    }

    /// Whether the project keeps every piece ([WhenFull::Keep]).
    pub const fn keeps(self) -> bool {
        matches!(self.when_full, WhenFull::Keep { .. })
    }

    /// Bytes a piece is cut at: an eighth of the bound, and at most [MEMORY_PIECE_BYTES_MAX] for a bound that drops.
    pub(crate) fn piece_bytes_max(self) -> u64 {
        match self.when_full {
            WhenFull::DropOldest => (self.bytes_max / 8).min(MEMORY_PIECE_BYTES_MAX),
            WhenFull::Keep { .. } => self.bytes_max / 8,
        }
    }

    /// Bytes a summary block holds at most: a sixteenth of a piece, so the blocks a cut writes stay within a piece's
    /// cut.
    pub(crate) fn summary_block_bytes_max(self) -> u32 {
        u32::try_from(self.piece_bytes_max() / 16).unwrap_or(u32::MAX)
    }
}

/// Default of [MemoryBound::bytes_max]: 32 MiB.
pub const MEMORY_BYTES_DEFAULT: u64 = 32 << 20;

/// Least [MemoryBound::bytes_max]: 1 MiB, pieces cut at 128 KiB past the definitions each carries, eventfull_core's
/// bundle the largest of them.
pub const MEMORY_BYTES_MIN: u64 = 1 << 20;

/// Most bytes a piece of a memory project is cut at: 1 MiB, so a drop lets go of a bounded part of the project
/// whatever its bound.
pub const MEMORY_PIECE_BYTES_MAX: u64 = 1 << 20;

/// Most bytes of sample values in a chunk of a memory-only track ([crate::SeriesChain::Memory]): 64 KiB.
///
/// Whatever the run's chunk bytes, the bound counts all but that of a track written and drops in steps of it.
pub const MEMORY_CHUNK_BYTES_MAX: u64 = 64 << 10;

impl Default for MemoryBound {
    fn default() -> Self {
        Self::dropping(MEMORY_BYTES_DEFAULT)
    }
}

/// What a memory project holds now and what its bound dropped ([RunWriter::memory_held](crate::RunWriter::memory_held)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryHeld {
    /// Bytes of the pieces held, those being written too, and those of tracks in chains of their own. A state track's
    /// puts count once they are placed, which [ProjectFile::flush](crate::ProjectFile::flush) waits for.
    pub bytes: u64,
    /// Pieces held.
    pub pieces: u64,
    /// The seq of the oldest piece held of the shared chain: pieces before it were dropped.
    pub first_piece: u64,
    /// Pieces dropped, oldest first, since the project started: past its bound, not by a keep rule.
    pub dropped_pieces: u64,
    /// Bytes of the pieces dropped.
    pub dropped_bytes: u64,
    /// Data will be refused soon: a project kept whole holds more than its warning bytes ([WhenFull::Keep]), or one that
    /// drops keeps more than three quarters of its bound for a path ([Store::memory_kept](crate::Store::memory_kept)).
    pub warned: bool,
    /// Data is refused until it spills: a project kept whole holds its bound ([WhenFull::Keep]), or one that drops
    /// holds more than it in pieces a path keeps.
    pub full: bool,
}

/// What a memory project that drops its oldest pieces keeps for a path ([Store::memory_kept](crate::Store::memory_kept)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryKept {
    /// The run whose first piece is the oldest that stays.
    pub run: RunId,
    /// The path whose value, or an older version of it, names the run.
    pub path: String,
    /// Bytes of that piece and all after it, the one being written too.
    pub bytes: u64,
    /// The bound's bytes.
    pub bytes_max: u64,
    /// Bytes of [Self::bytes] past the bound: 0 while data is taken.
    pub over: u64,
}

/// The runs whose data the paths of `model` need, each with such a path: what [Ring::set_needed] takes.
pub(crate) fn needed_by(model: &ProjectModel) -> BTreeMap<RunId, String> {
    model.runs_with_data().into_iter().map(|(run, path)| (run, path.to_owned())).collect()
}

/// Whether taking back or bringing back entry `of` may change the runs the paths of `model` need: the edit it leads to names
/// one, or is not known.
pub(crate) fn changes_needed(model: &ProjectModel, of: EntryRef) -> bool {
    let mut at = of;
    // an entry names one applied before it, so this ends
    while let Some(call) = model.call_of(at) {
        match call.of() {
            Some(before) => at = before,
            None => return call.path_edits().iter().filter_map(PathEditOwned::value).any(|v| !v.runs.is_empty()),
        }
    }
    true
}

/// What the chunks of each run's track placed in a piece held, by run and track id.
pub(crate) type Starts = BTreeMap<(RunId, u64), InPiece>;

/// The chunks of one track placed in a piece: the first and last start of their items, and how many there are.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InPiece {
    first: i64,
    last: i64,
    items: u64,
    chunks: u64,
}

impl InPiece {
    /// `chunks` chunks of `items` items, started from the first to the last of `starts`.
    pub(super) fn of((first, last): (i64, i64), items: u64, chunks: u64) -> Self {
        Self { first, last, items, chunks }
    }

    fn join(&mut self, other: Self) {
        self.first = self.first.min(other.first);
        self.last = self.last.max(other.last);
        // the counts of a piece loaded from bytes are what the bytes say
        self.items = self.items.saturating_add(other.items);
        self.chunks = self.chunks.saturating_add(other.chunks);
    }
}

/// Count in `starts` a chunk of the run and track `key`, its `items` starting from `first` to `last`.
pub(crate) fn place_in(starts: &mut Starts, key: (RunId, u64), (first, last): (i64, i64), items: u64) {
    let placed = InPiece { first, last, items, chunks: 1 };
    starts.entry(key).and_modify(|p| p.join(placed)).or_insert(placed);
}

/// What a memory bound dropped of one track since the project started: whole chunks, counted exactly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DroppedOf {
    /// Items (samples in a series) of the chunks dropped.
    pub items: u64,
    /// Chunks dropped.
    pub chunks: u64,
}

/// The pieces of a memory project, its oldest dropped while they hold more than the bound, or kept and the project
/// marked full ([WhenFull]).
pub(crate) struct Ring {
    pub(crate) tapes: MemTapes,
    bytes_max: u64,
    when_full: WhenFull,
    /// Kept whole, the pieces in memory held more than the warning bytes at the last cut or spill; dropping, those
    /// [Self::needed] keeps held most of the bound
    warned: bool,
    /// Kept whole, the pieces in memory held the bound at the last cut or spill; dropping, those [Self::needed] keeps held
    /// more; read by writers without the lock
    full: Arc<AtomicBool>,
    /// The runs whose pieces no bound drops, nor any piece after them: those the paths need, with such a path
    needed: BTreeMap<RunId, String>,
    /// More such runs: those a writer holds for a path that does not name them yet, with that path
    held_for: BTreeMap<RunId, String>,
    dropped_pieces: u64,
    dropped_bytes: u64,
    /// For each piece a chunk was placed in, oldest first: its seq and the first and last start of each run's
    /// track with a chunk in it, by run and track id
    starts: VecDeque<(u64, Starts)>,
    /// What the pieces dropped since the last [Ring::take_evicted] held, by run and track: the ticks where their
    /// items started, up to the first start held
    evicted: BTreeMap<(RunId, u64), TickSpan>,
    /// What the pieces dropped held of each run's track since the project started
    dropped: BTreeMap<(RunId, u64), DroppedOf>,
    /// What readers in the process see of each run: its tracks drop the chunks of the pieces dropped
    lives: Vec<Weak<LiveRun>>,
    /// The newest piece seen: a newer one means a cut
    newest: Option<u64>,
    /// A piece was cut since the last [Ring::take_cut]
    cut: bool,
    /// The tracks in chains of their own: the bound counts their pieces with these
    own: OwnChains,
    /// Pieces finished so far, of every chain: what the next one finished gets
    finished: u64,
    /// The pieces held that were seen finished, by seq, each with its number among those
    finished_as: BTreeMap<u64, u64>,
}

pub(crate) fn mem_err(what: &'static str) -> impl FnOnce(MemError) -> StoreError {
    move |e| StoreError::Write(ww_tape::WriteError::Sink { what, error: SinkError::Memory(e) })
}

impl Ring {
    /// The pieces in `tapes`, bounded by `bound`.
    pub(crate) fn new(tapes: MemTapes, bound: MemoryBound) -> Self {
        Self {
            tapes,
            bytes_max: bound.bytes_max,
            when_full: bound.when_full,
            warned: false,
            full: Arc::default(),
            needed: BTreeMap::new(),
            held_for: BTreeMap::new(),
            dropped_pieces: 0,
            dropped_bytes: 0,
            starts: VecDeque::new(),
            evicted: BTreeMap::new(),
            dropped: BTreeMap::new(),
            lives: Vec::new(),
            newest: None,
            cut: false,
            own: OwnChains::new(bound.piece_bytes_max()),
            finished: 0,
            finished_as: BTreeMap::new(),
        }
    }

    /// The pieces in `tapes`, made before and taken up again, bounded by `bound`: `starts` says what each holds, oldest
    /// first, for a bound that drops.
    pub(crate) fn resumed(tapes: MemTapes, bound: MemoryBound, starts: VecDeque<(u64, Starts)>) -> Result<Self, StoreError> {
        let mut ring = Self { starts, ..Self::new(tapes, bound) };
        ring.wrote()?;
        Ok(ring)
    }

    /// The runs the paths need are `runs`, each with such a path ([needed_by]), from now on: pieces kept for others go at
    /// once past a bound that drops.
    pub(crate) fn set_needed(&mut self, runs: BTreeMap<RunId, String>) -> Result<(), StoreError> {
        if self.needed == runs {
            return Ok(());
        }
        self.needed = runs;
        self.trim()
    }

    /// `edits` were made: the paths need the data of the runs they name first too. A value replaced or removed stays as a version, so they need
    /// none less.
    pub(crate) fn need_also(&mut self, edits: &[PathEditOwned]) -> Result<(), StoreError> {
        let before = self.needed.len();
        for edit in edits {
            let (Some(path), Some(value)) = (edit.path(), edit.value()) else {
                continue;
            };
            // the others define what the value names: their data may go
            if let Some(run) = value.runs.first() {
                self.needed.entry(*run).or_insert_with(|| path.to_owned());
            }
        }
        if self.needed.len() == before { Ok(()) } else { self.trim() }
    }

    /// Hold `run` for `path`, which does not name it yet, or let go of it with none: as if the path needed it.
    pub(crate) fn hold_for(&mut self, run: RunId, path: Option<&str>) -> Result<(), StoreError> {
        match path {
            Some(path) => _ = self.held_for.insert(run, path.to_owned()),
            None if self.held_for.remove(&run).is_none() => return Ok(()),
            None => {}
        }
        self.trim()
    }

    /// The seq of the oldest piece with a chunk of a run the paths need, that run and its path: the piece and those after
    /// it stay.
    fn needed_from(&self) -> Option<(u64, RunId, &str)> {
        self.starts.iter().find_map(|(seq, starts)| {
            let needed = starts.keys().find_map(|(run, _)| self.path_of(*run));
            needed.map(|(run, path)| (*seq, run, path))
        })
    }

    /// The path that needs run `run`, with the run; None where none does.
    fn path_of(&self, run: RunId) -> Option<(RunId, &str)> {
        let path = self.needed.get(&run).or_else(|| self.held_for.get(&run))?;
        Some((run, path.as_str()))
    }

    /// What the paths keep from being dropped; None for a project kept whole, or while they need no piece held.
    pub(crate) fn kept(&self) -> Result<Option<MemoryKept>, StoreError> {
        if self.when_full != WhenFull::DropOldest {
            return Ok(None);
        }
        let from = self.needed_from();
        let mut own = 0;
        let mut of_own = None;
        for (run, bytes) in self.own.bytes_by_run() {
            if let Some((run, path)) = self.path_of(run) {
                own += bytes;
                of_own = of_own.or(Some((run, path)));
            }
        }
        let Some((run, path)) = from.map(|(_, run, path)| (run, path)).or(of_own) else {
            return Ok(None);
        };
        let mut bytes = own;
        if let Some((from, ..)) = from {
            let (keys, sizes) = self.sizes()?;
            bytes += keys.iter().zip(&sizes).filter(|(seq, _)| **seq >= from).map(|(_, size)| *size).sum::<u64>();
        }
        let bytes_max = self.bytes_max;
        Ok(Some(MemoryKept {
            run,
            path: path.to_owned(),
            bytes,
            bytes_max,
            over: bytes.saturating_sub(bytes_max),
        }))
    }

    /// Readers of run `live` see its chunks of dropped pieces go.
    pub(crate) fn add_run(&mut self, live: &Arc<LiveRun>) {
        self.lives.retain(|l| l.strong_count() > 0);
        self.lives.push(Arc::downgrade(live));
    }

    /// A chunk of track `track` of run `run`, its `items` starting from `first` to `last`, was placed in piece `seq`:
    /// a piece newer than any before means a cut, after which the oldest pieces past the bound are dropped.
    pub(crate) fn placed(&mut self, seq: u64, (run, track): (RunId, u64), (first, last): (i64, i64), items: u64) -> Result<(), StoreError> {
        if self.when_full != WhenFull::DropOldest {
            // nothing is dropped: no first tick moves, only a cut changes what the pieces hold
            return self.wrote();
        }
        let cut = self.starts.back().is_none_or(|(newest, _)| *newest < seq);
        if cut {
            self.starts.push_back((seq, BTreeMap::new()));
        }
        if let Some((_, f)) = self.starts.iter_mut().rev().find(|(s, _)| *s == seq) {
            place_in(f, (run, track), (first, last), items);
        }
        if cut || self.newest.is_none_or(|n| n < seq) {
            self.saw_cut(seq)?;
            self.trim()
        } else {
            Ok(())
        }
    }

    /// Something other than a chunk was sent (a put, records): a piece newer than any seen means a cut, after which
    /// the oldest pieces past the bound are dropped. A run of puts alone is bounded as a run of chunks is.
    pub(crate) fn wrote(&mut self) -> Result<(), StoreError> {
        let newest = self.newest_now()?;
        if let Some(n) = newest.filter(|n| self.newest.is_none_or(|seen| seen < *n)) {
            self.saw_cut(n)?;
            return self.trim();
        }
        Ok(())
    }

    /// Piece `seq` is written now: those before it are finished.
    fn saw_cut(&mut self, seq: u64) -> Result<(), StoreError> {
        (self.newest, self.cut) = (Some(seq), true);
        if self.when_full == WhenFull::DropOldest {
            for k in self.tapes.memory.keys().map_err(mem_err("listing the pieces"))? {
                if k < seq && !self.finished_as.contains_key(&k) {
                    self.finished_as.insert(k, self.finished);
                    self.finished += 1;
                }
            }
        }
        Ok(())
    }

    /// The seq of the newest piece in memory; None before the first.
    pub(crate) fn newest_now(&self) -> Result<Option<u64>, StoreError> {
        Ok(self.tapes.memory.keys().map_err(mem_err("listing the pieces"))?.last().copied())
    }

    /// The runs read in the process, when a piece was cut since the last call and the bound drops pieces: their state
    /// tracks are to know which of their puts lie in the pieces so far ([puts_placed](crate::live::LiveTrack::puts_placed)).
    pub(crate) fn take_cut(&mut self) -> Vec<Arc<LiveRun>> {
        if !std::mem::take(&mut self.cut) || self.when_full != WhenFull::DropOldest {
            return Vec::new();
        }
        self.lives.iter().filter_map(Weak::upgrade).collect()
    }

    /// Whether data is refused, read without the ring's lock: the project is kept whole and held its bound at the
    /// last cut, or drops and held more in pieces the paths need.
    pub(crate) fn full_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.full)
    }

    /// The seqs and bytes of the pieces in memory, oldest first.
    fn sizes(&self) -> Result<(Vec<u64>, Vec<u64>), StoreError> {
        let keys = self.tapes.memory.keys().map_err(mem_err("listing the pieces"))?;
        let mut sizes = Vec::with_capacity(keys.len());
        for k in &keys {
            let tape = self.tapes.memory.get(k).map_err(mem_err("listing the pieces"))?;
            sizes.push(tape.map_or(Ok(0), |t| t.size()).map_err(mem_err("sizing a piece"))?);
        }
        Ok((keys, sizes))
    }

    /// Mark a project kept whole warned and full by what its pieces in memory hold now: after a cut, and after a
    /// spill took pieces out of memory.
    pub(crate) fn recount(&mut self) -> Result<(), StoreError> {
        if let WhenFull::Keep { warn_bytes } = self.when_full {
            let held = self.bytes_held()?;
            self.warned = held > warn_bytes;
            self.full.store(held >= self.bytes_max, Ordering::Release);
        }
        Ok(())
    }

    /// Drop the oldest finished pieces while the pieces hold more than the bound; the one being written stays. A
    /// project kept whole drops nothing: it is marked full instead, as one is whose pieces past the bound the paths need.
    fn trim(&mut self) -> Result<(), StoreError> {
        if self.when_full != WhenFull::DropOldest {
            return self.recount();
        }
        self.trim_to(self.bytes_max)?;
        let kept = self.kept()?;
        self.warned = kept.as_ref().is_some_and(|k| k.bytes > self.bytes_max / 4 * 3);
        self.full.store(kept.is_some_and(|k| k.over > 0), Ordering::Release);
        Ok(())
    }

    /// Drop the oldest finished piece, whatever the bound: what a bound over several projects takes when they hold
    /// more than it together. Returns the bytes it held; 0 when only the piece being written is left, or pieces the paths
    /// need.
    pub(crate) fn drop_oldest(&mut self) -> Result<u64, StoreError> {
        let held = self.bytes()?;
        self.trim_to(held.saturating_sub(1))?;
        Ok(held - self.bytes()?)
    }

    /// Bytes of every piece, those of the tracks in chains of their own too.
    fn bytes(&self) -> Result<u64, StoreError> {
        Ok(self.sizes()?.1.iter().sum::<u64>() + self.own.bytes())
    }

    /// Bytes the pieces may hold from now on, the oldest dropped at once past them when they drop
    /// ([WhenFull::DropOldest]).
    pub(crate) fn set_bytes_max(&mut self, bytes_max: u64) -> Result<(), StoreError> {
        self.bytes_max = bytes_max;
        self.trim()
    }

    /// The pieces are `tapes` from now on, a compact's copy of those before, in one file.
    pub(crate) fn compacted(&mut self, tapes: MemTapes) -> Result<(), StoreError> {
        assert_ne!(self.when_full, WhenFull::DropOldest, "a project spilled keeps every piece");
        self.tapes = tapes;
        // the pieces are numbered anew
        self.starts.clear();
        self.finished_as.clear();
        (self.newest, self.cut) = (None, false);
        self.recount()
    }

    /// Keep every piece from now on, with no bound: a project saved goes on whole.
    pub(crate) fn keep_all(&mut self) {
        self.bytes_max = u64::MAX;
        self.when_full = WhenFull::Keep { warn_bytes: u64::MAX };
    }

    /// Whether every piece ever cut is held, and stays.
    pub(crate) fn keeps_all(&self) -> bool {
        self.bound().keeps() && self.dropped_pieces == 0
    }

    /// The bound in force now.
    pub(crate) fn bound(&self) -> MemoryBound {
        MemoryBound { bytes_max: self.bytes_max, when_full: self.when_full }
    }

    /// Bound the pieces by `bound` from now on, the oldest dropped at once past it when it drops.
    pub(crate) fn set_bound(&mut self, bound: MemoryBound) -> Result<(), StoreError> {
        self.bytes_max = bound.bytes_max;
        self.when_full = bound.when_full;
        self.own.set_piece_bytes(bound.piece_bytes_max());
        self.trim()
    }

    /// The bytes the pieces hold in memory, those of single tracks with them.
    pub(crate) fn bytes_held(&self) -> Result<u64, StoreError> {
        Ok(self.sizes()?.1.iter().sum::<u64>() + self.own.bytes())
    }

    /// The bytes the pieces may hold.
    pub(crate) fn bytes_max(&self) -> u64 {
        self.bytes_max
    }

    /// What the pieces dropped held of each track of run `run` since the project started.
    pub(crate) fn dropped_of(&self, run: RunId) -> BTreeMap<TrackId, DroppedOf> {
        self.dropped.range((run, 0)..=(run, u64::MAX)).map(|((_, t), d)| (TrackId(*t), *d)).collect()
    }

    /// Drop the oldest finished pieces while the pieces hold more than `limit`; the one being written stays, and those
    /// from the first the paths need on.
    fn trim_to(&mut self, limit: u64) -> Result<(), StoreError> {
        if self.own.is_empty() {
            return self.drop_front(usize::MAX, |held, _| held > limit);
        }
        while self.bytes()? > limit {
            // the oldest finished of both kinds, whichever chain it is in
            let (keys, _) = self.sizes()?;
            let needed = self.needed_from().map(|(seq, ..)| seq);
            let front = keys.first().filter(|k| keys.len() > 1 && needed.is_none_or(|from| **k < from));
            // one not seen finished yet is newer than all that were
            let front = front.map(|k| self.finished_as.get(k).copied().unwrap_or(u64::MAX));
            let own = self.own.oldest(|run| self.path_of(run).is_none());
            match (front, own) {
                (None, None) => break,
                (front, Some((at, key))) if front.is_none_or(|f| at < f) => self.evict_own(key, 1)?,
                _ => self.drop_front(1, |_, _| true)?,
            }
        }
        Ok(())
    }

    /// Drop the `count` oldest pieces of the track `key` in a chain of its own past the bound.
    fn evict_own(&mut self, key: OwnKey, count: usize) -> Result<(), StoreError> {
        let Some(chain) = self.own.get_mut(key) else { return Ok(()) };
        let oldest: Vec<u64> = chain.pieces.iter().take(count).map(|p| p.seq).collect();
        let gone = chain.let_go(TrackId(key.1), |p| oldest.contains(&p.seq))?;
        let mut dropped = Starts::new();
        for p in &gone {
            self.dropped_pieces += 1;
            self.dropped_bytes += p.bytes;
            if let Some(placed) = p.placed() {
                self.count_dropped(key, placed, &mut dropped);
            }
        }
        self.note_evicted(dropped);
        Ok(())
    }

    /// Count what `placed` says of track `key` as dropped, and join it to `dropped`.
    fn count_dropped(&mut self, key: OwnKey, placed: InPiece, dropped: &mut Starts) {
        let count = self.dropped.entry(key).or_default();
        count.items = count.items.saturating_add(placed.items);
        count.chunks = count.chunks.saturating_add(placed.chunks);
        dropped.entry(key).and_modify(|p| p.join(placed)).or_insert(placed);
    }

    /// Say what pieces that are gone now held, for the entries of it ([Self::take_evicted]).
    fn note_evicted(&mut self, dropped: Starts) {
        for ((run, track), InPiece { first: a, last: b, .. }) in dropped {
            // up to the first start held, so the hole meets what is left; past the last start dropped without one
            let past = b.saturating_add(1);
            let end = self.first_tick(run, Some(track)).map_or(past, |held| held.max(past));
            if let Some(span) = TickSpan::new(Tick(a), Tick(end)) {
                let e = self.evicted.entry((run, track)).or_insert(span);
                *e = e.hull(span);
            }
        }
    }

    /// Drop the oldest finished pieces whose items all belong to run `run` and start before `tick`, up to the first that
    /// holds another; pieces of no item among them go too. Nothing of a project kept whole.
    pub(crate) fn drop_before(&mut self, run: RunId, tick: i64) -> Result<(), StoreError> {
        if self.when_full != WhenFull::DropOldest {
            return Ok(());
        }
        for (key, count) in self.own.before(run, tick) {
            if self.path_of(run).is_none() {
                self.evict_own(key, count)?;
            }
        }
        self.drop_front(usize::MAX, |_, starts| {
            starts.is_none_or(|s| s.iter().all(|((r, _), p)| *r == run && p.last < tick))
        })
    }

    /// Drop at most `count` of the oldest finished pieces of the shared chain while `goes` says so of the bytes held
    /// and of what the oldest piece holds; the one being written stays, and those from the first the paths need on.
    fn drop_front(&mut self, count: usize, goes: impl Fn(u64, Option<&Starts>) -> bool) -> Result<(), StoreError> {
        let (keys, sizes) = self.sizes()?;
        let mut held: u64 = sizes.iter().sum();
        let mut first = None;
        let mut dropped = Starts::new();
        let needed = self.needed_from().map(|(seq, ..)| seq);
        for (k, size) in keys.iter().zip(&sizes).take(keys.len().saturating_sub(1).min(count)) {
            let starts = self.starts.iter().find(|(seq, _)| seq == k).map(|(_, s)| s);
            if !goes(held, starts) || needed.is_some_and(|from| *k >= from) {
                break;
            }
            if self.tapes.memory.remove(k).map_err(mem_err("dropping a piece"))? {
                held -= size;
                self.dropped_pieces += 1;
                self.dropped_bytes += size;
                first = Some(k + 1);
                self.finished_as.remove(k);
            }
            while self.starts.front().is_some_and(|(seq, _)| seq <= k) {
                let Some((_, starts)) = self.starts.pop_front() else { break };
                for (key, placed) in starts {
                    self.count_dropped(key, placed, &mut dropped);
                }
            }
        }
        self.note_evicted(dropped);
        if let Some(first) = first {
            self.lives.retain(|l| l.strong_count() > 0);
            for live in self.lives.iter().filter_map(Weak::upgrade) {
                live.drop_pieces_before(first);
            }
        }
        Ok(())
    }

    /// The [Evicted](eventfull_core::Call::Evicted) calls of what the pieces dropped since the last take, one per
    /// run, each track's stretch the ticks where the items dropped started.
    pub(crate) fn take_evicted(&mut self) -> Vec<EvictedOwned> {
        let mut out: Vec<EvictedOwned> = Vec::new();
        for ((run, track), span) in std::mem::take(&mut self.evicted) {
            let t = EvictedTrack { track: TrackId(track), span };
            match out.last_mut() {
                Some(e) if e.run == run => e.tracks.push(t),
                _ => out.push(EvictedOwned {
                    run,
                    tracks: vec![t],
                    bytes_max: exact_units::Bytes::new(self.bytes_max),
                }),
            }
        }
        out
    }

    /// Whether pieces were dropped since the last [Ring::take_evicted].
    pub(crate) fn has_evicted(&self) -> bool {
        !self.evicted.is_empty()
    }

    /// What the pieces hold now and what the bound dropped.
    pub(crate) fn held(&self) -> Result<MemoryHeld, StoreError> {
        let (keys, sizes) = self.sizes()?;
        Ok(MemoryHeld {
            bytes: sizes.iter().sum::<u64>() + self.own.bytes(),
            pieces: keys.len() as u64 + self.own.count(),
            first_piece: keys.first().copied().unwrap_or(0),
            dropped_pieces: self.dropped_pieces,
            dropped_bytes: self.dropped_bytes,
            warned: self.warned,
            full: self.full.load(Ordering::Acquire),
        })
    }

    /// The seq of the newest piece seen, 0 before the first. Pieces are dropped only once a newer one is seen.
    pub(crate) fn newest(&self) -> u64 {
        self.newest.unwrap_or(0)
    }

    /// The first tick of track `track` of run `run` in the pieces held, or of any of the run's tracks for None; None
    /// when no piece holds a chunk of it.
    pub(crate) fn first_tick(&self, run: RunId, track: Option<u64>) -> Option<i64> {
        let shared = self.starts.iter().find_map(|(_, f)| match track {
            Some(t) => f.get(&(run, t)).map(|s| s.first),
            None => f.iter().filter(|((r, _), _)| *r == run).map(|(_, s)| s.first).min(),
        });
        let of_own = self.own.of_run(run).filter(|(t, _)| track.is_none_or(|of| of == t.0));
        of_own.filter_map(|(_, c)| c.first_tick()).chain(shared).min()
    }

    /// Whether track `track` of run `run` is a state track, as readers in the process see it.
    pub(super) fn is_state(&self, run: RunId, track: TrackId) -> bool {
        let live = self.lives.iter().filter_map(Weak::upgrade).find(|l| l.run == run);
        live.and_then(|l| l.track(track)).is_some_and(|t| t.puts().is_some())
    }

    /// The tracks in chains of their own.
    pub(crate) fn own(&self) -> &OwnChains {
        &self.own
    }

    /// See [OwnChains].
    pub(super) fn own_mut(&mut self) -> &mut OwnChains {
        &mut self.own
    }

    /// A chain of its own for a new track ([OwnChains::add]).
    pub(crate) fn add_own(&mut self, ask: OwnAsk<'_>) -> Result<(MemoryHome, Arc<OwnTold>), StoreError> {
        self.own.add(ask)
    }

    /// The track `key` is in the project, its chunks sent there as `sent_as` says once its chain moves.
    pub(crate) fn own_sent_as(&mut self, key: OwnKey, sent_as: SentAs) {
        if let Some(c) = self.own.get_mut(key) {
            c.sent_as = Some(sent_as);
        }
    }

    /// The track `key` was not added after all: its chain goes.
    pub(crate) fn remove_own(&mut self, key: OwnKey) {
        self.own.remove(key);
    }

    /// The writer of the track `key` in a chain of its own wrote into piece `seq`, a chunk of `items` when given: past the
    /// bound the oldest pieces go, whichever chain they are in.
    pub(crate) fn own_wrote(&mut self, key: OwnKey, seq: u64, items: Option<Items>) -> Result<(), StoreError> {
        let Some(chain) = self.own.get_mut(key) else { return Ok(()) };
        if chain.wrote(seq, items, &mut self.finished)? {
            self.trim()
        } else {
            Ok(())
        }
    }

    /// The writer of the track `key` closed its chain.
    pub(crate) fn own_closed(&mut self, key: OwnKey) -> Result<(), StoreError> {
        let Some(chain) = self.own.get_mut(key) else { return Ok(()) };
        chain.closed(&mut self.finished)?;
        self.trim()
    }

    /// A rule let go of pieces: whether data is refused, or soon will be, is asked anew.
    pub(super) fn went(&mut self) -> Result<(), StoreError> {
        self.trim()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks::Marks;
    use ww_tape::TapeSink;

    /// A piece `seq` of `len` bytes in `tapes`, closed: the piece before the one being written.
    fn piece(tapes: &MemPieces, seq: u64, len: usize) {
        let mut sink = tapes.create(&seq).expect("a new piece");
        sink.write_all(&vec![0u8; len]).expect("written");
        sink.close().expect("closed");
    }

    #[test]
    fn pieces_cut_by_puts_alone_are_dropped_past_the_bound() {
        let tapes = MemPieces::new();
        let bound = MemoryBound::dropping(1000);
        let mut ring = Ring::new(MemTapes::new(tapes.clone(), Marks::On), bound);
        for seq in 0..5 {
            piece(&tapes, seq, 400);
            // no chunk is placed: puts and records alone filled the pieces
            ring.wrote().expect("trimmed");
        }
        let held = ring.held().expect("held");
        assert!(held.bytes <= bound.bytes_max + 400, "{held:?}");
        assert_eq!((held.first_piece, held.dropped_pieces), (3, 3), "{held:?}");
    }

    #[test]
    fn a_bound_drops_no_piece_from_the_first_a_path_needs_on() {
        let tapes = MemPieces::new();
        let mut ring = Ring::new(MemTapes::new(tapes.clone(), Marks::On), MemoryBound::dropping(1000));
        let run = |n: u8| RunId { record: [n; 16], nonce: 0 };
        ring.set_needed([(run(1), "data/a".to_owned())].into()).expect("nothing held yet");
        assert_eq!(ring.kept().expect("read"), None);
        for seq in 0..6 {
            piece(&tapes, seq, 400);
            let of = if seq == 2 { run(1) } else { run(0) };
            ring.placed(seq, (of, 0), (0, 1), 1).expect("trimmed");
            let held = ring.held().expect("held");
            assert_eq!((held.warned, held.full), (seq >= 3, seq >= 4), "warned before it is full, at piece {seq}");
        }
        let kept = MemoryKept {
            run: run(1),
            path: "data/a".to_owned(),
            bytes: 1600,
            bytes_max: 1000,
            over: 600,
        };
        assert_eq!(ring.kept().expect("read"), Some(kept));
        let held = ring.held().expect("held");
        assert_eq!((held.first_piece, held.dropped_pieces, held.full), (2, 2, true), "{held:?}");
        assert_eq!(ring.drop_oldest().expect("asked by a shared bound"), 0, "nothing may go");
        ring.set_needed(BTreeMap::new()).expect("trimmed");
        let held = ring.held().expect("held");
        assert_eq!((held.first_piece, held.dropped_pieces, held.full, held.warned), (4, 4, false, false), "{held:?}");
        assert_eq!(ring.kept().expect("read"), None);
    }
}
