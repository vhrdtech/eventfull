//! What checks found of each chunk's stored bytes: one table per project file per process.
//!
//! The table is kept for the process's life and shared by every store of the project, every reader by the index
//! opened on one of its runs, every snapshot and opened run, across a live run's hand-over to its file.
//!
//! A project file is known by its device, inode and birth time, so a symlink or a bind mount to it shares its table and
//! a new file on a freed inode does not. A salvaging reader and a reader of pieces given as bytes keep a table of their own.
//!
//! Series summary blocks have verdicts of their own in the same table, by track, level and first sample, under the
//! same rules; they are not chunk verdicts and [VerdictTable::run] leaves them out. So have a grid's blocks, by track,
//! kind, level, tile and first time step (`TileBlocks`): its tiles share item numbers.
//!
//! A verdict belongs to the stored bytes of one backing of a chunk ([Backing]): its piece file, or a piece in memory
//! that is the only copy. It is keyed by run, track, the chunk's first item and the backing; a mirror of the bytes
//! would be another backing with verdicts of its own. A copy of the bytes a cache holds has none: a cached copy that
//! fails its check is dropped and the backing read once more, and only the backing's own bytes are found bad. A read
//! that could not be made (a file that won't open, an I/O error) says nothing of the bytes.
//!
//! Verdicts only move forward, each by one atomic step: unverified, times intact, intact, failed, salvaged, damaged.
//! A read of an events chunk's times alone checks its head and time columns, not its payloads: times intact. An
//! overview counts it read, since what a count or a node says of it comes from what that read checked; a strict check
//! still reads it whole. Only a salvaging read tells salvaged from damaged; a read that doesn't salvage finds a bad
//! block failed. A damaged verdict is final for the life of the table, whatever a later read of the same bytes finds. Damaged bytes stay in
//! the file as they are: the store never repairs, rewrites, truncates or drops a damaged chunk; it reports it and
//! reads around it. What a read answers of a chunk follows from its verdict and the read's mode alone
//! (`Verdict::answer`), so the order of reads never changes an answer. An overview counts unread every chunk still
//! unverified, a chunk this process wrote too: the writer knew its items, not the bytes its backing holds.
//!
//! A strict check reads only the chunks no read checked whole yet. A verify is a check now: it reads again every chunk of its
//! range whose verdict doesn't answer damage already, an intact one too, from the backing whatever a cache keeps, so
//! bytes that went bad after a good read move their verdict forward to failed, and every read answers damage from
//! then on.
//!
//! A run's verdicts are of the piece files they were read from. A reader opened on a run's folder takes its files as
//! they are (device, inode, size and change time of each piece file): while those files are there, an unfinished piece
//! written on, every reader shares one generation of the run's verdicts and entry marks, its
//! writer's and followers' included. Once one is gone, replaced, or written again in place (a finished piece of another
//! size or change time), the next reader opened starts a new generation, unverified, and a store closes the old files
//! it kept open: a run restored from a backup, or replaced by another recording of the same id, is read as it is now. A
//! reader opened before keeps the generation of the files it read, and the entries of their index: a chunk it hasn't
//! read yet, read from the new bytes against its old entry, answers damage, never items of the other recording. A
//! change time moved alone (a touch) starts a new generation too: until the chunks are read again, a reader of it
//! counts unread what an older reader still calls damaged. Bit rot changes bytes and not the change time, so a check
//! finds the same generation's chunk bad. A file put back byte for byte with its old size and change time can't be told
//! from the one read: [VerdictTable::forget] is how an application says it restored the run.
//!
//! A verdict judges a chunk's bytes against its entry in the index: the readers of one generation of a run's files read
//! one index. Two readers of a run on one backing hold the same entries, the writer's own while it writes and the index
//! it wrote after; they differ only when the index on disk changed without its file changing (damage). The first entry
//! a chunk's verdict is judged by is kept: a reader whose entry says other things of the chunk is refused
//! ([Refused::EntriesDiffer](crate::Refused::EntriesDiffer)), never judged by the other entry's verdict. A salvaging
//! reader takes its entries from the blocks, so it keeps a table of its own; a store's readers all read by the index,
//! so a store's table holds unverified, intact and failed verdicts only. A salvaging reader sharing a store's table
//! would leave salvaged and damaged ones there, which a store's reads would take as damage like a failed one, and its
//! entries, from the blocks, would be refused wherever the index differs.
//!
//! Verdicts are kept in memory only, never written to a file, for every chunk any reader saw, about 21 bytes each (its
//! verdict, its entry's mark, its first item), until the run is deleted, collected or straightened, or its folder is
//! made again ([VerdictTable::forget]); a root's table goes once its path names another folder. [VerdictTable::run]
//! reads those of a run, and [ChunkVerdict::record] gives the typed record an application may append to a track of its
//! own. Two chunks claiming the same first item (a copy damage left in a chain) share one verdict: a check of either
//! moves it, so a bad one marks both bad, and the good one is read around too.

use crate::files::{FileId, FileStat, FileSystem, StoreFiles};
use crate::marks::Marks;
use crate::read::group_sums::{ChunkSums, GroupSums};
use crate::sync::{Mutex, RwLock};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroU32;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use eventfull_core::{ChunkVerdictKind, ChunkVerdictRecord, RunId, TrackId};
use ww_tape::TileCoords;

/// Verdicts in one segment of a [TrackVerdicts].
pub(crate) const CELLS: usize = 64;

/// What checks found of a chunk's stored bytes, in the order verdicts move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// No read checked them yet.
    Unverified = 0,
    /// Their head and the segments of their time columns passed their check, against the chunk's entry and their
    /// CRCs; no read checked their payloads yet. Counts and summaries hold; a strict check reads the chunk whole.
    TimesIntact = 1,
    /// They passed their check: the block's CRCs, its head against the chunk's entry, its columns.
    Intact = 2,
    /// They failed their check, and no salvaging read tried them yet.
    Failed = 3,
    /// They failed their check and a salvaging read took what it could.
    Salvaged = 4,
    /// They failed their check and a salvaging read found nothing to take.
    Damaged = 5,
    /// Their payload was pruned ([Store::prune_track](crate::Store::prune_track)): the chunk is read from its track's
    /// head, which keeps its head and no payload. Every read of its items answers damage, and no read fetches it; it is
    /// not bad: its summaries hold.
    Pruned = 6,
}

/// What a read answers of a chunk, from its verdict (`Verdict::answer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// Read its bytes (a copy kept, or the backing's) and check them.
    Read,
    /// Its damage, without a read.
    Damage,
}

impl Verdict {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::TimesIntact,
            2 => Self::Intact,
            3 => Self::Failed,
            4 => Self::Salvaged,
            5 => Self::Damaged,
            6 => Self::Pruned,
            _ => Self::Unverified,
        }
    }

    /// Whether its bytes failed their check: failed, salvaged or damaged. A pruned chunk is not bad.
    pub const fn is_bad(self) -> bool {
        matches!(self, Self::Failed | Self::Salvaged | Self::Damaged)
    }

    /// Whether a read checked the chunk's bytes whole, whatever it found: what a strict check asks before it reads.
    pub const fn checked_whole(self) -> bool {
        self as u8 > Self::TimesIntact as u8
    }

    /// Whether a salvaging read gives the chunk's damage too: damaged.
    const fn is_final(self) -> bool {
        matches!(self, Self::Damaged)
    }

    /// What it adds to a segment's packed counts ([Cells::counts]): a 1 in each lane it counts in.
    const fn lanes(self) -> u64 {
        const fn one(counts: bool, lane: u32) -> u64 {
            (counts as u64) << (lane * LANE_BITS)
        }
        one(!matches!(self, Self::Unverified), KNOWN)
            | one(self.checked_whole(), WHOLE)
            | one(self.is_bad(), BAD)
            | one(self.is_final(), DAMAGED)
            | one(matches!(self, Self::Pruned), PRUNED)
    }

    /// What a read answers of a chunk with this verdict: one that doesn't `salvage` gives the damage of every bad
    /// chunk; a salvaging one gives that of a damaged chunk and reads the others; both give that of a pruned one.
    pub(crate) fn answer(self, salvage: bool) -> Answer {
        let damage = self == Self::Pruned || if salvage { self.is_final() } else { self.is_bad() };
        if damage { Answer::Damage } else { Answer::Read }
    }
}

/// Which stored copy of a chunk's bytes a verdict is of. Only the store makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Backing(u8);

impl Backing {
    /// The chunk's piece, a file or a piece in memory that is the only copy.
    pub const PRIMARY: Self = Self(0);

    /// Its number in a [ChunkVerdictRecord].
    pub fn number(self) -> u8 {
        self.0
    }
}

/// One chunk's verdict as [VerdictTable::run] gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ChunkVerdict {
    pub track: TrackId,
    pub first_item: u64,
    pub backing: Backing,
    pub verdict: Verdict,
}

impl ChunkVerdict {
    /// The verdict as the typed record of run `run` an application may append to a track of its own; None for an
    /// unverified chunk.
    pub fn record(&self, run: RunId) -> Option<ChunkVerdictRecord> {
        let verdict = match self.verdict {
            // not a check of stored bytes: what was there is gone
            Verdict::Unverified | Verdict::TimesIntact | Verdict::Pruned => return None,
            Verdict::Intact => ChunkVerdictKind::Intact,
            Verdict::Failed => ChunkVerdictKind::Failed,
            Verdict::Salvaged => ChunkVerdictKind::Salvaged,
            Verdict::Damaged => ChunkVerdictKind::Damaged,
        };
        Some(ChunkVerdictRecord {
            run,
            track: self.track,
            first_item: self.first_item,
            backing: self.backing.0,
            verdict,
        })
    }
}

/// Which blocks of a grid's tile a set of verdicts judges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TileBlocks {
    /// The chunks of its cells at an overview level, 0 as written
    Cells(u8),
    /// Its summary blocks of a level
    Nodes(u8),
}

/// Which blocks of a track a set of verdicts judges: its chunks, its summary blocks of one level, or a grid tile's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Blocks {
    Chunks,
    Summaries(u8),
    Tile(TileBlocks, TileCoords),
}

/// A track of a run, as the table keys its verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TrackKey {
    run: RunId,
    track: TrackId,
    backing: Backing,
    blocks: Blocks,
    /// The generation of the piece files the verdicts are of, see [VerdictTable::generation]
    generation: u64,
}

/// What tells one file from another: its device and inode where the system has them, which a rename keeps; else
/// its name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FileKey {
    Id(FileId),
    Name(std::ffi::OsString),
}

impl FileKey {
    /// None for a file without a number whose path has no final name.
    fn of(path: &Path, s: &FileStat) -> Option<Self> {
        if let Some(id) = s.id {
            return Some(Self::Id(id));
        }
        let name = path.file_name()?.to_string_lossy();
        Some(Self::Name(name.into_owned().into()))
    }
}

/// A piece file as a chain's verdicts know it: which file, its size and change time when last looked at, and
/// whether it was unfinished then (the chain's newest piece while a writer holds the run), the only piece that still
/// grows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PieceId {
    key: FileKey,
    size_bytes: u64,
    modified: Option<std::time::SystemTime>,
    unfinished: bool,
}

impl PieceId {
    /// The piece file `path` names, which a look at the path or at its open handle found as `s`; `newest` when it is its
    /// chain's newest piece a writer still writes. None for one that nothing tells apart from others.
    pub(crate) fn of_open(path: &Path, s: &FileStat, newest: bool) -> Option<Self> {
        Some(Self {
            key: FileKey::of(path, s)?,
            size_bytes: s.len,
            modified: s.modified,
            unfinished: newest,
        })
    }

    /// Whether `s`, a look at an open file, is of this file, written again or not: by its number. Where files have none
    /// it never is: a name can't tell the file kept open from one renamed over it.
    pub(crate) fn is_file(&self, s: &FileStat) -> bool {
        s.id.is_some_and(|id| self.key == FileKey::Id(id))
    }

    /// Whether `other` is the same bytes of the same file: as long and unchanged since, whether or not a writer still
    /// wrote it when either was taken.
    pub(crate) fn same_bytes(&self, other: &Self) -> bool {
        self.key == other.key && self.size_bytes == other.size_bytes && self.modified == other.modified
    }

    /// Whether `other` is the same file, as it was or as it is now.
    pub(crate) fn same_file(&self, other: &Self) -> bool {
        self.key == other.key
    }

    /// Whether this look at a file is newer than `other`: changed later, or as late and longer.
    pub(crate) fn newer_than(&self, other: &Self) -> bool {
        self.modified > other.modified || (self.modified == other.modified && self.size_bytes > other.size_bytes)
    }

    /// Whether `now` is this file written on since: longer and changed no earlier.
    pub(crate) fn grew_to(&self, now: &Self) -> bool {
        self.key == now.key && now.size_bytes > self.size_bytes && now.modified >= self.modified
    }

    /// Whether `now` is this file grown or renamed, not replaced or written again: the same file, as long and
    /// unchanged since, or written on (as long or longer) when it was unfinished. A closed piece grows only when a
    /// writer reopens its run, and a restore over a piece damage cut short makes it longer too: either way its
    /// verdicts are taken again, as for a file written again in place.
    pub(crate) fn grown_to(&self, now: &Self) -> bool {
        let same = now.size_bytes == self.size_bytes && now.modified == self.modified;
        self.key == now.key && (same || (self.unfinished && now.size_bytes >= self.size_bytes))
    }
}

/// The piece files of each chain of a run, as the last reader opened on them found them, and their generation.
#[derive(Debug, Default)]
struct Chains {
    by_chain: BTreeMap<(RunId, std::ffi::OsString), (u64, Vec<PieceId>)>,
    /// Of a track's own folder each piece file by its number, as pieces go from it
    by_folder: BTreeMap<(RunId, std::ffi::OsString), (u64, BTreeMap<u64, PieceId>)>,
    /// The generation the next set of replaced files takes
    next: u64,
}

/// Which project file a table is of: its device, inode and birth time where the system has them, which a bind mount,
/// a symlink or a rename keeps; else its canonical path. The birth time tells a removed file from a new one on its
/// inode, which ext4 and XFS hand out again at once (CORE-152); a file system without one keys by inode alone.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RootKey {
    File { id: FileId, born: Option<std::time::SystemTime> },
    Path(std::path::PathBuf),
}

impl RootKey {
    fn of(files: &dyn StoreFiles, root: &Path) -> std::io::Result<Self> {
        let s = files.stat(root)?;
        match s.id {
            Some(id) => Ok(Self::File { id, born: s.born }),
            None => files.canonical(root).map(Self::Path),
        }
    }
}

/// The table of a project file, and where the file is looked at again.
struct Root {
    path: std::path::PathBuf,
    /// The files the path is of; None for the file system's
    files: Option<Weak<dyn StoreFiles>>,
    table: Arc<VerdictTable>,
}

/// The table of each project file opened in this process, with the path it was opened by; its one owner is
/// [VerdictTable::of_project]. Verdicts are facts of a file's bytes, so two stores of one project in one process (an
/// application's recorder and viewer, or a test playing two processes) and readers opened on its runs alone share
/// them, and a bad verdict outlives every store and reader of the root. A table stays while its path names its
/// project: once the path names another file or none, the next open of a project drops it. One of files that are not the
/// file system's stays while something holds those files.
// spirit-level: allow(static-interior-mutability) verdicts are shared by every store and reader of a project in the process
static ROOTS: Mutex<BTreeMap<RootKey, Root>> = Mutex::new(Marks::Off.lock("verdicts.files"), BTreeMap::new());

/// The verdicts of a project file, see the [module docs](self).
#[derive(Debug)]
pub struct VerdictTable {
    /// A number no other table of the process has: a [ChunkCache](crate::ChunkCache) keeps the chunks read under it
    /// apart from those of another project's runs, whose ids may be the same
    id: u64,
    tracks: Mutex<BTreeMap<TrackKey, Arc<TrackVerdicts>>>,
    chains: Mutex<Chains>,
    /// The sums of the chunks' blocks of 128 items, apart from their bodies, by track and cell
    sums: Arc<GroupSums<TrackKey>>,
}

static TABLES: AtomicU64 = AtomicU64::new(1);

impl Default for VerdictTable {
    fn default() -> Self {
        Self::with_marks(Marks::On)
    }
}

impl VerdictTable {
    fn with_marks(marks: Marks) -> Self {
        Self {
            id: TABLES.fetch_add(1, Ordering::Relaxed),
            tracks: Mutex::new(marks.lock("verdicts.tracks"), Default::default()),
            chains: Mutex::new(marks.lock("verdicts.chains"), Default::default()),
            sums: Arc::new(GroupSums::new(marks)),
        }
    }
}

impl VerdictTable {
    /// The table's number in the process, never 0.
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// [Self::new] for a store with `marks`.
    pub(crate) fn marking(marks: Marks) -> Arc<Self> {
        Arc::new(Self::with_marks(marks))
    }

    /// Whether the store the table is of marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.tracks.marks()
    }

    /// A table of its own, for readers outside any project: pieces given as bytes, salvaging readers.
    pub(crate) fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The table of project file `root` in this process: the one every store and reader of it holds, made at the
    /// first ask. A file that can't be looked at (gone, no access) gets a table of its own: its readers can read
    /// nothing there to share.
    pub fn of_project(root: &Path) -> Arc<Self> {
        Self::of_project_in(&FileSystem::shared(), root, Marks::On)
    }

    /// [Self::of_project] of project file `root` of `files`, for a store with `marks`: a table that is there keeps those
    /// it was made with.
    pub(crate) fn of_project_in(files: &Arc<dyn StoreFiles>, root: &Path, marks: Marks) -> Arc<Self> {
        let Ok(key) = RootKey::of(&**files, root) else {
            return Self::marking(marks);
        };
        let lock = || ROOTS.held_for(marks, "no panic holds the roots' tables");
        let known: Vec<_> = lock().iter().map(|(k, r)| (k.clone(), r.path.clone(), r.files.clone())).collect();
        // looked at without the lock: a root whose path names another folder now, or none, is gone
        let is_gone = |k: &RootKey, path: &Path, of: Option<Weak<dyn StoreFiles>>| match of {
            None => RootKey::of(&FileSystem, path).ok().as_ref() != Some(k),
            // other files are looked at for a project of theirs alone: a link that is down holds up no other open
            Some(of) => of
                .upgrade()
                .is_none_or(|of| Arc::ptr_eq(&of, files) && RootKey::of(&*of, path).ok().as_ref() != Some(k)),
        };
        let gone: Vec<RootKey> = known.into_iter().filter_map(|(k, p, of)| is_gone(&k, &p, of).then_some(k)).collect();
        let mut roots = lock();
        for k in gone.iter().filter(|k| **k != key) {
            roots.remove(k);
        }
        let root = roots.entry(key).or_insert_with(|| Root {
            path: root.to_path_buf(),
            files: (!files.is_file_system()).then(|| Arc::downgrade(files)),
            table: Self::marking(marks),
        });
        Arc::clone(&root.table)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<TrackKey, Arc<TrackVerdicts>>> {
        self.tracks.held("no panic holds the verdict table")
    }

    /// The verdicts of track `track` of run `run`, primary backing, as its writer and its followers keep them: of
    /// the run's first generation of files.
    pub(crate) fn track(&self, run: RunId, track: TrackId) -> Arc<TrackVerdicts> {
        self.track_in(run, 0, track)
    }

    /// The verdicts of track `track` of run `run`, primary backing, files of generation `generation`.
    pub(crate) fn track_in(&self, run: RunId, generation: u64, track: TrackId) -> Arc<TrackVerdicts> {
        self.verdicts_of(TrackKey {
            run,
            track,
            backing: Backing::PRIMARY,
            blocks: Blocks::Chunks,
            generation,
        })
    }

    /// The verdicts of the summary blocks of `level` of series track `track` of run `run`, primary backing, files of
    /// generation `generation`, by each block's first sample: summary blocks are data a read checks as it checks
    /// chunks, and a block found bad is bad for every reader. They are not chunk verdicts: [Self::run] leaves them out.
    pub(crate) fn summaries_in(&self, run: RunId, generation: u64, track: TrackId, level: u8) -> Arc<TrackVerdicts> {
        let blocks = Blocks::Summaries(level);
        self.verdicts_of(TrackKey { run, track, backing: Backing::PRIMARY, blocks, generation })
    }

    /// The verdicts of the blocks `of` of a tile of grid track `track` of run `run`, primary backing, files of
    /// generation `generation`, by each block's first time step.
    pub(crate) fn tile_in(&self, run: RunId, generation: u64, track: TrackId, of: (TileBlocks, TileCoords)) -> Arc<TrackVerdicts> {
        self.verdicts_of(Self::tile_key(run, generation, track, of))
    }

    /// [Self::tile_in], None while no read asked for one: what a look that reads nothing asks.
    pub(crate) fn tile_known(
        &self,
        run: RunId,
        generation: u64,
        track: TrackId,
        of: (TileBlocks, TileCoords),
    ) -> Option<Arc<TrackVerdicts>> {
        self.lock().get(&Self::tile_key(run, generation, track, of)).cloned()
    }

    fn tile_key(run: RunId, generation: u64, track: TrackId, (kind, tile): (TileBlocks, TileCoords)) -> TrackKey {
        let blocks = Blocks::Tile(kind, tile);
        TrackKey { run, track, backing: Backing::PRIMARY, blocks, generation }
    }

    /// Drop the verdicts of the blocks of every tile of grid track `track` starting before time step `step`, which a run
    /// kept in memory dropped with their pieces ([TrackVerdicts::drop_below]).
    pub(crate) fn drop_tiles_below(&self, run: RunId, generation: u64, track: TrackId, step: u64) {
        let from = Self::tile_key(run, 0, track, (TileBlocks::Cells(0), TileCoords::NONE));
        let tiles: Vec<Arc<TrackVerdicts>> = self
            .lock()
            .range(from..)
            .take_while(|(k, _)| (k.run, k.track) == (run, track))
            .filter(|(k, _)| k.generation == generation && matches!(k.blocks, Blocks::Tile(..)))
            .map(|(_, v)| Arc::clone(v))
            .collect();
        for t in tiles {
            t.drop_below(step);
        }
    }

    fn verdicts_of(&self, key: TrackKey) -> Arc<TrackVerdicts> {
        let mut t = self.lock();
        Arc::clone(t.entry(key).or_insert_with(|| {
            Arc::new(TrackVerdicts {
                key,
                sums: Arc::clone(&self.sums),
                arena: RwLock::new(self.marks().lock("verdicts.track"), Default::default()),
                bad: AtomicU32::new(0),
                changes: AtomicU64::new(0),
            })
        }))
    }

    /// What the store of block sums apart from the chunk bodies holds (`read/group_sums.rs`).
    pub fn group_sums(&self) -> crate::GroupSumsStats {
        self.sums.stats()
    }

    /// Chunks and summary blocks whose verdict cells the table holds, of every run and track.
    ///
    /// The cells of pieces a memory run dropped are let go.
    pub fn cells_held(&self) -> usize {
        let tracks: Vec<Arc<TrackVerdicts>> = self.lock().values().cloned().collect();
        tracks.iter().map(|t| t.read().by_first.len()).sum()
    }

    /// Bound that store to `bytes`, or to what a store of this root asked before if less.
    pub(crate) fn limit_group_sums(&self, bytes: usize) {
        self.sums.limit(bytes);
    }

    /// The verdicts known of run `run`'s chunks, of the files last opened, unverified ones left out, by track, first
    /// item and backing.
    pub fn run(&self, run: RunId) -> Vec<ChunkVerdict> {
        let range = TrackKey {
            run,
            track: TrackId(0),
            backing: Backing(0),
            blocks: Blocks::Chunks,
            generation: 0,
        }..;
        let mut held: Vec<(TrackKey, Arc<TrackVerdicts>)> = Vec::new();
        let chunks = self
            .lock()
            .range(range)
            .take_while(|(k, _)| k.run == run)
            .filter(|(k, _)| k.blocks == Blocks::Chunks)
            .map(|(k, v)| (*k, Arc::clone(v)))
            .collect::<Vec<_>>();
        for (k, v) in &chunks {
            match held.last_mut() {
                // a later generation of the track's files: the earlier one's verdicts are of files replaced since
                Some((l, lv)) if (l.track, l.backing) == (k.track, k.backing) => (*l, *lv) = (*k, Arc::clone(v)),
                _ => held.push((*k, Arc::clone(v))),
            }
        }
        held.iter().flat_map(|(_, v)| v.known()).collect()
    }

    /// The generation of the files `pieces` of run `run`'s chain in folder `chain` (its name): the one the chain's
    /// readers took while these are the files they read, grown or renamed since; a new one, whose verdicts start
    /// unverified, once one of them is gone, replaced or written again. A run's first files, which its writer and
    /// followers judge, are generation 0.
    ///
    /// Of a folder whose pieces may go ([Self::generation_of_folder]) one that is gone changes nothing.
    pub(crate) fn generation(&self, run: RunId, chain: &std::ffi::OsStr, pieces: Vec<PieceId>) -> u64 {
        let mut c = self.chains.held("no panic holds the chains' files");
        let Chains { by_chain, next, .. } = &mut *c;
        match by_chain.entry((run, chain.to_owned())) {
            std::collections::btree_map::Entry::Vacant(v) => v.insert((0, pieces)).0,
            std::collections::btree_map::Entry::Occupied(mut o) => {
                let (generation, known) = o.get_mut();
                if !known.iter().all(|k| pieces.iter().any(|p| k.grown_to(p))) {
                    *next += 1;
                    *generation = *next;
                }
                *known = pieces;
                *generation
            }
        }
    }

    /// [Self::generation] of the piece files `pieces`, by number, in the folder `chain` of one track: a new one once a file there
    /// is another than before. A keep rule lets go of files there, whose verdicts are asked for no more.
    pub(crate) fn generation_of_folder(&self, run: RunId, chain: &std::ffi::OsStr, pieces: BTreeMap<u64, PieceId>) -> u64 {
        let mut c = self.chains.held("no panic holds the chains' files");
        let Chains { by_folder, next, .. } = &mut *c;
        match by_folder.entry((run, chain.to_owned())) {
            std::collections::btree_map::Entry::Vacant(v) => v.insert((0, pieces)).0,
            std::collections::btree_map::Entry::Occupied(mut o) => {
                let (generation, known) = o.get_mut();
                if known.iter().any(|(seq, k)| pieces.get(seq).is_some_and(|p| !k.grown_to(p))) {
                    *next += 1;
                    *generation = *next;
                }
                *known = pieces;
                *generation
            }
        }
    }

    /// Drop the verdicts of run `run`, and what the table knows of its files: what the store does when it deletes,
    /// collects or straightens the run or makes its folder again, and what an application does that put back the
    /// run's files the store can't tell from the ones it read (restored from a backup in place, bytes for bytes).
    /// Readers holding some keep theirs.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the chains' files (a poisoned lock).
    pub fn forget(&self, run: RunId) {
        self.lock().retain(|k, _| k.run != run);
        self.sums.forget(|k| k.run == run);
        let mut chains = self.chains.held("no panic holds the chains' files");
        chains.by_chain.retain(|(r, _), _| *r != run);
        chains.by_folder.retain(|(r, _), _| *r != run);
    }
}

/// Bits of each count of a segment's packed counts ([Cells::counts]): room for the counts of [PACKED_CELLS_MAX] cells.
const LANE_BITS: u32 = 12;
/// Cells whose packed counts add up in one word without a lane overflowing.
const PACKED_CELLS_MAX: usize = (1 << LANE_BITS) - 1;
/// The lanes of packed counts: verdicts past unverified, past times intact (chunks a read checked whole), failed,
/// salvaged or damaged, damaged, and pruned.
const KNOWN: u32 = 0;
const WHOLE: u32 = 1;
const BAD: u32 = 2;
const DAMAGED: u32 = 3;
const PRUNED: u32 = 4;
const _: () = assert!((PRUNED + 1) * LANE_BITS <= u64::BITS, "the lanes fit a word");
const _: () = assert!(CELLS <= PACKED_CELLS_MAX, "a segment's counts fit their lanes");

/// Each verdict's lanes ([Verdict::lanes]), by its number, then none: a cell's verdict counted with one load, its
/// number masked to the table.
const LANES: [u64; 8] = [
    Verdict::Unverified.lanes(),
    Verdict::TimesIntact.lanes(),
    Verdict::Intact.lanes(),
    Verdict::Failed.lanes(),
    Verdict::Salvaged.lanes(),
    Verdict::Damaged.lanes(),
    Verdict::Pruned.lanes(),
    0,
];

/// Lane `lane` of packed counts `packed`.
fn lane(packed: u64, lane: u32) -> u32 {
    u32::try_from((packed >> (lane * LANE_BITS)) & PACKED_CELLS_MAX as u64).expect("a lane is below u32::MAX")
}

/// A segment of [CELLS] verdicts, with counts that let a range of whole segments be judged without reading each.
#[derive(Debug)]
pub(crate) struct Cells {
    cells: [AtomicU8; CELLS],
    /// The verdicts counted by lane ([KNOWN] to [PRUNED]), in one word: a verdict moves them in one step
    counts: AtomicU64,
    /// By cell, the mark of the index entry its chunk was first judged by; 0 before any
    marks: [AtomicU32; CELLS],
}

impl Default for Cells {
    fn default() -> Self {
        Self {
            cells: std::array::from_fn(|_| AtomicU8::new(Verdict::Unverified as u8)),
            counts: AtomicU64::new(0),
            marks: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }
}

impl Cells {
    fn cell(&self, off: usize) -> &AtomicU8 {
        self.cells.get(off % CELLS).expect("a place in a segment is below CELLS")
    }

    pub(crate) fn get(&self, off: usize) -> Verdict {
        Verdict::from_u8(self.cell(off).load(Ordering::Acquire))
    }

    /// Cell `off`'s verdict as packed counts.
    fn lanes(&self, off: usize) -> u64 {
        Self::lanes_of(self.cell(off))
    }

    /// The verdicts of cells `offs` as packed counts, added.
    fn lanes_in(&self, offs: Range<usize>) -> u64 {
        self.cells.get(offs).unwrap_or_default().iter().map(Self::lanes_of).sum()
    }

    fn lanes_of(cell: &AtomicU8) -> u64 {
        let v = usize::from(cell.load(Ordering::Acquire));
        *LANES.get(v % LANES.len()).expect("a remainder of the length is in range")
    }

    /// The verdicts counted by lane, packed: one load.
    fn counts(&self) -> u64 {
        self.counts.load(Ordering::Acquire)
    }

    /// Move cell `off` forward to `v`; the verdict it moved from, None when it stayed.
    fn advance(&self, off: usize, v: Verdict) -> Option<Verdict> {
        let old = self
            .cell(off)
            .try_update(Ordering::AcqRel, Ordering::Acquire, |c| (Verdict::from_u8(c) < v).then_some(v as u8))
            .ok()?;
        let prev = Verdict::from_u8(old);
        // a cell counts in a lane from the first verdict that counts there on
        let gained = v.lanes() & !prev.lanes();
        if gained != 0 {
            self.counts.fetch_add(gained, Ordering::AcqRel);
        }
        Some(prev)
    }

    /// Take entry mark `mark` for cell `off`: the first reader's entry becomes the cell's; false when the cell was
    /// judged by another entry, which a verdict of it would not be of.
    pub(crate) fn claim(&self, off: usize, mark: NonZeroU32) -> bool {
        let held = self.marks.get(off % CELLS).expect("a place in a segment is below CELLS");
        match held.compare_exchange(0, mark.get(), Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => true,
            Err(m) => m == mark.get(),
        }
    }

    /// Cells checked by some read.
    pub(crate) fn known(&self) -> u32 {
        lane(self.counts(), KNOWN)
    }

    /// Cells a read checked whole: past times intact.
    pub(crate) fn whole(&self) -> u32 {
        lane(self.counts(), WHOLE)
    }

    /// Cells failed, salvaged or damaged.
    pub(crate) fn bad(&self) -> u32 {
        lane(self.counts(), BAD)
    }

    /// Cells damaged.
    pub(crate) fn damaged(&self) -> u32 {
        lane(self.counts(), DAMAGED)
    }

    /// Cells pruned.
    pub(crate) fn pruned(&self) -> u32 {
        lane(self.counts(), PRUNED)
    }
}

/// The verdicts of one track of a run, see the [module docs](self): a cell per chunk, given in the order the chunks
/// are first seen, which readers of one track see in the same order, by first item.
#[derive(Debug)]
pub(crate) struct TrackVerdicts {
    key: TrackKey,
    /// The table's store of block sums
    sums: Arc<GroupSums<TrackKey>>,
    arena: RwLock<Arena>,
    /// Chunks found bad: a track with none needs no range of its verdicts looked at
    bad: AtomicU32,
    /// Verdicts moved: what a view compares to learn that one did
    changes: AtomicU64,
}

/// The cells given: numbered from 0 in the order given, never again; the oldest go when their chunks drop
/// ([TrackVerdicts::drop_below]), and the cells left keep their numbers.
#[derive(Debug)]
struct Arena {
    /// The segments from segment `seg_front` on
    segments: VecDeque<Arc<Cells>>,
    /// Of each segment, the first items of the chunks its cells were given to
    spans: VecDeque<Span>,
    seg_front: usize,
    /// Cells given
    len: usize,
    /// Each chunk's first item and its cell, by first item, for the chunks not dropped
    by_first: VecDeque<(u64, u32)>,
    /// Whether each cell was given to a chunk after every one with a cell: cells then follow first items
    ordered: bool,
    /// What takes the place of a segment dropped between others
    empty: Arc<Cells>,
}

impl Default for Arena {
    fn default() -> Self {
        Self {
            segments: VecDeque::new(),
            spans: VecDeque::new(),
            seg_front: 0,
            len: 0,
            by_first: VecDeque::new(),
            ordered: true,
            empty: Arc::default(),
        }
    }
}

/// The first items of the chunks a segment's cells were given to: the least, the greatest and how many.
#[derive(Debug, Clone, Copy)]
struct Span {
    least: u64,
    most: u64,
    given: usize,
}

impl Default for Span {
    fn default() -> Self {
        Self { least: u64::MAX, most: 0, given: 0 }
    }
}

impl Arena {
    /// The cell of the chunk starting at `first_item`, given now when it has none. With `apart`, a cell given before
    /// the chunks with cells starts a segment of its own, cells left unused before it, and `apart` is cleared once a
    /// cell is given: the cells of a batch given out of order then fill whole segments ([TrackVerdicts::counts_in]).
    fn cell_of(&mut self, first_item: u64, apart: &mut bool) -> u32 {
        let at = self.by_first.partition_point(|(f, _)| *f < first_item);
        if let Some((f, c)) = self.by_first.get(at)
            && *f == first_item
        {
            return *c;
        }
        if std::mem::take(apart) && at < self.by_first.len() {
            self.len = self.len.next_multiple_of(CELLS);
        }
        let c = u32::try_from(self.len).expect("a track has fewer than u32::MAX chunks");
        if self.len == (self.seg_front + self.segments.len()) * CELLS {
            self.segments.push_back(Arc::default());
            self.spans.push_back(Span::default());
        }
        let span = self.spans.back_mut().expect("the segment of the cell given is the last");
        *span = Span {
            least: span.least.min(first_item),
            most: span.most.max(first_item),
            given: span.given + 1,
        };
        self.len += 1;
        self.ordered &= at == self.by_first.len();
        self.by_first.insert(at, (first_item, c));
        c
    }

    fn segment(&self, c: u32) -> &Arc<Cells> {
        let s = (c as usize / CELLS).checked_sub(self.seg_front).expect("c is a cell not dropped");
        self.segments.get(s).expect("c is a cell given")
    }

    /// The segment whose cells are those of the chunks at places `j` to `j + CELLS` of [Self::by_first], all below
    /// `hi`: its cells all given, the first items it was given to from the one at `j` to the one at `j + CELLS - 1`.
    /// First items are distinct and in order, so those places hold every first item in that span, and so its cells.
    fn whole_at(&self, j: usize, hi: usize) -> Option<&Arc<Cells>> {
        let (f, c) = *self.by_first.get(j)?;
        let s = (c as usize / CELLS).checked_sub(self.seg_front)?;
        let span = self.spans.get(s)?;
        let last = j + CELLS - 1;
        let whole = span.given == CELLS && span.least == f && last < hi && self.by_first.get(last).is_some_and(|l| l.0 == span.most);
        whole.then(|| self.segment(c))
    }

    /// Drop the chunks starting before `first_item`, and each segment no cell left is in; the cells dropped.
    fn drop_below(&mut self, first_item: u64) -> Vec<u32> {
        let n = self.by_first.partition_point(|(f, _)| *f < first_item);
        let gone: Vec<u32> = self.by_first.drain(..n).map(|(_, c)| c).collect();
        // the cell given next is in the last segment, which stays
        let next = u32::try_from(self.len).unwrap_or(u32::MAX);
        if !self.ordered {
            // what was dropped in between may have gone with the front
            self.ordered = self.by_first.iter().zip(self.by_first.iter().skip(1)).all(|((_, a), (_, b))| a + 1 == *b);
        }
        let least = if self.ordered {
            self.by_first.front().map_or(next, |(_, c)| *c)
        } else {
            self.by_first.iter().map(|(_, c)| *c).min().unwrap_or(next)
        };
        let keep = least as usize / CELLS;
        let drop = keep.saturating_sub(self.seg_front).min(self.segments.len().saturating_sub(1));
        self.segments.drain(..drop);
        self.spans.drain(..drop);
        self.seg_front += drop;
        if self.by_first.is_empty() {
            self.ordered = true;
        }
        gone
    }

    /// Drop the chunks starting in `items`, which lie between chunks kept; the cells dropped. A segment no cell left is in
    /// gives its place to an empty one, so that the others keep their numbers.
    fn drop_between(&mut self, items: Range<u64>) -> Vec<u32> {
        let from = self.by_first.partition_point(|(f, _)| *f < items.start);
        let to = self.by_first.partition_point(|(f, _)| *f < items.end).max(from);
        let gone: Vec<u32> = self.by_first.drain(from..to).map(|(_, c)| c).collect();
        if gone.is_empty() {
            return gone;
        }
        // the cells left no longer follow one another
        self.ordered = self.by_first.is_empty();
        let segment = |c: &u32| *c as usize / CELLS;
        let held: BTreeSet<usize> = self.by_first.iter().map(|(_, c)| segment(c)).collect();
        // the cell given next is in the last segment
        let last = (self.seg_front + self.segments.len()).saturating_sub(1);
        for s in gone.iter().map(segment).collect::<BTreeSet<_>>() {
            let Some(at) = s.checked_sub(self.seg_front) else { continue };
            if let Some(span) = self.spans.get_mut(at) {
                // not whole again, whatever cells are given next
                *span = Span::default();
            }
            if s != last
                && !held.contains(&s)
                && let Some(seg) = self.segments.get_mut(at)
            {
                *seg = Arc::clone(&self.empty);
            }
        }
        gone
    }
}

impl TrackVerdicts {
    /// Whether the store the track is of marks its operations.
    pub(crate) fn marks(&self) -> Marks {
        self.arena.marks()
    }

    /// The sums kept of the blocks of 128 items of the chunk with cell `cell`, made for first item `first_item`.
    pub(crate) fn group_sums(&self, cell: u32, first_item: u64) -> Option<Arc<ChunkSums>> {
        self.sums.get(self.key, cell, first_item)
    }

    /// Keep `sums` for the chunk with cell `cell`.
    pub(crate) fn keep_group_sums(&self, cell: u32, sums: ChunkSums) {
        self.sums.keep(self.key, cell, sums);
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Arena> {
        self.arena.reading("no panic holds the verdicts")
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Arena> {
        self.arena.writing("no panic holds the verdicts")
    }

    /// The cells of the chunks starting at `first_items`, in order, given now to those without one.
    pub(crate) fn cells_of(&self, first_items: impl IntoIterator<Item = u64>) -> Vec<u32> {
        let mut a = self.write();
        first_items.into_iter().map(|f| a.cell_of(f, &mut false)).collect()
    }

    /// The segments from segment `from` on; a segment dropped is an empty one, which holds no cell of a chunk held.
    pub(crate) fn segments_from(&self, from: usize) -> Vec<Arc<Cells>> {
        let a = self.read();
        let gap = a.seg_front.saturating_sub(from);
        let mut out = Vec::with_capacity(gap + a.segments.len());
        if gap > 0 {
            out.extend(std::iter::repeat_n(Arc::<Cells>::default(), gap));
        }
        out.extend(a.segments.iter().skip(from.saturating_sub(a.seg_front)).cloned());
        out
    }

    /// The first segment not dropped.
    #[cfg(test)]
    pub(crate) fn first_segment(&self) -> usize {
        self.read().seg_front
    }

    /// Drop the verdicts and sums of the chunks starting before `first_item`, which a run kept in memory dropped with
    /// their pieces: whole segments go, the cells left keep their numbers. A chunk dropped that a reader reads again
    /// gets a new cell.
    pub(crate) fn drop_below(&self, first_item: u64) {
        let gone = self.write().drop_below(first_item);
        self.sums.forget_cells(self.key, gone);
    }

    /// [Self::drop_below] for the chunks starting in `items`, dropped with pieces between those held.
    pub(crate) fn drop_between(&self, items: Range<u64>) {
        let gone = self.write().drop_between(items);
        self.sums.forget_cells(self.key, gone);
    }

    /// The verdict cell of the chunk starting at `first_item`.
    pub(crate) fn cell(self: &Arc<Self>, first_item: u64) -> Cell {
        let found = {
            let a = self.read();
            let at = a.by_first.partition_point(|(f, _)| *f < first_item);
            a.by_first.get(at).filter(|(f, _)| *f == first_item).map(|(_, c)| (Arc::clone(a.segment(*c)), *c))
        };
        let (cells, c) = found.unwrap_or_else(|| {
            let mut a = self.write();
            let c = a.cell_of(first_item, &mut false);
            (Arc::clone(a.segment(c)), c)
        });
        Cell { track: Arc::clone(self), cells, c }
    }

    /// The verdict cells of the chunks starting at `entries`' first items, each taking its entry's mark
    /// ([Cells::claim]), given now to those without one, those given before chunks with cells from a segment of their
    /// own on; the first item of the first chunk whose cell was judged by an entry with another mark.
    pub(crate) fn claim(self: &Arc<Self>, entries: impl IntoIterator<Item = (u64, NonZeroU32)>) -> Result<Vec<Cell>, u64> {
        let mut a = self.write();
        let mut out = Vec::new();
        let mut apart = true;
        for (first_item, mark) in entries {
            let c = a.cell_of(first_item, &mut apart);
            let cells = Arc::clone(a.segment(c));
            if !cells.claim(c as usize % CELLS, mark) {
                return Err(first_item);
            }
            out.push(Cell { track: Arc::clone(self), cells, c });
        }
        Ok(out)
    }

    /// Move the verdict in cell `off` of `cells` forward to `v`.
    pub(crate) fn advance(&self, cells: &Cells, off: usize, v: Verdict) {
        let Some(prev) = cells.advance(off, v) else { return };
        if !prev.is_bad() && v.is_bad() {
            self.bad.fetch_add(1, Ordering::AcqRel);
        }
        self.changes.fetch_add(1, Ordering::Release);
    }

    /// Verdicts of the track moved so far: it changes when one does, and only then.
    pub(crate) fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    /// Whether some chunk of the track may be bad: false only when none is.
    pub(crate) fn any_bad(&self) -> bool {
        self.bad_chunks() > 0
    }

    /// Chunks of the track found bad so far: it only grows.
    pub(crate) fn bad_chunks(&self) -> u32 {
        self.bad.load(Ordering::Acquire)
    }

    /// The verdict of the chunk starting at `first_item`, unverified when it has no cell: no cell is given.
    pub(crate) fn verdict_at(&self, first_item: u64) -> Verdict {
        let a = self.read();
        let at = a.by_first.partition_point(|(f, _)| *f < first_item);
        a.by_first
            .get(at)
            .filter(|(f, _)| *f == first_item)
            .map_or(Verdict::Unverified, |(_, c)| a.segment(*c).get(*c as usize))
    }

    /// The cells of the chunks starting in `items`, counted by what reads found: from the segments' counts where the
    /// cells were given in order of first item, a range of first items then being a range of cells, else from the
    /// counts of each segment whose cells lie together among them ([Arena::whole_at]), cell by cell around. Gives no
    /// cell.
    pub(crate) fn counts_in(&self, items: Range<u64>) -> CellCounts {
        let a = self.read();
        let lo = a.by_first.partition_point(|(f, _)| *f < items.start);
        let hi = a.by_first.partition_point(|(f, _)| *f < items.end).max(lo);
        let mut n = Summing::default();
        if !a.ordered {
            let mut j = lo;
            while j < hi {
                if let Some(seg) = a.whole_at(j, hi) {
                    n.add(seg.counts(), CELLS);
                    j += CELLS;
                } else {
                    let (_, c) = *a.by_first.get(j).expect("j is below hi");
                    n.add(a.segment(c).lanes(c as usize), 1);
                    j += 1;
                }
            }
            return n.done();
        }
        let (Some((_, first)), Some((_, last))) = (a.by_first.get(lo), hi.checked_sub(1).and_then(|l| a.by_first.get(l))) else {
            return n.done();
        };
        let (first, last) = (*first as usize, *last as usize);
        let (s0, s1) = (first / CELLS, last / CELLS);
        let kept = |s: usize| s.checked_sub(a.seg_front).expect("the cells of chunks not dropped are in segments kept");
        let (i0, i1) = (kept(s0), kept(s1));
        for (s, seg) in (s0..).zip(a.segments.range(i0..=i1)) {
            let lo = if s == s0 { first % CELLS } else { 0 };
            let hi = if s == s1 { last % CELLS + 1 } else { CELLS };
            if hi - lo == CELLS {
                n.add(seg.counts(), CELLS);
            } else {
                n.add(seg.lanes_in(lo..hi), hi - lo);
            }
        }
        n.done()
    }

    /// The verdicts past unverified.
    fn known(&self) -> Vec<ChunkVerdict> {
        let a = self.read();
        let mut out = Vec::new();
        for (first_item, c) in &a.by_first {
            let verdict = a.segment(*c).get(*c as usize);
            if verdict != Verdict::Unverified {
                out.push(ChunkVerdict {
                    track: self.key.track,
                    first_item: *first_item,
                    backing: self.key.backing,
                    verdict,
                });
            }
        }
        out
    }
}

/// Verdict cells counted by what reads found ([TrackVerdicts::counts_in]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CellCounts {
    /// Cells counted
    pub cells: usize,
    /// Past unverified
    pub known: usize,
    /// Checked whole ([Verdict::checked_whole])
    pub whole: usize,
    /// Failed, salvaged or damaged
    pub bad: usize,
    /// Damaged
    pub damaged: usize,
    /// Pruned
    pub pruned: usize,
}

/// Cell counts added packed ([Cells::counts]), taken apart into a [CellCounts] before a lane could overflow.
#[derive(Default)]
struct Summing {
    packed: u64,
    cells: usize,
    out: CellCounts,
}

impl Summing {
    /// Add the packed counts `packed` of `cells` cells, at most [PACKED_CELLS_MAX].
    fn add(&mut self, packed: u64, cells: usize) {
        if self.cells + cells > PACKED_CELLS_MAX {
            self.take_apart();
        }
        self.packed += packed;
        self.cells += cells;
    }

    fn take_apart(&mut self) {
        let (p, o) = (std::mem::take(&mut self.packed), &mut self.out);
        o.cells += std::mem::take(&mut self.cells);
        o.known += lane(p, KNOWN) as usize;
        o.whole += lane(p, WHOLE) as usize;
        o.bad += lane(p, BAD) as usize;
        o.damaged += lane(p, DAMAGED) as usize;
        o.pruned += lane(p, PRUNED) as usize;
    }

    fn done(mut self) -> CellCounts {
        self.take_apart();
        self.out
    }
}

/// Where a read finds and moves a chunk's verdict.
pub(crate) trait VerdictCell {
    /// Whether the store the chunk is of marks its operations.
    fn marks(&self) -> Marks;
    fn get(&self) -> Verdict;
    /// Move the verdict forward to `v`; one past it stays.
    fn advance(&self, v: Verdict);
}

/// One chunk's verdict cell.
#[derive(Debug, Clone)]
pub(crate) struct Cell {
    track: Arc<TrackVerdicts>,
    cells: Arc<Cells>,
    /// Its number among the track's cells
    c: u32,
}

impl Cell {
    /// Its number among the track's cells.
    pub(crate) fn number(&self) -> u32 {
        self.c
    }

    /// The track's verdicts it is one of.
    pub(crate) fn track(&self) -> &Arc<TrackVerdicts> {
        &self.track
    }
}

impl VerdictCell for Cell {
    fn marks(&self) -> Marks {
        self.track.marks()
    }

    fn get(&self) -> Verdict {
        self.cells.get(self.c as usize % CELLS)
    }

    fn advance(&self, v: Verdict) {
        self.track.advance(&self.cells, self.c as usize % CELLS, v);
    }
}

/// The verdict of one read of a chunk no cell is kept for: a quiet one of a bank of digital signals, whose first item is
/// that of the chunk after it.
pub(crate) struct Alone {
    marks: Marks,
    verdict: AtomicU8,
}

impl Alone {
    /// The verdict of a chunk not read yet, of a pruned track when `is_pruned`.
    pub(crate) fn new(marks: Marks, is_pruned: bool) -> Self {
        let first = if is_pruned { Verdict::Pruned } else { Verdict::Unverified };
        Self { marks, verdict: AtomicU8::new(first as u8) }
    }
}

impl VerdictCell for Alone {
    fn marks(&self) -> Marks {
        self.marks
    }

    fn get(&self) -> Verdict {
        Verdict::from_u8(self.verdict.load(Ordering::Acquire))
    }

    fn advance(&self, v: Verdict) {
        self.verdict.fetch_max(v as u8, Ordering::AcqRel);
    }
}

/// How the cells `range` of a track's verdicts stand, judged a segment at a time where a segment is inside whole and
/// cell by cell at the edges: `f` gets each stretch of cells, with its segment and whether it is a whole segment.
/// `segments` start at segment `front`.
pub(crate) fn by_segment(
    segments: &[Arc<Cells>],
    front: usize,
    range: Range<usize>,
    mut f: impl FnMut(&Cells, Range<usize>, bool) -> bool,
) {
    let mut at = range.start;
    while at < range.end {
        let s = at / CELLS;
        let end = ((s + 1) * CELLS).min(range.end);
        let Some(seg) = s.checked_sub(front).and_then(|i| segments.get(i)) else {
            return;
        };
        if !f(seg, at..end, at.is_multiple_of(CELLS) && end - at == CELLS) {
            return;
        }
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: 0 }
    }

    /// Verdict `v` counted into `c` by its predicates: what the packed lanes must add up to.
    fn add(c: &mut CellCounts, v: Verdict) {
        c.cells += 1;
        c.known += usize::from(v != Verdict::Unverified);
        c.whole += usize::from(v.checked_whole());
        c.bad += usize::from(v.is_bad());
        c.damaged += usize::from(v.is_final());
        c.pruned += usize::from(v == Verdict::Pruned);
    }

    /// A tile's blocks have verdicts of their own by kind and level, and are no chunks of the run's records; a drop lets
    /// those below a step go in every tile, and none of another generation.
    #[test]
    fn a_grids_tiles_are_judged_apart() {
        let table = VerdictTable::new();
        let (run, track) = (run(1), TrackId(1));
        let tile = TileCoords::NONE;
        let (cells, nodes) = ((TileBlocks::Cells(0), tile), (TileBlocks::Nodes(0), tile));
        assert!(table.tile_known(run, 0, track, cells).is_none(), "a look makes none");
        table.tile_in(run, 0, track, cells).cell(0).advance(Verdict::Failed);
        table.tile_in(run, 1, track, cells).cell(0).advance(Verdict::Intact);
        table.tile_in(run, 0, track, nodes).cell(0);
        let of = |generation, of| table.tile_known(run, generation, track, of).map(|t| t.verdict_at(0));
        assert_eq!(of(0, cells), Some(Verdict::Failed));
        assert_eq!(of(0, nodes), Some(Verdict::Unverified), "a summary of the same steps is not judged by its cells");
        assert!(table.run(run).is_empty(), "no chunk of the run was judged");
        let last = 2 * CELLS as u64;
        table.tile_in(run, 0, track, cells).cells_of(1..=last);
        table.drop_tiles_below(run, 0, track, last);
        assert_eq!(of(0, cells), Some(Verdict::Unverified), "dropped with its piece");
        assert_eq!(of(1, cells), Some(Verdict::Intact), "another generation's stays");
    }

    /// Counts over more cells than a packed lane holds are taken apart before a lane overflows, every verdict counted
    /// in its lanes, whole segments and cells at the edges alike. Fails with lanes added past [PACKED_CELLS_MAX].
    #[test]
    fn counts_past_a_lane_hold_every_verdict() {
        let table = VerdictTable::new();
        let t = table.track(run(1), TrackId(1));
        let n = 3 * PACKED_CELLS_MAX as u64;
        t.cells_of(0..n);
        let all = [
            Verdict::Unverified,
            Verdict::TimesIntact,
            Verdict::Intact,
            Verdict::Failed,
            Verdict::Salvaged,
            Verdict::Damaged,
            Verdict::Pruned,
        ];
        let mut want = CellCounts::default();
        for (i, &v) in (0..n).zip(all.iter().cycle()) {
            t.cell(i).advance(v);
            if (1..n - 1).contains(&i) {
                add(&mut want, v);
            }
        }
        assert_eq!(t.counts_in(1..n - 1), want);
        assert!(want.known > PACKED_CELLS_MAX, "the counts pass a lane's hold");
    }

    /// Verdicts move only forward; a damaged one stays after a later intact read. Every verdict outlives the readers
    /// of its track, until the run is forgotten.
    #[test]
    fn verdicts_move_forward_and_stay() {
        let table = VerdictTable::new();
        let t = table.track(run(1), TrackId(2));
        t.cells_of([0, 10, 20]);
        let (a, b) = (t.cell(0), t.cell(10));
        a.advance(Verdict::Intact);
        b.advance(Verdict::Damaged);
        b.advance(Verdict::Intact);
        a.advance(Verdict::Unverified);
        assert_eq!((a.get(), b.get()), (Verdict::Intact, Verdict::Damaged));
        assert!(Arc::ptr_eq(&t, &table.track(run(1), TrackId(2))), "a track's verdicts are found again");
        drop((t, a, b));
        let t = table.track(run(1), TrackId(2));
        assert_eq!((t.cell(0).get(), t.cell(10).get()), (Verdict::Intact, Verdict::Damaged), "both outlive the readers");
        assert_eq!(table.run(run(1)).len(), 2);
        assert_eq!(table.run(run(2)), []);
        table.forget(run(1));
        assert_eq!(table.run(run(1)), []);
        assert_eq!(table.track(run(1), TrackId(2)).cell(10).get(), Verdict::Unverified, "a forgotten run starts over");
    }

    /// The counts of a segment follow its cells, each counted once.
    #[test]
    fn counts_follow_cells() {
        let table = VerdictTable::new();
        let t = table.track(run(1), TrackId(1));
        let cells = t.cells_of((0..CELLS as u64 + 3).map(|i| i * 10));
        assert_eq!(cells, (0..CELLS as u32 + 3).collect::<Vec<_>>());
        let segs = t.segments_from(0);
        let first = segs.first().expect("a segment");
        t.cell(0).advance(Verdict::Intact);
        t.cell(0).advance(Verdict::Salvaged);
        t.cell(10).advance(Verdict::Damaged);
        assert_eq!((first.known(), first.bad(), first.damaged()), (2, 2, 1));
        t.cell(20).advance(Verdict::Failed);
        t.cell(20).advance(Verdict::Intact);
        assert_eq!((first.known(), first.bad(), first.damaged()), (3, 3, 1), "each cell counted once");
        t.cell(30).advance(Verdict::TimesIntact);
        assert_eq!((first.known(), first.whole()), (4, 3), "times intact: checked, not whole");
        t.cell(30).advance(Verdict::Intact);
        t.cell(30).advance(Verdict::TimesIntact);
        assert_eq!((first.known(), first.whole(), t.cell(30).get()), (4, 4, Verdict::Intact), "read whole after");
        let mut whole = Vec::new();
        by_segment(&segs, 0, 3..CELLS + 2, |_, r, w| {
            whole.push((r, w));
            true
        });
        assert_eq!(whole, vec![(3..CELLS, false), (CELLS..CELLS + 2, false)]);
        whole.clear();
        by_segment(&segs, 0, 0..CELLS, |_, r, w| {
            whole.push((r, w));
            true
        });
        assert_eq!(whole, vec![(0..CELLS, true)]);
    }

    /// What a read answers, per verdict and mode.
    #[test]
    fn answers_per_mode() {
        use Answer::{Damage, Read};
        let all = [
            Verdict::Unverified,
            Verdict::TimesIntact,
            Verdict::Intact,
            Verdict::Failed,
            Verdict::Salvaged,
            Verdict::Damaged,
        ];
        let prefix: Vec<_> = all.iter().map(|v| v.answer(false)).collect();
        let salvage: Vec<_> = all.iter().map(|v| v.answer(true)).collect();
        assert_eq!(prefix, [Read, Read, Read, Damage, Damage, Damage]);
        assert_eq!(salvage, [Read, Read, Read, Read, Read, Damage]);
    }

    /// Chunks seen out of order of first item still get one cell each.
    #[test]
    fn cells_by_first_item() {
        let table = VerdictTable::new();
        let t = table.track(run(1), TrackId(1));
        assert_eq!(t.cells_of([20, 0, 20, 10]), vec![0, 1, 0, 2]);
        t.cell(10).advance(Verdict::Damaged);
        assert_eq!(t.cells_of([10]), vec![2]);
        assert_eq!(t.cell(10).get(), Verdict::Damaged);
    }

    /// Counts by a range of first items are those cell by cell, from segments' counts while cells follow first items
    /// and cell by cell once they don't; a lookup gives no cell.
    #[test]
    fn counts_by_first_items() {
        let table = VerdictTable::new();
        let t = table.track(run(1), TrackId(1));
        let n = 2 * CELLS as u64 + 7;
        t.cells_of((0..n).map(|i| i * 10));
        let moved = [
            (3, Verdict::Intact),
            (70, Verdict::TimesIntact),
            (100, Verdict::Damaged),
            (129, Verdict::Pruned),
        ];
        for (i, v) in moved {
            t.cell(i * 10).advance(v);
        }
        let by_cells = |items: Range<u64>| {
            let mut c = CellCounts::default();
            (0..n).filter(|i| items.contains(&(i * 10))).for_each(|i| add(&mut c, t.verdict_at(i * 10)));
            c
        };
        for items in [0..n * 10, 25..1291, 640..1280, 5..6, 1000..1000] {
            assert_eq!(t.counts_in(items.clone()), by_cells(items.clone()), "{items:?}");
        }
        let all = t.counts_in(0..u64::MAX);
        assert_eq!((all.cells, all.known, all.whole, all.bad, all.damaged, all.pruned), (n as usize, 4, 3, 1, 1, 1));
        assert_eq!(t.verdict_at(5), Verdict::Unverified);
        assert_eq!(t.counts_in(0..u64::MAX).cells, n as usize, "a lookup gives no cell");
        t.cells_of([5]);
        t.cell(5).advance(Verdict::Failed);
        let mut want = by_cells(0..20);
        add(&mut want, Verdict::Failed);
        assert_eq!(t.counts_in(0..20), want, "cells out of order counted one by one");
    }

    /// Batches claimed out of order start segments of their own, and counts by a range of first items are those cell
    /// by cell over them: whole segments where a batch filled one, cell by cell around and over a lone cell given
    /// between. Fails with a segment counted whole that holds a cell of a chunk outside the range.
    #[test]
    fn counts_over_batches_claimed_out_of_order() {
        let table = VerdictTable::new();
        let t = table.track(run(1), TrackId(1));
        let mark = NonZeroU32::MIN;
        let batch = |b: u64, len: u64| (b * 64..b * 64 + len).map(move |i| (i * 10, mark));
        let mut kept = Vec::new();
        for (b, len) in [(3, 64), (0, 64), (5, 20), (1, 64), (4, 64)] {
            let cells = t.claim(batch(b, len)).expect("one entry per chunk");
            let first = cells.first().expect("a batch").number() as usize;
            assert!(b == 3 || first.is_multiple_of(CELLS), "batch {b} starts at cell {first}");
            kept.extend(cells);
        }
        // a lone chunk between two batches, then a chunk given a cell after the last
        t.cells_of([64 * 10 + 5, 2000 * 10]);
        for (i, v) in [
            (3, Verdict::Intact),
            (70, Verdict::Damaged),
            (200, Verdict::Pruned),
            (330, Verdict::TimesIntact),
        ] {
            t.cell(i * 10).advance(v);
        }
        t.cell(64 * 10 + 5).advance(Verdict::Failed);
        let firsts: Vec<u64> = t.read().by_first.iter().map(|(f, _)| *f).collect();
        let by_cells = |items: &Range<u64>| {
            let mut c = CellCounts::default();
            firsts.iter().filter(|f| items.contains(f)).for_each(|f| add(&mut c, t.verdict_at(*f)));
            c
        };
        for items in [
            0..u64::MAX,
            0..640,
            0..641,
            640..1280,
            645..646,
            630..3000,
            1910..3210,
            2560..2561,
            10..20_001,
        ] {
            assert_eq!(t.counts_in(items.clone()), by_cells(&items), "{items:?}");
        }
        drop(kept);
    }

    /// Chunks dropped with their piece take their verdicts, sums and whole segments with them; the cells left keep
    /// their numbers and verdicts, and the next cell given follows the last.
    #[test]
    fn a_drop_lets_the_oldest_cells_go() {
        let table = VerdictTable::new();
        let t = table.track(run(1), TrackId(1));
        let n = 3 * CELLS as u64 + 5;
        t.cells_of((0..n).map(|i| i * 10));
        for i in 0..n {
            t.keep_group_sums(i as u32, ChunkSums { first_item: i * 10, groups: Box::default() });
        }
        let kept = 2 * CELLS as u64 + 1;
        t.cell(kept * 10).advance(Verdict::Damaged);
        t.drop_below(kept * 10);
        assert_eq!(t.first_segment(), 2, "whole segments below the first cell held go");
        assert_eq!(table.group_sums().chunks, (n - kept) as usize, "the sums of the chunks dropped go");
        assert!(t.group_sums(0, 0).is_none());
        assert!(t.group_sums(kept as u32, kept * 10).is_some());
        assert_eq!(t.cell(kept * 10).get(), Verdict::Damaged, "a cell held keeps its verdict");
        assert_eq!(t.cells_of([kept * 10, n * 10]), vec![kept as u32, n as u32], "cells keep their numbers");
        let segs = t.segments_from(0);
        assert_eq!(segs.len(), 4, "segments dropped read as empty ones");
        assert_eq!(segs.first().map(|s| s.known()), Some(0));
        t.drop_below(u64::MAX);
        assert_eq!(t.first_segment(), 3, "the last segment, where cells are given, stays");
        assert_eq!(table.group_sums().chunks, 0);
        assert_eq!(t.cells_of([0]), vec![n as u32 + 1], "a chunk dropped read again gets a new cell");
    }

    #[cfg(unix)]
    /// A root made again at its path, the old folder moved away (so its inode can't be taken again), is another
    /// root: its table is another, and the moved one's is dropped, its path naming another folder. Fails with roots
    /// keyed by path, and with tables kept past their path.
    #[test]
    fn a_root_made_again_in_its_place_is_another_root() {
        let base = tempfile::tempdir().expect("scratch");
        let (root, moved) = (base.path().join("root"), base.path().join("moved"));
        std::fs::create_dir(&root).expect("mk");
        let t = VerdictTable::of_project(&root);
        std::fs::rename(&root, &moved).expect("move");
        std::fs::create_dir(&root).expect("mk");
        assert!(!Arc::ptr_eq(&t, &VerdictTable::of_project(&root)), "the folder at the path is another one");
        assert!(!Arc::ptr_eq(&t, &VerdictTable::of_project(&moved)), "the moved folder's table went with its path");
        assert!(Arc::ptr_eq(&VerdictTable::of_project(&root), &VerdictTable::of_project(&root)));
    }

    #[cfg(unix)]
    /// A root removed and another made at another path is another root, also when the new folder takes the removed
    /// one's inode, as ext4 and XFS hand it out again at once (CORE-152). Btrfs and tmpfs never do, so there the
    /// test passes either way.
    #[test]
    fn a_root_on_a_freed_inode_is_another_root() {
        use std::os::unix::fs::MetadataExt;
        let base = tempfile::tempdir().expect("scratch");
        let (old, new) = (base.path().join("old"), base.path().join("new"));
        std::fs::create_dir(&old).expect("mk");
        let ino = std::fs::metadata(&old).expect("stat").ino();
        let t = VerdictTable::of_project(&old);
        std::fs::remove_dir(&old).expect("rm");
        std::fs::create_dir(&new).expect("mk");
        let reused = std::fs::metadata(&new).expect("stat").ino() == ino;
        assert!(!Arc::ptr_eq(&t, &VerdictTable::of_project(&new)), "a new folder, inode taken again: {reused}");
    }

    #[cfg(unix)]
    /// Two opens of one root share a table, through a symlink too, and it outlives every holder; another root has
    /// its own, and so has a root that isn't there.
    #[test]
    fn one_table_per_root() {
        let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
        let t = VerdictTable::of_project(a.path());
        assert!(Arc::ptr_eq(&t, &VerdictTable::of_project(&a.path().join("."))));
        let link = b.path().join("link");
        std::os::unix::fs::symlink(a.path(), &link).expect("symlink");
        assert!(Arc::ptr_eq(&t, &VerdictTable::of_project(&link)), "a symlink names the same folder");
        assert!(!Arc::ptr_eq(&t, &VerdictTable::of_project(b.path())));
        let weak = Arc::downgrade(&t);
        drop(t);
        assert!(weak.upgrade().is_some(), "kept for the process's life");
        let gone = a.path().join("gone");
        assert!(
            !Arc::ptr_eq(&VerdictTable::of_project(&gone), &VerdictTable::of_project(&gone)),
            "no folder, no sharing"
        );
    }

    /// The typed record of a verdict.
    #[test]
    fn a_verdict_as_a_record() {
        let v = ChunkVerdict {
            track: TrackId(3),
            first_item: 7,
            backing: Backing::PRIMARY,
            verdict: Verdict::Damaged,
        };
        let r = v.record(run(1)).expect("a damaged verdict is a record");
        assert_eq!((r.track, r.first_item, r.verdict), (TrackId(3), 7, ChunkVerdictKind::Damaged));
        let failed = ChunkVerdict { verdict: Verdict::Failed, ..v }.record(run(1)).expect("a record");
        assert_eq!(failed.verdict, ChunkVerdictKind::Failed);
        assert!(ChunkVerdict { verdict: Verdict::Unverified, ..v }.record(run(1)).is_none());
    }
}
