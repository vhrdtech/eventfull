//! A run while it is written: what readers in the writer's process see of it, without the writer's help.
//!
//! Each events track of a [RunWriter](crate::RunWriter) keeps its open chunk in a [LiveTrack]: items not yet
//! sealed, sorted by start, behind a short lock. A sealed chunk is written to its piece first and then, in one short
//! critical section, leaves the open chunk and joins the track's list of sealed chunks, so a reader sees every item
//! exactly once. [LiveRun::snapshot] takes each track's lock once: it copies the list of sealed chunks (shared
//! segments, not the chunks) and the open chunk (shared until the track changes). It takes the tracks no writer holds
//! first, without waiting ([LiveTrack::try_snapshot]), and waits only for the busy ones, each for its open-chunk lock
//! alone; the encoding and writing of a seal happen outside that lock. Queries on a [RunSnapshot] take
//! no lock of the writer: sealed chunks are read from their pieces through a [ChunkCache], which checks each chunk
//! once and keeps it parsed.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use eventfull_core::{LiveLogMark, RunId, TrackId};
use eventfull_time::{ClockKey, TickSpan};
use logweaver_marks::{Pulled, event};
use ww_tape::{ByteSource, EventsDef, KeyedItem, MAX_BLOCK_LEN, TrackDefOwned, UnitHash};

use crate::bank::{LiveBank, OpenBank};
use crate::describe::{Described, Seen};
use crate::error::{ItemRule, Neighbour, Refused, StoreError, fs_err, io};
use crate::files::StoreFiles;
use crate::gone_pieces::GonePieces;
use crate::held_pieces::HeldPieces;
use crate::hidden::HiddenArc;
use crate::keep_hole::Gone;
use crate::layout::open_piece;
use crate::livelog::{LogWriter, Pending};
use crate::marks::Marks;
use crate::notify::{Attached, Notify, TrackWaits, WaitsEnded};
use crate::open_series::{AnyFrames, OpenSeries};
use crate::parts::ChunkOrder;
use crate::project::run::Placed;
use crate::read::check::read_checked;
use crate::read::group_sums::ChunkSums;
use crate::read::kept::Kept;
use crate::read::{BoundsKept, StatePart};
use crate::read::{
    ChunkTimes, Copy, Damage, Directory, Entry, EventItem, EventReads, Fetched, ItemsRead, Keep, LeafNode, OpenItems, ParsedChunk,
    ordered_prefix, overlaps, read_items,
};
use crate::relations::StoredValues;
use crate::sink::{Found, MemTapes};
use crate::sources::OpenFiles;
use crate::sync::Mutex;
use crate::verdicts::{Cell, TrackVerdicts, VerdictCell, VerdictTable};

/// Chunks in one shared segment of a track's list of sealed chunks: a seal copies at most this many entries.
const SEGMENT_CHUNKS: usize = 1024;

/// Default of [ChunkCache::budget_bytes]: 64 MiB of chunk bytes.
pub const CHUNK_CACHE_BYTES_DEFAULT: usize = 64 << 20;

/// Default of [ChunkCache::times_budget_bytes]: 32 MiB of chunks' times kept apart from their payloads.
pub const CHUNK_TIMES_BYTES_DEFAULT: usize = 32 << 20;

/// A piece of a chain: where its chain is kept and its number; in a folder its file is `<seq>.wwt`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PieceLoc {
    pub run: RunId,
    /// The chain's number: 0 for the events chain, the track id for a series chain.
    pub chain: u64,
    pub home: PieceHome,
    pub seq: u64,
}

/// Where a chain's pieces are kept: a file, or memory.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PieceHome {
    /// A memory project's pieces, a memory tape each.
    Memory(MemoryHome),
    /// A project file: every piece in one file, a chunk's offset counted from the file's start.
    File(PathBuf),
    /// A project's folder of piece files ([ProjectLayout::Pieces](crate::ProjectLayout::Pieces)): piece `seq` is the
    /// file named after it, whatever its label; a piece trimmed is no longer held.
    Folder(FolderPieces),
}

/// The piece files of a project's folder, found by seq, and the runs read in the process whose pieces a trim lets go.
///
/// Each name is looked up once, the folder listed again when a seq is not known. Every two of one folder compare
/// equal.
#[derive(Debug, Clone)]
pub struct FolderPieces {
    /// Where the folder lies
    files: Arc<dyn StoreFiles>,
    dir: PathBuf,
    names: Arc<Mutex<BTreeMap<u64, PathBuf>>>,
    lives: HiddenArc<Mutex<Vec<Weak<LiveRun>>>>,
    /// The pieces a trim took off whose files are still here: a delete failed ([crate::TrimLeft]).
    left: Arc<Mutex<Vec<u64>>>,
    /// The pieces a keep rule let go of (CORE-277), of a folder that one track has to itself: caches let go of their chunks
    gone: Arc<GonePieces>,
    /// Those of such a folder that are in memory still; none of a project's folder
    held: HeldPieces,
}

impl FolderPieces {
    /// The piece files of folder `dir` of `files`.
    pub(crate) fn new(files: Arc<dyn StoreFiles>, dir: PathBuf, marks: Marks) -> Self {
        Self {
            files,
            dir,
            names: Arc::new(Mutex::new(marks.lock("folder.names"), BTreeMap::new())),
            lives: HiddenArc::new(Mutex::new(marks.lock("folder.runs"), Vec::new())),
            left: Arc::new(Mutex::new(marks.lock("folder.left"), Vec::new())),
            gone: Arc::default(),
            held: HeldPieces::default(),
        }
    }

    /// Those of its pieces that `held` has are in memory.
    pub(crate) fn with_held(self, held: HeldPieces) -> Self {
        Self { held, ..self }
    }

    /// The pieces in memory.
    pub(crate) fn held(&self) -> &HeldPieces {
        &self.held
    }

    /// The number of the newest piece, in memory or a file; None without one.
    pub(crate) fn newest(&self) -> Result<Option<u64>, StoreError> {
        // memory first: one that moves meanwhile is among the files then
        let held = self.held.seqs()?.last().copied();
        Ok(held.max(self.listed()?.last().map(|f| f.seq)))
    }

    /// The folder.
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// The pieces that went from it, as readers of this process are told.
    pub(crate) fn gone(&self) -> &Arc<GonePieces> {
        &self.gone
    }

    /// The piece files in the folder now, by seq.
    pub(crate) fn listed(&self) -> Result<Vec<ww_tape_fs::chain::PieceFile>, StoreError> {
        self.files.pieces(&self.dir).map_err(fs_err)
    }

    /// Bytes of piece `seq`; 0 for one that is not there.
    pub(crate) fn size_of(&self, seq: u64) -> Result<u64, StoreError> {
        if let Some(piece) = self.held.get(seq)? {
            return ByteSource::size(&piece).map_err(StoreError::read);
        }
        let path = self.dir.join(ww_tape_fs::chain::piece_name(seq));
        match self.files.stat(&path) {
            Ok(m) => Ok(m.len),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(io("sizing a piece file", &path)(e)),
        }
    }

    /// The file of piece `seq`; None when the folder holds none (a piece trimmed, or not yet made).
    pub(crate) fn path_of(&self, seq: u64) -> Result<Option<PathBuf>, StoreError> {
        let mut names = self.names.held("no panic holds a folder's piece names");
        if let Some(path) = names.get(&seq) {
            return Ok(Some(path.clone()));
        }
        let files = self.listed()?;
        names.clear();
        names.extend(files.into_iter().map(|f| (f.seq, f.path)));
        Ok(names.get(&seq).cloned())
    }

    /// The pieces a trim took off whose files a delete left, oldest first.
    pub(crate) fn left(&self) -> Vec<u64> {
        self.left.held("no panic holds a folder's pieces left").clone()
    }

    /// The pieces taken off whose files are left now: `seqs`, oldest first.
    pub(crate) fn set_left(&self, seqs: Vec<u64>) {
        *self.left.held("no panic holds a folder's pieces left") = seqs;
    }

    /// Piece `seq` was removed: its name is looked up again.
    pub(crate) fn forget(&self, seq: u64) {
        self.names.held("no panic holds a folder's piece names").remove(&seq);
    }

    /// Readers of run `live` see its chunks of trimmed pieces go.
    pub(crate) fn add_run(&self, live: &Arc<LiveRun>) {
        let mut lives = self.lives.held("no panic holds a folder's runs");
        lives.retain(|l| l.strong_count() > 0);
        lives.push(Arc::downgrade(live));
    }

    /// The pieces before `seq` were trimmed: their names are forgotten and every run read in the process drops
    /// their chunks.
    pub(crate) fn trimmed_before(&self, seq: u64) {
        self.names.held("no panic holds a folder's piece names").retain(|s, _| *s >= seq);
        let lives: Vec<Arc<LiveRun>> = self.lives.held("no panic holds a folder's runs").iter().filter_map(Weak::upgrade).collect();
        for live in lives {
            live.drop_pieces_before(seq);
        }
    }
}

impl PieceHome {
    /// The file of a project file or a stream file; None in memory and for a folder.
    pub(crate) fn file(&self) -> Option<&std::path::Path> {
        match self {
            Self::File(path) => Some(path),
            Self::Folder(_) | Self::Memory(_) => None,
        }
    }

    /// The pieces gone of a chain that one track has to itself here: none of a stream file, which keeps all.
    pub(crate) fn gone(&self) -> Arc<GonePieces> {
        self.gone_pieces().cloned().unwrap_or_default()
    }

    /// A memory project's pieces; None for files.
    pub(crate) fn memory(&self) -> Option<&MemoryHome> {
        if let Self::Memory(home) = self { Some(home) } else { None }
    }

    /// The pieces that went from here; None for a file, which keeps all.
    fn gone_pieces(&self) -> Option<&Arc<GonePieces>> {
        match self {
            Self::Memory(home) => Some(&home.gone),
            Self::Folder(folder) => Some(&folder.gone),
            Self::File(_) => None,
        }
    }
}

impl PartialEq for FolderPieces {
    fn eq(&self, other: &Self) -> bool {
        self.dir == other.dir
    }
}

impl Eq for FolderPieces {}

impl PartialOrd for FolderPieces {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FolderPieces {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.dir.cmp(&other.dir)
    }
}

/// The pieces of a memory project ([ProjectFile::memory](crate::ProjectFile::memory)), shared with its writer. Every two compare equal: a piece in memory is named by its run, chain and seq.
#[derive(Debug, Clone)]
pub struct MemoryHome {
    pub(crate) tapes: MemTapes,
    /// The pieces the project dropped: caches let go of their chunks
    pub(crate) gone: Arc<GonePieces>,
}

impl PartialEq for MemoryHome {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for MemoryHome {}

impl PartialOrd for MemoryHome {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MemoryHome {
    fn cmp(&self, _: &Self) -> core::cmp::Ordering {
        core::cmp::Ordering::Equal
    }
}

impl PieceLoc {
    /// The piece's file once finished; None for a memory project's piece, or for a piece of a folder no longer there.
    pub fn path(&self) -> Option<PathBuf> {
        match &self.home {
            // a piece in the file a memory project spilled to is not a file of its own
            PieceHome::Memory(_) => None,
            PieceHome::File(path) => Some(path.clone()),
            PieceHome::Folder(f) => f.path_of(self.seq).ok().flatten(),
        }
    }

    /// Read `buf.len()` bytes of the piece at `offset`, its file opened through `files`. A piece in memory dropped by
    /// its run's bound is [StoreError::NoLongerHeld].
    pub(crate) fn read_at(&self, files: &OpenFiles, offset: u64, buf: &mut [u8]) -> Result<(), StoreError> {
        match &self.home {
            PieceHome::File(path) => {
                let file = open_piece(path, |p| files.get_fs(p))
                    .map_err(fs_err)?
                    .ok_or_else(|| io("opening a project file", path)(std::io::ErrorKind::NotFound.into()))?;
                file.read_at(offset, buf).map_err(StoreError::read)
            }
            PieceHome::Folder(f) => {
                if let Some(piece) = f.held.get(self.seq)? {
                    return piece.read_at(offset, buf).map_err(StoreError::read);
                }
                let gone = || StoreError::NoLongerHeld { piece: self.seq };
                let path = f.path_of(self.seq)?.ok_or_else(gone)?;
                let file = open_piece(&path, |p| files.get_fs(p)).map_err(fs_err)?;
                // trimmed after its name was found
                let file = file.ok_or_else(|| {
                    f.forget(self.seq);
                    gone()
                })?;
                file.read_at(offset, buf).map_err(StoreError::read)
            }
            PieceHome::Memory(MemoryHome { tapes, .. }) => match tapes.find(self.seq)? {
                Some(Found::Memory(tape)) => tape.read_at(offset, buf).map_err(StoreError::read),
                Some(Found::Spilled(file)) => {
                    let piece = tapes.open_spilled(self.seq, &file, files)?;
                    piece.read_at(offset, buf).map_err(StoreError::read)
                }
                None => Err(StoreError::NoLongerHeld { piece: self.seq }),
            },
        }
    }
}

/// One sealed chunk of a track: where its block is and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkLoc {
    pub piece: Arc<PieceLoc>,
    /// Where the block starts in its piece.
    pub offset: u64,
    /// The chunk's unit hash as its writer stated it in its index entry ([ww_tape::Placed::unit]), kept so range
    /// hashes fold without reading the piece; [UnitHash::NONE] when not known (an entry a reader made by a scan).
    pub unit: UnitHash,
    pub len: u32,
    pub first_item: u64,
    pub count: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    pub latest_end: i64,
    /// The smallest and the largest value of the track's range relation in the chunk, as its index entry says; None
    /// for a track without one
    pub range: Option<(u64, u64)>,
    /// A relation that never decreases starts again in this chunk: its values may lie below the chunk's before it
    /// (an accepted break, ww_tape's `IndexEntry::relation_break`)
    pub relation_break: bool,
    /// The smallest and the largest value of each relation whose items carry values, in definition order, as the
    /// writer sealed them; None for a track without such relations, and where they are not known (a follower's chunk,
    /// read from its index entry)
    pub values: Option<Arc<[(u64, u64)]>>,
}

impl ChunkLoc {
    pub(crate) fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }

    /// Where the chunk lies, as damage names it.
    pub(crate) fn damage(&self) -> Damage {
        Damage::new(0, self.offset, u64::from(self.len)).with_ordinals(self.first_item, self.end_item())
    }

    /// The chunk as a directory and a chunk check take it.
    fn entry(&self) -> Entry {
        Entry {
            at: self.damage().into(),
            first_item: self.first_item,
            count: self.count,
            first_tick: self.first_tick,
            last_tick: self.last_tick,
            latest_end: self.latest_end,
        }
    }
}

/// A chunk in a [ChunkList], with how far in time it and every chunk before it reach.
#[derive(Debug, Clone)]
struct Listed {
    /// The latest end or start of this chunk and every one before it
    reach: i64,
    /// Past the latest end and the last start of this chunk and every one before it
    end: i64,
    loc: ChunkLoc,
}

/// A track's sealed chunks in order of sealing, as shared segments: appending copies only the last segment.
///
/// In a run's own track that is also order of start; a backfill run's chunks may overlap and come in any order of
/// start, and a read sorts them by start.
#[derive(Debug, Clone)]
pub struct ChunkList {
    segments: Vec<Arc<Vec<Listed>>>,
    /// A chunk starts before the last start of a chunk sealed before it
    disordered: bool,
    /// The smallest first tick
    first: Option<i64>,
    /// The largest last tick
    last: Option<i64>,
    /// The chunks by first tick, made at the first read that needs it since the last push
    by_start: Arc<OnceLock<Arc<ChunkOrder<ChunkLoc>>>>,
    /// The chunks as [EventReads] search them, shared with the reads and appended to at each push: a push copies it
    /// (O(chunks / 64)) only when reads hold it
    dir: Arc<Directory>,
    /// Past the last item of every chunk ever sealed, held or dropped: a drop never lowers it
    end_item: u64,
    /// The items dropped with pieces between those held, in order and apart, each stretch with the start of its last one
    between: Vec<(Range<u64>, i64)>,
}

impl ChunkList {
    /// An empty list, its chunks' verdicts in `verdicts`.
    pub(crate) fn new(verdicts: Arc<TrackVerdicts>) -> Self {
        Self {
            segments: Vec::new(),
            disordered: false,
            first: None,
            last: None,
            by_start: Arc::default(),
            dir: Arc::new(Directory::new(verdicts)),
            end_item: 0,
            between: Vec::new(),
        }
    }

    /// Chunks that reads found bad so far.
    pub(crate) fn bad_chunks(&self) -> u32 {
        self.dir.verdicts().bad_chunks()
    }

    /// The verdict cell of chunk `c` of the list.
    pub(crate) fn cell(&self, c: &ChunkLoc) -> Cell {
        self.dir.verdicts().cell(c.first_item)
    }

    /// Append chunk `c`, unverified: with `written` the leaf nodes of a chunk this process wrote, made at seal, and it
    /// is marked written ([Directory::push]); a chunk another process wrote (`None`) has no nodes.
    /// Keep `sums` as the last chunk's sums of 128 items, apart from its body: what a writer knows when it seals it.
    pub(crate) fn keep_last_group_sums(&mut self, sums: ChunkSums) {
        if let Some(last) = self.dir.len().checked_sub(1)
            && self.dir.entry(last).is_some_and(|e| e.first_item == sums.first_item)
        {
            self.dir.keep_group_sums(last, || Some(sums));
        }
    }

    pub(crate) fn push(&mut self, c: ChunkLoc, written: Option<&[LeafNode]>) {
        Arc::make_mut(&mut self.dir).push(c.entry(), written);
        self.list(c);
    }

    /// Append chunk `c`, which the directory has.
    fn list(&mut self, c: ChunkLoc) {
        if self.last.is_some_and(|l| c.first_tick < l) {
            self.disordered = true;
        }
        self.first = Some(self.first.map_or(c.first_tick, |f| f.min(c.first_tick)));
        self.last = Some(self.last.map_or(c.last_tick, |l| l.max(c.last_tick)));
        self.by_start = Arc::default();
        self.end_item = self.end_item.max(c.end_item());
        let (before, before_end) = self.segments.last().and_then(|s| s.last()).map_or((i64::MIN, i64::MIN), |l| (l.reach, l.end));
        let end = before_end.max(c.latest_end).max(c.last_tick.saturating_add(1));
        let l = Listed { reach: before.max(c.latest_end).max(c.last_tick), end, loc: c };
        match self.segments.last_mut() {
            Some(last) if last.len() < SEGMENT_CHUNKS => Arc::make_mut(last).push(l),
            _ => self.segments.push(Arc::new(vec![l])),
        }
    }

    /// Count chunk `c`, sealed into a piece dropped before it could be listed: its items are dropped.
    pub(crate) fn pass_dropped(&mut self, c: &ChunkLoc) {
        self.end_item = self.end_item.max(c.end_item());
        Arc::make_mut(&mut self.dir).set_dropped(c.end_item(), c.last_tick);
    }

    /// Count `n` more items as dropped, the last of them starting at `last_tick`: puts of a state track, which are in no
    /// chunk.
    fn pass_puts(&mut self, n: usize, last_tick: i64) {
        self.end_item += n as u64;
        let last_tick = self.dropped_last_tick().map_or(last_tick, |t| t.max(last_tick));
        Arc::make_mut(&mut self.dir).set_dropped(self.end_item, last_tick);
    }

    /// Go on at item `end`, past items lost to damage after the last chunk.
    pub(crate) fn pass_lost(&mut self, end: u64) {
        self.end_item = self.end_item.max(end);
    }

    /// The chunks, in order of sealing.
    pub fn iter(&self) -> impl Iterator<Item = &ChunkLoc> {
        self.segments.iter().flat_map(|s| s.iter()).map(|l| &l.loc)
    }

    /// Whether every chunk starts at or after the last start of every chunk sealed before it: their items one after
    /// the other are in order of start.
    pub fn is_ordered(&self) -> bool {
        !self.disordered
    }

    /// The smallest first tick of any chunk.
    pub fn first_tick(&self) -> Option<i64> {
        self.first
    }

    /// The largest last tick of any chunk.
    pub fn last_tick(&self) -> Option<i64> {
        self.last
    }

    /// Chunk `i` in order of sealing; None past the last.
    pub(crate) fn get(&self, i: usize) -> Option<&ChunkLoc> {
        let (seg, at) = self.place(i);
        self.segments.get(seg)?.get(at).map(|l| &l.loc)
    }

    /// The segment and index of chunk `i`: the first segment may be short after a drop, every other one but the
    /// last is full.
    fn place(&self, i: usize) -> (usize, usize) {
        let front = self.segments.first().map_or(0, |s| s.len());
        match i.checked_sub(front) {
            None => (0, i),
            Some(rest) => (1 + rest / SEGMENT_CHUNKS, rest % SEGMENT_CHUNKS),
        }
    }

    /// The place in sealing order of the chunk at index `at` of segment `seg`.
    fn index(&self, seg: usize, at: usize) -> usize {
        match seg.checked_sub(1) {
            None => at,
            Some(full) => self.segments.first().map_or(0, |s| s.len()) + full * SEGMENT_CHUNKS + at,
        }
    }

    /// The chunks of track `track` as [EventReads] search them, shared by the list's copies. Refused when a chunk
    /// failed it.
    pub(crate) fn directory(&self, track: TrackId) -> Result<Arc<Directory>, StoreError> {
        self.dir.checked(track)?;
        Ok(Arc::clone(&self.dir))
    }

    /// The chunks sorted by first tick: made once per list, shared by its copies; O(n log n) in the chunks.
    pub(crate) fn by_start(&self) -> Arc<ChunkOrder<ChunkLoc>> {
        Arc::clone(self.by_start.get_or_init(|| Arc::new(ChunkOrder::new(self.iter()))))
    }

    /// The chunks from the first that holds an item reaching `tick` or later, in order: found by binary search.
    pub fn reaching(&self, tick: i64) -> impl Iterator<Item = &ChunkLoc> {
        let seg = self.segments.partition_point(|s| s.last().is_some_and(|l| l.reach < tick));
        let at = self.segments.get(seg).map_or(0, |s| s.partition_point(|l| l.reach < tick));
        let first = self.segments.get(seg).into_iter().flat_map(move |s| s.get(at..).unwrap_or_default());
        let rest = self.segments.get(seg + 1..).unwrap_or_default().iter().flat_map(|s| s.iter());
        first.chain(rest).map(|l| &l.loc)
    }

    /// Past the latest end and the last start of every sealed item; None when there is none.
    pub fn end(&self) -> Option<i64> {
        self.segments.last().and_then(|s| s.last()).map(|l| l.end)
    }

    /// The place of the first chunk holding an item reaching `tick` or later: (segment, index), found by binary
    /// search; [Self::at] reads it, [Self::after] steps on.
    pub(crate) fn locate(&self, tick: i64) -> (usize, usize) {
        let seg = self.segments.partition_point(|s| s.last().is_some_and(|l| l.reach < tick));
        let at = self.segments.get(seg).map_or(0, |s| s.partition_point(|l| l.reach < tick));
        (seg, at)
    }

    /// The chunk at place `pos`, None past the last.
    pub(crate) fn at(&self, pos: (usize, usize)) -> Option<&ChunkLoc> {
        self.segments.get(pos.0).and_then(|s| s.get(pos.1)).map(|l| &l.loc)
    }

    /// The place after `pos`.
    pub(crate) fn after(&self, pos: (usize, usize)) -> (usize, usize) {
        match self.segments.get(pos.0) {
            Some(s) if pos.1 + 1 < s.len() => (pos.0, pos.1 + 1),
            _ => (pos.0 + 1, 0),
        }
    }

    /// The place in sealing order of the chunk at `offset` of piece `seq`: found by binary search, the chunks being in
    /// order of place as sealed.
    pub(crate) fn position(&self, seq: u64, offset: u64) -> Option<usize> {
        let key = |l: &Listed| (l.loc.piece.seq, l.loc.offset);
        let seg = self.segments.partition_point(|s| s.last().is_some_and(|l| key(l) < (seq, offset)));
        let at = self.segments.get(seg)?.partition_point(|l| key(l) < (seq, offset));
        let l = self.segments.get(seg)?.get(at)?;
        (key(l) == (seq, offset)).then(|| self.index(seg, at))
    }

    /// Drop the chunks in pieces before `seq`, the oldest, which a run kept in memory dropped: whole segments go and
    /// the first is copied without them (at most [SEGMENT_CHUNKS] entries), its directory drops them too
    /// ([Directory::drop_pushed]). The reach of the chunks left still counts the dropped ones: a search from it starts
    /// no later than it would without them.
    pub(crate) fn drop_before(&mut self, seq: u64) {
        let gone = |l: &Listed| l.loc.piece.seq < seq;
        let s = self.segments.partition_point(|seg| seg.last().is_some_and(gone));
        let at = self.segments.get(s).map_or(0, |seg| seg.partition_point(gone));
        let n = self.segments.get(..s).unwrap_or_default().iter().map(|seg| seg.len()).sum::<usize>() + at;
        let Some((mut end, mut last_tick)) = n.checked_sub(1).and_then(|i| self.get(i)).map(|c| (c.end_item(), c.last_tick)) else {
            return;
        };
        // what was dropped right behind them is at the front now
        let passed = self.between.partition_point(|(items, _)| items.start <= end);
        if let Some((items, tick)) = self.between.drain(..passed).next_back()
            && items.end > end
        {
            (end, last_tick) = (items.end, tick);
        }
        self.segments.drain(..s);
        if at > 0
            && let Some(first) = self.segments.first_mut()
        {
            *first = Arc::new(first.get(at..).unwrap_or_default().to_vec());
        }
        self.segments.retain(|seg| !seg.is_empty());
        let holes = self.holes();
        let dir = Arc::make_mut(&mut self.dir);
        dir.drop_pushed(n);
        dir.set_dropped(end, last_tick);
        dir.set_holes(holes);
        self.by_start = Arc::default();
        self.first = if self.disordered {
            self.iter().map(|c| c.first_tick).min()
        } else {
            self.get(0).map(|c| c.first_tick)
        };
        if self.segments.is_empty() {
            self.last = None;
        }
    }

    /// Drop the chunks in the pieces `gone` is true of, which lie between others held: the list is made again without them,
    /// O(chunks). Their verdicts go too.
    pub(crate) fn drop_between(&mut self, gone: impl Fn(u64) -> bool) {
        let keep: Vec<bool> = self.iter().map(|c| !gone(c.piece.seq)).collect();
        if keep.iter().all(|k| *k) {
            return;
        }
        let dir = self.dir.without(|i| keep.get(i).copied().unwrap_or(true));
        let old = std::mem::replace(self, Self::new(Arc::clone(dir.verdicts())));
        let mut between = old.between.clone();
        for c in old.iter() {
            if gone(c.piece.seq) {
                between.push((c.first_item..c.end_item(), c.last_tick));
                dir.verdicts().drop_between(c.first_item..c.first_item.saturating_add(1));
            } else {
                self.list(c.clone());
            }
        }
        between.sort_by_key(|(items, _)| (items.start, items.end));
        for (items, tick) in between.into_iter().filter(|(items, _)| !items.is_empty()) {
            match self.between.last_mut() {
                Some((last, last_tick)) if last.end == items.start => (last.end, *last_tick) = (items.end, tick),
                _ => self.between.push((items, tick)),
            }
        }
        self.dir = Arc::new(dir);
        let holes = self.holes();
        Arc::make_mut(&mut self.dir).set_holes(holes);
        self.end_item = old.end_item;
    }

    /// The list is of a track taken up again: what was dropped before its first chunk, up to an item and its start, and `between`
    /// those held.
    pub(crate) fn taken_up(&mut self, front: Option<(u64, i64)>, between: Vec<(Range<u64>, i64)>) {
        self.between = between;
        let holes = self.holes();
        let dir = Arc::make_mut(&mut self.dir);
        if let Some((end, last_tick)) = front {
            dir.set_dropped(end, last_tick);
            self.end_item = self.end_item.max(end);
        }
        dir.set_holes(holes);
    }

    /// The items before the first chunk held, and those between two.
    pub(crate) fn gaps(&self) -> Vec<Gap> {
        let mut gaps = Vec::new();
        let (mut end, mut before) = (0, None);
        for c in self.iter() {
            if end < c.first_item {
                gaps.push(Gap { items: (end, c.first_item), before, after: c.piece.seq });
            }
            (end, before) = (c.end_item(), Some(c.piece.seq));
        }
        gaps
    }

    /// Of the items in no chunk those in `said` were let go of, and the others are lost: of a track in a folder of its own, as a
    /// follower found it.
    pub(crate) fn tell_gaps(&mut self, said: &Gone) {
        let Some(first) = self.get(0) else { return };
        let (front, front_tick) = (first.first_item, first.first_tick.saturating_sub(1));
        let dropped = said.part_of((0, front)).next().filter(|(from, _)| *from == 0).map_or(0, |(_, end)| end);
        let mut between: Vec<_> = said.part_of((dropped, front)).map(|(from, end)| (from..end, front_tick)).collect();
        let mut end = front;
        for c in self.iter() {
            let tick = c.first_tick.saturating_sub(1);
            between.extend(said.part_of((end, c.first_item.max(end))).map(|(from, to)| (from..to, tick)));
            end = c.end_item();
        }
        Arc::make_mut(&mut self.dir).set_front(dropped, front_tick);
        self.taken_up(None, between);
    }

    /// The items dropped with pieces between those held.
    pub(crate) fn holes(&self) -> Gone {
        self.between.iter().map(|(items, _)| (items.start, items.end)).collect()
    }

    /// The chunks lie elsewhere now, each where `placed` says by its first item: the same items in the same chunks.
    pub(crate) fn relocate(&mut self, placed: &BTreeMap<u64, (Placed, u32)>) {
        let old = std::mem::replace(self, Self::new(Arc::clone(self.dir.verdicts())));
        for c in old.iter() {
            let Some((at, len)) = placed.get(&c.first_item) else { continue };
            let piece = Arc::clone(&at.piece);
            self.push(ChunkLoc { piece, offset: at.offset, unit: at.unit, len: *len, ..c.clone() }, None);
        }
        if let Some(last_tick) = old.dropped_last_tick() {
            Arc::make_mut(&mut self.dir).set_dropped(old.dropped_end(), last_tick);
        }
        self.end_item = old.end_item;
        self.between = old.between;
        let holes = self.holes();
        Arc::make_mut(&mut self.dir).set_holes(holes);
    }

    /// Items in the sealed chunks, held or dropped: the ordinal of the first item after them.
    pub fn items(&self) -> u64 {
        self.end_item
    }

    /// Past the last item dropped with its piece; 0 when none was. Every item below it is dropped.
    pub fn dropped_end(&self) -> u64 {
        self.dir.dropped()
    }

    /// The start of the last item dropped with its piece; None when none was. The item may run past it.
    pub fn dropped_last_tick(&self) -> Option<i64> {
        self.dir.dropped_last_tick()
    }

    /// The chunks from the one holding item `item` on, in order of sealing; empty when no chunk starts at `item`: found
    /// by binary search, a track's chunks being sealed in order of their items.
    pub(crate) fn starting_at_item(&self, item: u64) -> impl Iterator<Item = &ChunkLoc> {
        let seg = self.segments.partition_point(|s| s.last().is_some_and(|l| l.loc.first_item < item));
        let at = self.segments.get(seg).map_or(0, |s| s.partition_point(|l| l.loc.first_item < item));
        let held = self.segments.get(seg).and_then(|s| s.get(at)).is_some_and(|l| l.loc.first_item == item);
        let first = self.segments.get(seg).into_iter().flat_map(move |s| s.get(at..).unwrap_or_default());
        let rest = self.segments.get(seg + 1..).unwrap_or_default().iter().flat_map(|s| s.iter());
        first.chain(rest).map(|l| &l.loc).take_while(move |_| held)
    }

    /// The chunks holding items from `item` on, in order of sealing: found by binary search.
    pub(crate) fn holding_from(&self, item: u64) -> impl Iterator<Item = &ChunkLoc> {
        let before = |l: &Listed| l.loc.end_item() <= item;
        let seg = self.segments.partition_point(|s| s.last().is_some_and(before));
        let at = self.segments.get(seg).map_or(0, |s| s.partition_point(before));
        let first = self.segments.get(seg).into_iter().flat_map(move |s| s.get(at..).unwrap_or_default());
        let rest = self.segments.get(seg + 1..).unwrap_or_default().iter().flat_map(|s| s.iter());
        first.chain(rest).map(|l| &l.loc)
    }

    pub fn len(&self) -> usize {
        self.segments.iter().map(|s| s.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }
}

/// Items of a track that no chunk held has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gap {
    pub items: (u64, u64),
    /// The piece of the chunk before them; None before the first
    pub before: Option<u64>,
    pub after: u64,
}

/// The open items a read took: their starts as they were and the ordinal of the first.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OpenPart {
    pub first_ordinal: u64,
    pub starts: OpenStarts,
}

/// Where the starts of an [OpenPart]'s items are.
#[derive(Debug)]
pub(crate) enum OpenStarts {
    /// A snapshot's open chunk, or what a writer that stopped left unsealed
    Chunk(Arc<OpenChunk>),
    /// A state track's puts in order (TL-194)
    State(Arc<StatePart>),
}

impl PartialEq for OpenStarts {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Chunk(a), Self::Chunk(b)) => a == b,
            // a state part is made again when the puts change
            (Self::State(a), Self::State(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for OpenStarts {}

impl OpenPart {
    /// The open items of `chunk`, the first numbered `first_ordinal`.
    pub(crate) fn chunk(first_ordinal: u64, chunk: Arc<OpenChunk>) -> Self {
        Self { first_ordinal, starts: OpenStarts::Chunk(chunk) }
    }

    /// The place of the item numbered `ordinal`, starting at `start`, among the open items with that start: it stays
    /// while the item is in the run, as an item that comes later with the same start goes after it.
    pub(crate) fn rank(&self, start: i64, ordinal: u64) -> u64 {
        let before = match &self.starts {
            OpenStarts::Chunk(c) => c.starts.partition_point(|s| *s < start),
            OpenStarts::State(part) => part.before(start),
        } as u64;
        let at = ordinal
            .checked_sub(self.first_ordinal)
            .expect("an open item is numbered from the part's first ordinal");
        at.checked_sub(before).expect("an item comes after the open items that start before it")
    }
}

/// Items of a track not sealed yet, sorted by start (an item after those with the same start): columns as the
/// chunk codecs take them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenChunk {
    pub starts: Vec<i64>,
    pub ends: Vec<i64>,
    pub flags: Vec<u32>,
    pub lengths: Vec<u32>,
    pub payload: Vec<u8>,
    /// Per relation whose items carry values, in definition order, a value per item: none for a track without
    pub relations: Vec<Vec<u64>>,
}

impl OpenChunk {
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// Each item's payload, in order.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the lengths add up to the payload bytes.
    pub fn payloads(&self) -> impl Iterator<Item = &[u8]> {
        let mut at = 0usize;
        self.lengths.iter().map(move |&len| {
            let from = at;
            at += len as usize;
            self.payload.get(from..at).expect("lengths add up to the payload bytes, pushed together")
        })
    }

    /// Where an item starting at `start` goes: after every item that starts at or before it.
    pub(crate) fn place(&self, start: i64) -> usize {
        self.starts.partition_point(|s| *s <= start)
    }

    /// Insert an item, with a value per relation whose items carry values, after every item that starts at or before
    /// it; returns its index.
    ///
    /// # Panics
    ///
    /// When `values` holds another count than the values each item here carries.
    pub(crate) fn insert(&mut self, (start, end, flags, payload): (i64, i64, u32, &[u8]), values: &[u64]) -> usize {
        let at = self.place(start);
        if self.relations.is_empty() && self.starts.is_empty() {
            self.relations = vec![Vec::new(); values.len()];
        }
        assert_eq!(self.relations.len(), values.len(), "an item carries a value per relation of its track");
        for (column, v) in self.relations.iter_mut().zip(values) {
            column.insert(at, *v);
        }
        if at == self.starts.len() {
            self.starts.push(start);
            self.ends.push(end);
            self.flags.push(flags);
            self.lengths.push(payload.len() as u32);
            self.payload.extend_from_slice(payload);
            return at;
        }
        let byte_at: usize = self.lengths.get(..at).expect("at is within the items").iter().map(|l| *l as usize).sum();
        self.starts.insert(at, start);
        self.ends.insert(at, end);
        self.flags.insert(at, flags);
        self.lengths.insert(at, payload.len() as u32);
        self.payload.splice(byte_at..byte_at, payload.iter().copied());
        at
    }

    /// A copy of the first `n` items.
    pub(crate) fn front(&self, n: usize) -> Self {
        let lengths = self.lengths.get(..n).expect("n is within the items").to_vec();
        let bytes: usize = lengths.iter().map(|l| *l as usize).sum();
        Self {
            starts: self.starts.get(..n).expect("n is within the items").to_vec(),
            ends: self.ends.get(..n).expect("n is within the items").to_vec(),
            flags: self.flags.get(..n).expect("n is within the items").to_vec(),
            lengths,
            payload: self.payload.get(..bytes).expect("lengths add up to the payload bytes").to_vec(),
            relations: self.relations.iter().map(|c| c.get(..n).expect("n is within the items").to_vec()).collect(),
        }
    }

    /// Keep the first `n` items, at most: O(items dropped).
    fn truncate(&mut self, n: usize) {
        if n >= self.len() {
            return;
        }
        let dropped: usize = self.lengths.get(n..).expect("n is within the items").iter().map(|l| *l as usize).sum();
        self.starts.truncate(n);
        self.ends.truncate(n);
        self.flags.truncate(n);
        self.lengths.truncate(n);
        self.payload.truncate(self.payload.len() - dropped);
        for c in &mut self.relations {
            c.truncate(n);
        }
    }

    /// Append the items of `other` from its item `from` on: O(items appended).
    fn extend_from(&mut self, other: &Self, from: usize) {
        let lengths = other.lengths.get(from..).unwrap_or_default();
        let bytes: usize = lengths.iter().map(|l| *l as usize).sum();
        self.starts.extend_from_slice(other.starts.get(from..).unwrap_or_default());
        self.ends.extend_from_slice(other.ends.get(from..).unwrap_or_default());
        self.flags.extend_from_slice(other.flags.get(from..).unwrap_or_default());
        self.lengths.extend_from_slice(lengths);
        let tail = other.payload.len() - bytes;
        self.payload
            .extend_from_slice(other.payload.get(tail..).expect("lengths add up to the payload bytes"));
        if self.relations.is_empty() {
            self.relations = vec![Vec::new(); other.relations.len()];
        }
        for (c, o) in self.relations.iter_mut().zip(&other.relations) {
            c.extend_from_slice(o.get(from..).unwrap_or_default());
        }
    }

    /// The items whose place `keep` holds true for, in as much memory as they take. `keep` has a place per item.
    fn kept(&self, keep: &[bool]) -> Self {
        fn of<T: core::marker::Copy>(column: &[T], keep: &[bool]) -> Vec<T> {
            let mut out = Vec::with_capacity(keep.iter().filter(|k| **k).count());
            out.extend(column.iter().zip(keep).filter(|(_, k)| **k).map(|(v, _)| *v));
            out
        }
        let lengths = of(&self.lengths, keep);
        let mut payload = Vec::with_capacity(lengths.iter().map(|l| *l as usize).sum());
        for (p, _) in self.payloads().zip(keep).filter(|(_, k)| **k) {
            payload.extend_from_slice(p);
        }
        Self {
            starts: of(&self.starts, keep),
            ends: of(&self.ends, keep),
            flags: of(&self.flags, keep),
            lengths,
            payload,
            relations: self.relations.iter().map(|c| of(c, keep)).collect(),
        }
    }

    /// Drop the first `n` items.
    fn drain_front(&mut self, n: usize) {
        let bytes: usize = self.lengths.drain(..n).map(|l| l as usize).sum();
        self.starts.drain(..n);
        self.ends.drain(..n);
        self.flags.drain(..n);
        self.payload.drain(..bytes);
        for c in &mut self.relations {
            c.drain(..n);
        }
    }

    /// The items overlapping `range` (all for None), numbered from `first_ordinal`.
    /// Item `i` of these, numbered from `first_ordinal`; None past the last.
    pub(crate) fn item(&self, first_ordinal: u64, i: usize) -> Option<EventItem> {
        let (start, end, flags, len) = (self.starts.get(i)?, self.ends.get(i)?, self.flags.get(i)?, self.lengths.get(i)?);
        let from: usize = self.lengths.get(..i)?.iter().map(|l| *l as usize).sum();
        Some(EventItem {
            ordinal: first_ordinal + i as u64,
            start: *start,
            end: *end,
            flags: *flags,
            payload: self.payload.get(from..from + *len as usize)?.to_vec(),
            suspect: false,
        })
    }

    pub fn items(&self, first_ordinal: u64, range: Option<TickSpan>, out: &mut Vec<EventItem>) {
        for (i, payload) in self.payloads().enumerate() {
            let (Some(&start), Some(&end), Some(&flags)) = (self.starts.get(i), self.ends.get(i), self.flags.get(i)) else {
                break;
            };
            if !overlaps(start, end, range) {
                continue;
            }
            out.push(EventItem {
                ordinal: first_ordinal + i as u64,
                start,
                end,
                flags,
                payload: payload.to_vec(),
                suspect: false,
            });
        }
    }
}

/// A copy of a track's open chunk made for snapshots: refreshed in place, only from the first item that changed,
/// once no snapshot holds it.
#[derive(Debug)]
struct OpenCopy {
    chunk: Arc<OpenChunk>,
    /// The track's version it copies
    version: u64,
    /// The first place, among every item ever open, where the open chunk changed since; u64::MAX for none
    dirty_from: u64,
}

/// What a track's readers share with its writer.
#[derive(Debug)]
struct TrackState {
    sealed: ChunkList,
    open: OpenChunk,
    /// Copies of the open chunk made for snapshots, the newest first: one a reader may still hold, one to refresh.
    /// A seal drops both: the open chunk then holds only the items after the sealed ones, cheap to copy anew, and a
    /// track no reader takes snapshots of keeps no copy past its next seal
    copies: [Option<OpenCopy>; 2],
    /// Items that left the open chunk, sealed or dropped, over the track's life: an open item's place plus this is its
    /// place among every item that was ever open
    drained: u64,
    /// Items copied into snapshots' copies of the open chunk, for tests
    #[cfg(test)]
    copied: u64,
    /// Counts every change
    version: u64,
    /// Its items go to the live log as they come
    logged: bool,
    /// When the open chunk last went from empty to holding items, or was last sealed with items left (live log only)
    open_since: Option<Duration>,
    /// The first open items taken out to be sealed: written as a chunk, or about to be, so the live log counts them
    /// as sealed
    sealing: usize,
    /// Per open item, at its place: the sequence number of its live log record, [NOT_LOGGED] for one not in the log; of a
    /// state track's item, which no log holds, how many puts came before it
    seqs: Vec<u64>,
    /// Of a state track in memory, oldest first: every put but those past the first so many is in this piece or one
    /// before it ([LiveTrack::puts_placed])
    placed: VecDeque<(u64, u64)>,
    /// The first open items known to be in the files: final, and their log records written ([LiveTrack::durable])
    durable: usize,
    /// The track's log was switched off before a seal of this many items: the open items past them leave the log at
    /// that seal, so none of them counts as durable meanwhile
    durable_cap: Option<usize>,
    /// Payload bytes of the open items past which the track holds its window W: those a seal may take
    front_bytes: usize,
    /// Items that came late and went to the backfill run, over the run's life
    late: u64,
    /// The newest sealed item's value of each relation whose items carry values: what a push before every open item
    /// is checked against; empty before the first seal
    sealed_last: Vec<u64>,
}

/// [TrackState::seqs] of an item not in the live log.
const NOT_LOGGED: u64 = u64::MAX;

impl TrackState {
    /// A track with no item yet, its sealed chunks listed in `sealed`.
    fn new(sealed: ChunkList) -> Self {
        Self {
            sealed,
            open: OpenChunk::default(),
            copies: [None, None],
            drained: 0,
            #[cfg(test)]
            copied: 0,
            version: 0,
            logged: false,
            open_since: None,
            sealing: 0,
            seqs: Vec::new(),
            placed: VecDeque::new(),
            durable: 0,
            durable_cap: None,
            front_bytes: 0,
            late: 0,
            sealed_last: Vec::new(),
        }
    }

    /// A copy of the open chunk as it is now: the newest copy when nothing changed since; else a copy no snapshot
    /// holds, refreshed from the first item that changed; else a new copy. A reader that lets go of its snapshots
    /// costs the items that changed since its last one, not the open chunk.
    fn open_copy(&mut self) -> Arc<OpenChunk> {
        if let [Some(newest), _] = &self.copies
            && newest.version == self.version
        {
            return Arc::clone(&newest.chunk);
        }
        let free = self
            .copies
            .iter_mut()
            .find(|c| c.as_ref().is_some_and(|c| Arc::strong_count(&c.chunk) == 1 && Arc::weak_count(&c.chunk) == 0));
        let copy = if let Some(mut c) = free.and_then(Option::take) {
            // a seal drops the copies: this one holds the open chunk's items as they were, from the same first
            let chunk = Arc::get_mut(&mut c.chunk).expect("no snapshot holds it");
            // items from the first that changed on are copied again
            let keep = usize::try_from(c.dirty_from.saturating_sub(self.drained)).unwrap_or(usize::MAX);
            let keep = keep.min(self.open.len()).min(chunk.len());
            chunk.truncate(keep);
            chunk.extend_from(&self.open, keep);
            self.count_copied(self.open.len() - keep);
            c.chunk
        } else {
            self.count_copied(self.open.len());
            Arc::new(self.open.clone())
        };
        let newest = OpenCopy {
            chunk: Arc::clone(&copy),
            version: self.version,
            dirty_from: u64::MAX,
        };
        // the newest first, then the newest left of the others: a copy dropped here lives on in its snapshots
        let older = self.copies.iter_mut().find_map(Option::take);
        self.copies = [Some(newest), older];
        copy
    }

    /// The puts of a state track so far: each was open once, and is still or was dropped.
    fn puts(&self) -> u64 {
        self.drained + self.open.len() as u64
    }

    /// Drop the open items of a state track that are in pieces before `seq`, but for the value in force where the items
    /// left begin: the last of them by start, of each key of a `keyed` track.
    fn drop_puts(&mut self, seq: u64, keyed: bool) {
        let gone = self.placed.partition_point(|(piece, _)| *piece < seq);
        let Some((_, puts)) = self.placed.drain(..gone).next_back() else {
            return;
        };
        let mut keep: Vec<bool> = self.seqs.iter().map(|n| *n >= puts).collect();
        for at in in_force(&self.open, &keep, keyed) {
            if let Some(k) = keep.get_mut(at) {
                *k = true;
            }
        }
        let starts = self.open.starts.iter().zip(&keep);
        let Some(last_tick) = starts.rev().find(|(_, kept)| !**kept).map(|(start, _)| *start) else {
            return;
        };
        let before = self.open.len();
        self.open = self.open.kept(&keep);
        self.seqs = self.seqs.iter().zip(&keep).filter(|(_, k)| **k).map(|(n, _)| *n).collect();
        let dropped = before - self.open.len();
        self.drained += dropped as u64;
        self.sealed.pass_puts(dropped, last_tick);
        self.copies = [None, None];
    }

    #[cfg(test)]
    fn count_copied(&mut self, items: usize) {
        self.copied += items as u64;
    }

    #[cfg(not(test))]
    #[expect(clippy::unused_self, reason = "the test build's twin counts on self")]
    fn count_copied(&mut self, _items: usize) {}
}

/// The places in `open`, a state track's items, of those `keep` lets go that say a value held where the items left begin:
/// the last by start; of a `keyed` track the last of each key, but a deletion only while an item of its key before it
/// stays, which would else be in force again.
fn in_force(open: &OpenChunk, keep: &[bool], keyed: bool) -> Vec<usize> {
    if !keyed {
        return keep.iter().rposition(|k| !k).into_iter().collect();
    }
    /// What the items of a key passed so far leave.
    #[derive(Default)]
    struct Key {
        /// An item of it stays
        stays: bool,
        /// Its last item let go, when it is to stay
        last: Option<usize>,
    }
    let mut keys: BTreeMap<&[u8], Key> = BTreeMap::new();
    for ((at, item), kept) in open.payloads().enumerate().zip(keep) {
        // the writer encoded every item of the track
        let Ok(item) = KeyedItem::read(item) else { continue };
        let key = keys.entry(item.key).or_default();
        if *kept {
            key.stays = true;
        } else {
            key.last = (item.value.is_some() || key.stays).then_some(at);
        }
    }
    keys.into_values().filter_map(|k| k.last).collect()
}

/// The live log of a run as a track's writer and its ticker reach it: the waiting records and the time now.
pub(crate) struct LogAt<'a> {
    pub log: &'a Mutex<LogWriter>,
    pub now: Duration,
    pub latency: Duration,
    /// The run whose log it is: its records are written up to [LiveRun::log_written_to]
    pub live: &'a LiveRun,
}

impl LogAt<'_> {
    /// The waiting records; a leaf lock: nothing else is locked while it is held.
    pub fn lock(&self) -> MutexGuard<'_, LogWriter> {
        self.log.held("a writer that panicked holding the live log leaves it in no state to trust")
    }
}

/// One events track of a run being written, see the [module docs](self).
#[derive(Debug)]
pub struct LiveTrack {
    pub def: TrackDefOwned,
    pub id: TrackId,
    /// The key of the clock the definition names; None when the run has no such clock.
    pub clock: Option<ClockKey>,
    kind: EventsDef,
    rules: TrackRules,
    /// The relations its items carry values of
    stored: StoredValues,
    state: Mutex<TrackState>,
    /// Its run's hub, raised after each change
    notify: Arc<Notify>,
    /// Tasks waiting for its counts
    pub(crate) waits: TrackWaits,
    /// The pieces dropped of the chain it is in ([LiveRun::drop_pieces_before], [LiveRun::drop_own_pieces])
    gone: Arc<GonePieces>,
    /// Its run's live log, written up to this sequence number
    log_written: Arc<AtomicU64>,
    /// Its run's pieces are in memory, the only copy
    memory: bool,
    /// Which live track of the process it is: a reopened run's count their changes from 0 again
    place: u64,
}

/// How a live track's open items become final.
#[derive(Debug, Clone)]
pub(crate) struct TrackRules {
    /// The reorder window W: a seal takes only open items past which W later ones exist
    pub window: u32,
    /// Its items come in order of start but for W places: an open item is final once W later items exist, at once
    /// when W is 0. A backfill run's track and a recovered track take items in any order: never final
    pub ordered: bool,
    /// A state track: its items are put in the files before they are open
    pub puts: bool,
    /// Its open items may go to the live log when it is slow: false for a track of a stream file of its own, whose
    /// items are in the files once sealed only
    pub logs: bool,
    /// The pieces dropped of its own chain; None for a track in its run's
    pub gone: Option<Arc<GonePieces>>,
}

impl TrackRules {
    /// The first open items a seal may take: all but the newest W.
    fn front(&self, open: &OpenChunk) -> usize {
        open.len().saturating_sub(self.window as usize)
    }

    /// The first open items that are final.
    fn final_open(&self, open: &OpenChunk) -> usize {
        if self.ordered { self.front(open) } else { 0 }
    }
}

/// What an insert into the open chunk left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Inserted {
    /// Items in the open chunk
    pub len: usize,
    /// Start of the newest final open item; None when no open item is final
    pub final_last: Option<i64>,
    /// Payload bytes of the open items a seal may take ([TrackRules::front])
    pub front_bytes: usize,
}

impl LiveTrack {
    fn version_now(&self) -> u64 {
        self.lock().version
    }

    fn lock(&self) -> MutexGuard<'_, TrackState> {
        self.state.held("a writer that panicked holding a track leaves it in no state to trust")
    }

    /// Insert an item into the open chunk with its relation values (one per relation whose items carry values), after
    /// every item that starts at or before it; what it left. A value of a relation that never decreases is checked
    /// against the item before its place and the item after it first. With the live log, an item of a logged track
    /// goes to it in the same critical section, so a reader of the log sees it once.
    pub(crate) fn insert(&self, item: (i64, i64, u32, &[u8]), values: &[u64], log: Option<&LogAt<'_>>) -> Result<Inserted, StoreError> {
        let (start, _, _, payload) = item;
        let mut s = self.lock();
        self.check_values(&s, start, values)?;
        let rules = &self.rules;
        let mut seq = if rules.puts { s.puts() } else { NOT_LOGGED };
        if let Some(log) = log {
            if s.logged {
                let p = Pending::item(self.kind, self.def.number.get(), self.def.clock.get(), item, values)?;
                // spirit-level: allow(nested-locks) logged in the track's critical section, seen once; order: track, then log
                seq = log.lock().push(p);
            }
            if s.open.is_empty() {
                s.open_since = Some(log.now);
            }
        }
        let (front, finals) = (rules.front(&s.open), rules.final_open(&s.open));
        let at = s.open.insert(item, values);
        debug_assert!(at >= finals, "an item never goes in before a final one");
        s.seqs.insert(at, seq);
        let now_front = rules.front(&s.open);
        if now_front > front {
            // the front gains the new item when it went in before the front's end, else the window's oldest
            let len = if at < now_front {
                payload.len()
            } else {
                *s.open.lengths.get(now_front - 1).expect("the front is of open items") as usize
            };
            s.front_bytes += len;
        }
        let now_final = rules.final_open(&s.open);
        let place = s.drained + at as u64;
        for c in s.copies.iter_mut().flatten() {
            c.dirty_from = c.dirty_from.min(place);
        }
        s.version += 1;
        let len = s.open.len();
        let final_last = now_final.checked_sub(1).map(|i| *s.open.starts.get(i).expect("final items are open items"));
        let front_bytes = s.front_bytes;
        if let Some(log) = log {
            self.slow_locked(&mut s, log)?;
        }
        let bound = Self::bound(&s, now_final);
        drop(s);
        self.notify.raise();
        self.waits.changed(bound, || self.counts());
        Ok(Inserted { len, final_last, front_bytes })
    }

    /// Whether `values`, of an item starting at `start`, are one per relation whose items carry values, and each
    /// of a relation that never decreases lies between the values of the items around the item's place: the item
    /// before it, open or the newest sealed, and the open item after it.
    fn check_values(&self, s: &TrackState, start: i64, values: &[u64]) -> Result<(), StoreError> {
        let track = self.def.number.get();
        if values.len() != self.stored.len() {
            let why = ItemRule::RelationValues { want: self.stored.len(), given: values.len() };
            return Err(StoreError::Refused(Refused::BadItem { track, why }));
        }
        if !self.stored.any_monotone() {
            return Ok(());
        }
        let at = s.open.place(start);
        for (k, (r, v)) in self.stored.0.iter().zip(values).enumerate() {
            if !r.monotone {
                continue;
            }
            let column = s.open.relations.get(k);
            let before = match at.checked_sub(1) {
                Some(i) => column.and_then(|c| c.get(i)),
                None => s.sealed_last.get(k),
            };
            let after = column.and_then(|c| c.get(at));
            let (side, neighbour) = match (before, after) {
                (Some(b), _) if v < b => (Neighbour::Before, *b),
                (_, Some(a)) if v > a => (Neighbour::After, *a),
                _ => continue,
            };
            let item = s.drained + at as u64;
            let why = ItemRule::RelationDecrease { relation: r.index, item, value: *v, side, neighbour };
            return Err(StoreError::Refused(Refused::BadItem { track, why }));
        }
        Ok(())
    }

    /// Items that came late and went to the backfill run, over the run's life.
    pub fn late_items(&self) -> u64 {
        self.lock().late
    }

    /// Count an item that came late and went to the backfill run.
    pub(crate) fn count_late(&self) {
        let mut s = self.lock();
        s.late = s.late.saturating_add(1);
        s.version += 1;
    }

    /// Switch the track's log on when its open chunk is older than the latency: a mark, then every open item.
    pub(crate) fn check_slow(&self, log: &LogAt<'_>) -> Result<(), StoreError> {
        self.slow_locked(&mut self.lock(), log)
    }

    fn slow_locked(&self, s: &mut TrackState, log: &LogAt<'_>) -> Result<(), StoreError> {
        if !self.rules.logs || s.logged || s.open_since.is_none_or(|since| log.now.saturating_sub(since) < log.latency) {
            return Ok(());
        }
        self.log_open(s, log)
    }

    /// Switch the track's log on: a mark, then every open item.
    fn log_open(&self, s: &mut TrackState, log: &LogAt<'_>) -> Result<(), StoreError> {
        s.logged = true;
        let (number, clock) = (self.def.number.get(), self.def.clock.get());
        let first_ordinal = s.sealed.items() + s.sealing as u64;
        let mark = LiveLogMark { track: number, on: true, first_ordinal };
        let mut l = log.lock();
        l.mark(mark, log.now)?;
        l.open_chunk(self.kind, number, clock, (&s.open, &mut s.seqs), s.sealing)
    }

    /// Switch the track's log off when its open chunk filled within the latency; called before a seal of the first
    /// `n` open items. A reader of the log drops the track's logged items at that seal's chunk, so the open items past
    /// it are no longer in the files: the log stays on while some of them count as durable, so the count never falls.
    pub(crate) fn check_fast(&self, log: &LogAt<'_>, n: usize) -> Result<(), StoreError> {
        let mut s = self.lock();
        if s.logged && s.open_since.is_some_and(|since| log.now.saturating_sub(since) < log.latency) {
            let finals = self.rules.final_open(&s.open);
            if self.durable(&mut s, finals) > n {
                return Ok(());
            }
            s.logged = false;
            s.durable_cap = Some(n);
            let mark = LiveLogMark {
                track: self.def.number.get(),
                on: false,
                first_ordinal: s.sealed.items() + s.sealing as u64,
            };
            // spirit-level: allow(nested-locks) logged in the track's critical section, seen once; order: track, then log
            log.lock().mark(mark, log.now)?;
        }
        Ok(())
    }

    /// Start the track's live log switched on (a new track is slow until a chunk of it fills within the latency), with the
    /// open items a track taken again has.
    pub(crate) fn log_from_start(&self, log: &LogAt<'_>) -> Result<(), StoreError> {
        if !self.rules.logs {
            return Ok(());
        }
        self.log_open(&mut self.lock(), log)
    }

    /// Run `f` on the open chunk without changing it.
    pub(crate) fn with_open<R>(&self, f: impl FnOnce(&OpenChunk) -> R) -> R {
        f(&self.lock().open)
    }

    /// A copy of the first `n` open items, taken out to be sealed: from now on the live log counts them as sealed, so
    /// a track switched to the log before [Self::sealed] doesn't log them again after their chunk.
    pub(crate) fn take_front(&self, n: usize) -> OpenChunk {
        let mut s = self.lock();
        s.sealing = n;
        s.open.front(n)
    }

    /// The puts of a state track so far; None for another track, whose items are in the files once sealed.
    pub(crate) fn puts(&self) -> Option<u64> {
        self.rules.puts.then(|| self.lock().puts())
    }

    /// The first `puts` puts of a state track are in piece `seq` or one before it, so they go once the pieces up to it are
    /// dropped ([Self::drop_pieces_before]).
    pub(crate) fn puts_placed(&self, puts: u64, seq: u64) {
        self.lock().placed.push_back((seq, puts));
    }

    /// Drop the sealed chunks in pieces before `seq` ([LiveRun::drop_pieces_before]), and of a state track the puts known
    /// to be in them ([Self::puts_placed]); the value in force where the puts left begin stays.
    pub(crate) fn drop_pieces_before(&self, seq: u64) {
        let mut s = self.lock();
        s.sealed.drop_before(seq);
        s.drop_puts(seq, self.def.repeat.is_keyed());
        s.version += 1;
        drop(s);
        self.notify.raise();
    }

    /// Drop the sealed chunks in the pieces gone of the chain it has to itself, those between others too
    /// ([LiveRun::drop_own_pieces]).
    fn drop_gone(&self) {
        let mut s = self.lock();
        s.sealed.drop_before(self.gone.first());
        if self.gone.changes() > 0 {
            let between = self.gone.between();
            s.sealed.drop_between(|seq| between.iter().any(|r| r.contains(&seq)));
        }
        s.version += 1;
        drop(s);
        self.notify.raise();
    }

    /// An entry said something of the track no item of it shows, a gap: subscribers look again.
    pub(crate) fn entry_said(&self) {
        self.notify.raise();
    }

    /// A seal of the items [Self::take_front] took failed: they are open again. A log switched off before it no
    /// longer holds them: none counts as durable.
    pub(crate) fn seal_failed(&self) {
        let mut s = self.lock();
        s.sealing = 0;
        if s.durable_cap.take().is_some() {
            s.seqs.fill(NOT_LOGGED);
            s.durable = 0;
        }
    }

    /// The first `n` open items leave the open chunk and `chunks` join the sealed ones, at once; with the live log
    /// (`now`), the open chunk's age starts again when items are left.
    pub(crate) fn sealed(&self, n: usize, chunks: Vec<Sealed>, now: Option<Duration>) {
        let mut s = self.lock();
        s.sealing = 0;
        let front = self.rules.front(&s.open);
        let bytes: usize = s.open.lengths.get(..n).expect("n is within the items").iter().map(|l| *l as usize).sum();
        if let Some(last) = n.checked_sub(1) {
            s.sealed_last = s.open.relations.iter().map(|c| *c.get(last).expect("n is within the items")).collect();
        }
        s.open.drain_front(n);
        s.seqs.drain(..n);
        s.durable = s.durable.saturating_sub(n);
        if s.durable_cap.take().is_some() {
            // the log was switched off before this seal: the items left are out of it
            s.seqs.fill(NOT_LOGGED);
            s.durable = 0;
        }
        s.front_bytes = if n <= front {
            s.front_bytes - bytes
        } else {
            // a flush seals items past the front: those left in it are counted again
            let left = self.rules.front(&s.open);
            s.open.lengths.get(..left).expect("the front is of open items").iter().map(|l| *l as usize).sum()
        };
        s.drained += n as u64;
        s.copies = [None, None];
        // a drop between the write of these chunks and now took their piece: they are not held
        for (c, nodes, sums) in chunks {
            if self.gone.has(c.piece.seq) {
                s.sealed.pass_dropped(&c);
                continue;
            }
            s.sealed.push(c, Some(&nodes));
            if let Some(sums) = sums {
                s.sealed.keep_last_group_sums(sums);
            }
        }
        if now.is_some() {
            s.open_since = now.filter(|_| !s.open.is_empty());
        }
        s.version += 1;
        let bound = Self::bound(&s, self.rules.final_open(&s.open));
        drop(s);
        self.notify.raise();
        self.waits.changed(bound, || self.counts());
    }

    /// Each count at most: the sealed and stable ones exact, the durable one at most the stable one.
    fn bound(s: &TrackState, final_open: usize) -> ItemCounts {
        let sealed = s.sealed.items();
        let stable = sealed + final_open as u64;
        ItemCounts { sealed, stable, durable: stable }
    }

    /// The track's item counts now, without copying its open items.
    pub fn counts(&self) -> ItemCounts {
        let mut s = self.lock();
        let final_open = self.rules.final_open(&s.open);
        let durable_open = self.durable(&mut s, final_open);
        let sealed = s.sealed.items();
        ItemCounts {
            sealed,
            stable: sealed + final_open as u64,
            durable: sealed + durable_open as u64,
        }
    }

    /// The track as it is now, without waiting: None while its writer holds it.
    pub fn try_snapshot(&self) -> Option<TrackSnapshot> {
        let s = match self.state.try_lock() {
            Ok(s) => s,
            Err(std::sync::TryLockError::WouldBlock) => return None,
            // poisoned: lock() says why
            Err(std::sync::TryLockError::Poisoned(_)) => self.lock(),
        };
        Some(self.snapshot_of(s))
    }

    /// The track as it is now: its sealed chunks and a copy of its open chunk.
    pub fn snapshot(&self) -> TrackSnapshot {
        self.snapshot_of(self.lock())
    }

    fn snapshot_of(&self, mut s: MutexGuard<'_, TrackState>) -> TrackSnapshot {
        let open = s.open_copy();
        let final_open = self.rules.final_open(&open);
        let durable_open = self.durable(&mut s, final_open);
        TrackSnapshot {
            id: self.id,
            number: self.def.number.get(),
            clock: self.clock,
            sealed: s.sealed.clone(),
            final_open,
            durable_open,
            late: s.late,
            open,
            version: s.version,
            tail_damage: Vec::new(),
            tail_damage_places: 0,
            memory: self.memory,
            state: self.def.repeat.state().is_some(),
            place: self.place,
        }
    }

    /// The first open items in the files: final, with every one's log record written.
    /// Items before them never change, so the count only grows past what it was until a seal takes them.
    fn durable(&self, s: &mut TrackState, final_open: usize) -> usize {
        let written = self.log_written.load(Ordering::Acquire);
        let upto = s.durable_cap.map_or(final_open, |cap| cap.min(final_open));
        while s.durable < upto && s.seqs.get(s.durable).is_some_and(|q| *q <= written) {
            s.durable += 1;
        }
        s.durable.min(upto)
    }
}

/// Which items of a track a reader counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    /// Items in sealed chunks ([TrackSnapshot::sealed_items]).
    Sealed,
    /// Items whose ordinals are final ([TrackSnapshot::stable_items]).
    Stable,
    /// Stable items that are also in the files ([TrackSnapshot::durable_items]).
    Durable,
}

/// A track's item counts at one moment, as [TrackSnapshot] gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemCounts {
    /// Items in sealed chunks.
    pub sealed: u64,
    /// Items whose ordinals are final: the sealed ones and the final open ones.
    pub stable: u64,
    /// Stable items that are also in the files: the sealed ones and those the live log has written.
    pub durable: u64,
}

impl ItemCounts {
    /// The count `count` names.
    pub fn get(&self, count: Count) -> u64 {
        match count {
            Count::Sealed => self.sealed,
            Count::Stable => self.stable,
            Count::Durable => self.durable,
        }
    }
}

/// The items of a track that a run kept in memory dropped with its oldest pieces.
///
/// Of a state track the value in force before the first put held stays, at the tick it was put, and is not among them.
/// Every dropped item starts at or before [Self::last_tick_dropped], and no item of the track starts after it and
/// before [Self::first_tick_held]. An item may run past its start: where the dropped items end is not known, as the
/// pieces held name only where the track's starts went on from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The ordinals dropped: always from 0, every item before the first held one.
    pub items: Range<u64>,
    /// The start of the last item dropped.
    pub last_tick_dropped: i64,
    /// The first tick of the items still held; None when the track holds none.
    pub first_tick_held: Option<i64>,
}

/// A chunk a writer sealed: where it is, its leaf nodes, and its sums of 128 items.
pub(crate) type Sealed = (ChunkLoc, Vec<LeafNode>, Option<ChunkSums>);

/// One track as a snapshot holds it: immutable.
#[derive(Debug, Clone)]
pub struct TrackSnapshot {
    pub id: TrackId,
    pub number: u32,
    /// The key of the track's clock; None when its run names no such clock, or its definition was not read.
    pub clock: Option<ClockKey>,
    pub sealed: ChunkList,
    /// Items after the sealed ones, sorted by start. Their ordinals follow the sealed items. Past the final ones
    /// (`final_open`) they are provisional: an item that comes later with an earlier start goes before them and
    /// moves them up by one. An ordinal below [Self::stable_items] is final.
    pub open: Arc<OpenChunk>,
    /// The first open items that are final ([Self::stable_items]); at most the open items
    final_open: usize,
    /// The first final open items in the files ([Self::durable_items]); at most the final ones
    durable_open: usize,
    /// Items that came late ([Self::late_items])
    late: u64,
    /// Changes of the track up to this snapshot.
    pub version: u64,
    /// A follower's damage after the track's last chunk that no block is known to own: the first places, and how
    /// many ([EventCount::tail_damage](crate::EventCount::tail_damage))
    tail_damage: Vec<Damage>,
    tail_damage_places: u64,
    /// Its run's pieces are in memory, the only copy: it has no file
    memory: bool,
    /// A state track: its items are puts, in no chunk
    state: bool,
    /// Which live track of the process it is of, or which session of the run a follower follows: each counts
    /// [Self::version] from 0
    place: u64,
}

impl TrackSnapshot {
    /// Tells `h` which items it holds: two snapshots of a run's track that tell the same hold the same items.
    pub(crate) fn mark(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (self.place, self.version, self.tail_damage_places, self.len()).hash(h);
    }

    /// A track of a run another process writes, as a follower reads it ([crate::follow]): no item of it is stable
    /// past the sealed ones, none came late here. `open` comes with whether it is a state track's;
    /// `version` counts from 0 in the session that `place` names.
    pub(crate) fn followed(
        id: TrackId,
        number: u32,
        clock: Option<ClockKey>,
        sealed: ChunkList,
        (open, state): (Arc<OpenChunk>, bool),
        (place, version): (u64, u64),
        (tail_damage, tail_damage_places): (Vec<Damage>, u64),
    ) -> Self {
        Self {
            id,
            number,
            clock,
            sealed,
            open,
            final_open: 0,
            durable_open: 0,
            late: 0,
            version,
            tail_damage,
            tail_damage_places,
            // another process writes it: to a file, the only home two processes share
            memory: false,
            state,
            place,
        }
    }

    /// Where the track's last sealed chunk lies, as damage names a place: (piece number, offset).
    pub(crate) fn last_place(sealed: &ChunkList) -> Option<(usize, u64)> {
        sealed
            .len()
            .checked_sub(1)
            .and_then(|i| sealed.get(i))
            .map(|c| (usize::try_from(c.piece.seq).unwrap_or(usize::MAX), c.offset))
    }

    /// Items in the track.
    pub fn len(&self) -> u64 {
        self.sealed.items() + self.open.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The items the files hold for good: the sealed ones, of a state track its puts.
    pub(crate) fn kept_items(&self) -> u64 {
        if self.state { self.len() } else { self.sealed.items() }
    }

    /// Items in sealed chunks, held or dropped, and a state track's puts dropped: their ordinals are final.
    pub fn sealed_items(&self) -> u64 {
        self.sealed.items()
    }

    /// The items a run kept in memory dropped with its oldest pieces; None when none was.
    pub fn dropped(&self) -> Option<Dropped> {
        let last_tick_dropped = self.sealed.dropped_last_tick()?;
        Some(Dropped {
            items: 0..self.sealed.dropped_end(),
            last_tick_dropped,
            first_tick_held: self.sealed.first_tick().or_else(|| self.open.starts.first().copied()),
        })
    }

    /// The items a keep rule let go of with pieces between those held, in order (CORE-277).
    pub fn dropped_between(&self) -> Vec<Range<u64>> {
        self.sealed.between.iter().map(|(items, _)| items.clone()).collect()
    }

    /// Items whose ordinals are final: the sealed ones and the open ones past which the track's writer holds W later
    /// items (every open item when W is 0). An item never goes in before one of them.
    ///
    /// What holds: in the writer's process a stable item never changes its ordinal, times, flags or payload, and
    /// sealed chunks never change. Across a crash of the writer, recovery keeps what is in the files: with W = 0 only
    /// the newest items can be lost, so no surviving ordinal changes; with W > 0 an item that came out of order and
    /// whose log record was not written yet can be lost, and the later open items' ordinals then shift down. Where a
    /// crash must change nothing, read [Self::durable_items].
    ///
    /// A follower knows no window: its stable items are the sealed ones. A backfill run's open items are never
    /// stable: they take any order. A state track has none but those dropped: it is read by tick
    /// ([state_at](crate::ChainReader::state_at)), never by ordinal, and a put may come at any tick.
    pub fn stable_items(&self) -> u64 {
        self.sealed.items() + self.final_open as u64
    }

    /// The stable items that are also in the files, so a recovery after a crash of the writer gives them the same
    /// ordinals: the sealed ones and the first final open items whose live log records are written. Without the live
    /// log, or on a track whose log is off, these are the sealed items. Written means handed to the piece file: what
    /// a crash of the machine keeps depends on the run's sync policy.
    pub fn durable_items(&self) -> u64 {
        self.sealed.items() + self.durable_open as u64
    }

    /// Items of this track that came late and went to the backfill run, since the writer started: never reset within
    /// a run, kept in memory only (a follower's and a recovered run's count is 0).
    pub fn late_items(&self) -> u64 {
        self.late
    }

    /// Reads on the packed chunks ([EventReads]): the sealed chunks through `cache`, then the open items. Refuses a
    /// track whose chunks overlap in time (a backfill run's).
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the directory is made of the sealed chunks.
    pub fn reads(&self, cache: Arc<ChunkCache>) -> Result<EventReads<'static>, StoreError> {
        let dir = self.sealed.directory(self.id)?;
        let (sealed, id) = (self.sealed.clone(), self.id);
        let (cache_for_held, cache_for_kept) = (Arc::clone(&cache), Arc::clone(&cache));
        let fetch: crate::read::Fetch<'static, usize> = Box::new(move |i, copy, keep| {
            let c = sealed.get(i).expect("the directory is made of these chunks");
            // the reads keep what they check in the cache themselves
            cache.copy((id, c), copy, if keep == Keep::Yes { Keep::No } else { keep })
        });
        let (list, prefix_cache) = (self.sealed.clone(), Arc::clone(&cache_for_kept));
        let prefix: crate::read::FetchPrefix<'static, usize> = Box::new(move |i, n, buf| {
            let c = list.get(i).expect("the directory is made of these chunks");
            prefix_cache.read_prefix(c, n, buf)
        });
        let open = OpenItems {
            chunk: Arc::clone(&self.open),
            first: self.sealed.items(),
            suspect: Vec::new(),
        };
        let (list, d, held_cache) = (self.sealed.clone(), Arc::clone(&dir), Arc::clone(&cache_for_held));
        let held: crate::read::HeldBy<'static> = Box::new(move |chunks, f| {
            let (Some(first), Some(last)) = (chunks.clone().next(), chunks.clone().last()) else {
                return;
            };
            let (Some(from), Some(to)) = (list.get(d.given(first)), list.get(d.given(last))) else {
                return;
            };
            held_cache.held_between(from, to, |seq, offset| {
                if let Some(i) = list.position(seq, offset).and_then(|g| d.index_of(g))
                    && chunks.contains(&i)
                {
                    f(i);
                }
            });
        });
        let ram = crate::read::Ram::Cache { cache: cache_for_held, held, memory: self.memory };
        let tail = (self.tail_damage.clone(), self.tail_damage_places);
        let list = self.sealed.clone();
        let access = crate::read::Access::new(fetch)
            .with_prefix(prefix)
            .with_key(Box::new(move |i| list.get(i).map(ChunkCache::key)));
        let dir = crate::read::EventDir::Whole { dir, access };
        Ok(EventReads::new(self.id, dir, open, false)?
            .with_ram(ram)
            .with_kept(cache_for_kept)
            .with_lost_tail(None, tail.0, tail.1))
    }

    /// Reads of sealed chunk `c` alone, as [Self::reads] reads each: for a track whose chunks overlap in time.
    pub(crate) fn chunk_reads(&self, c: &ChunkLoc, cache: &Arc<ChunkCache>) -> Result<EventReads<'static>, StoreError> {
        let (id, key) = (self.id, ChunkCache::key(c));
        let (by_fetch, by_prefix) = ((Arc::clone(cache), c.clone()), (Arc::clone(cache), c.clone()));
        let fetch: crate::read::Fetch<'static, usize> = Box::new(move |_, copy, keep| {
            let (cache, c) = &by_fetch;
            cache.copy((id, c), copy, if keep == Keep::Yes { Keep::No } else { keep })
        });
        let prefix: crate::read::FetchPrefix<'static, usize> = Box::new(move |_, n, buf| by_prefix.0.read_prefix(&by_prefix.1, n, buf));
        let dir = Directory::build(Arc::clone(self.sealed.dir.verdicts()), vec![c.entry()]);
        dir.checked(id)?;
        let access = crate::read::Access::new(fetch).with_prefix(prefix).with_key(Box::new(move |_| Some(key)));
        let open = OpenItems { chunk: Arc::default(), first: 0, suspect: Vec::new() };
        let dir = crate::read::EventDir::Whole { dir: Arc::new(dir), access };
        Ok(EventReads::new(id, dir, open, false)?.with_kept(Arc::clone(cache)))
    }

    /// Items overlapping `range` (all of them for None), in order of start, then ordinal: the sealed chunks', read
    /// through `cache`, and the open ones, whose ordinals are provisional ([Self::open]). Stops at the first chunk
    /// that doesn't read and says which; the items are those before it. Chunks that overlap in time (a backfill
    /// run's) are read in order of first start, so the items are those starting before the bad chunk's first start,
    /// held whole and sorted: a large range of such a track is read with the timeline's [Cursor](crate::Cursor).
    pub fn items(&self, range: Option<TickSpan>, cache: &ChunkCache) -> Result<ItemsRead, StoreError> {
        let mut items: Vec<EventItem> = Vec::new();
        let ordered = self.sealed.is_ordered();
        let sorted = ordered && self.open.starts.first().is_none_or(|f| self.sealed.last_tick().is_none_or(|l| l <= *f));
        let by_start;
        let chunks: Box<dyn Iterator<Item = &ChunkLoc>> = match range {
            Some(r) if ordered => Box::new(self.sealed.reaching(r.start().0)),
            _ if ordered => Box::new(self.sealed.iter()),
            _ => {
                by_start = self.sealed.by_start();
                Box::new(by_start.chunks().iter())
            }
        };
        for c in chunks {
            if let Some(r) = range {
                if c.first_tick >= r.end().0 {
                    if ordered {
                        break;
                    }
                    continue;
                }
                if c.latest_end.max(c.last_tick) < r.start().0 {
                    continue;
                }
            }
            let Ok(parsed) = cache.checked(self.id, c, &self.sealed.cell(c))? else {
                let stopped = c.damage();
                if !sorted {
                    self.open.items(self.sealed.items(), range, &mut items);
                    ordered_prefix(&mut items, Some(c.first_tick));
                }
                return Ok(ItemsRead { items, stopped: Some(stopped) });
            };
            read_items(&parsed, 0, range, &mut items)?;
        }
        self.open.items(self.sealed.items(), range, &mut items);
        if !sorted {
            ordered_prefix(&mut items, None);
        }
        Ok(ItemsRead { items, stopped: None })
    }
}

/// A run as a snapshot holds it.
#[derive(Debug, Clone)]
pub struct RunSnapshot {
    pub run: RunId,
    /// Events tracks by id.
    pub tracks: BTreeMap<TrackId, TrackSnapshot>,
    /// Series tracks' open frames by id: samples no seal wrote yet. Those sealed are in the run's chains.
    pub series: BTreeMap<TrackId, OpenSeries>,
    /// The run late items of this one went to, while it is written.
    pub backfill: Option<Box<Self>>,
    /// Its writer keeps it off the timeline until a put shows it ([RunOptions::kept_back](crate::RunOptions::kept_back)).
    pub kept_back: bool,
}

/// Why a run takes no more data (CORE-277): a judge was behind by all that the rule of track `track` allows, and the rule says to
/// stop then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stopped {
    pub track: TrackId,
    /// The names of those behind
    pub judges: Vec<String>,
    /// Bytes the rule lets wait for them
    pub wait_max: u64,
}

impl Stopped {
    /// The reason of the run's [Abort](eventfull_core::Abort).
    pub(crate) fn reason(&self) -> String {
        let (track, max, judges) = (self.track.0, self.wait_max, self.judges.join(", "));
        format!("stopped by the keep rule of track {track:x}: more than {max} bytes waited for {judges}")
    }
}

/// A run being written, as its readers in the writer's process see it.
#[derive(Debug)]
pub struct LiveRun {
    pub run: RunId,
    /// Where its chunks' verdicts are kept
    verdicts: Arc<VerdictTable>,
    tracks: Mutex<BTreeMap<TrackId, Arc<LiveTrack>>>,
    /// Each series track's count of changes, pushes and seals: its version for subscribers
    series: Mutex<BTreeMap<TrackId, u64>>,
    /// Each series track's open frames, shared with its writer
    series_open: Mutex<BTreeMap<TrackId, Arc<dyn AnyFrames>>>,
    /// Each bank's open changes, shared with its writer
    banks: Mutex<BTreeMap<TrackId, Arc<LiveBank>>>,
    backfill: Mutex<Option<Arc<Self>>>,
    notify: Arc<Notify>,
    /// Set once, when a keep rule stops the run: it takes no more data, until it is taken up again
    stopped: std::sync::OnceLock<Stopped>,
    /// The run's live log is written up to this sequence number of its records
    log_written: Arc<AtomicU64>,
    /// The live log was written since its tracks' durable waits were last looked at
    durable_due: AtomicBool,
    /// The pieces dropped of its chain: none but in a run kept in memory, whose bound drops its oldest ones
    gone: Arc<GonePieces>,
    /// Its pieces are in memory, the only copy: a memory project's run, with no file
    memory: bool,
    /// When it is on the timeline
    shows: Shows,
    /// The writer whose describe records [Self::described] reads, set once it is made
    writer: OnceLock<Weak<crate::write::Shared>>,
    /// The definitions read so far and the writer's additions they hold
    described: Mutex<(Seen, Arc<Described>)>,
    /// How far its writer said it has written, by track and by clock ([Self::covered], [Self::covered_of])
    covered: Mutex<Coverage>,
    /// How often one of these ticks moved or the writer added a definition
    writer_moves: AtomicU64,
    /// Its writer went without closing it ([Self::leave])
    left: AtomicBool,
    /// Its writer closed it, and all it was handed is in files
    whole: AtomicBool,
}

/// How far a run's writer said it has written.
#[derive(Debug, Default)]
struct Coverage {
    clocks: BTreeMap<ClockKey, ClockCoverage>,
    /// The producer's tracks, each with its clock and up to where it is written
    tracks: BTreeMap<TrackId, (ClockKey, Option<i64>)>,
}

/// How far a run is written on one clock.
#[derive(Debug, Default)]
struct ClockCoverage {
    /// Up to where the writer said every track is written
    said: Option<i64>,
    /// The tracks of the clock that have not ended
    open: BTreeSet<TrackId>,
    /// The live edge as last found; it never goes back
    edge: Option<i64>,
    /// A track moved, came or ended since the edge was found
    stale: bool,
}

impl Coverage {
    /// The live edge of `clock`: what was said of the whole run, else the least of its tracks that have not ended,
    /// none while one of these has nothing said of it. The tracks are looked at once after a change, not at each ask.
    fn edge(&mut self, clock: ClockKey) -> Option<i64> {
        let c = self.clocks.get_mut(&clock)?;
        if c.stale && c.said.is_none() {
            let of = |t: &TrackId| self.tracks.get(t).and_then(|(_, to)| *to);
            // one without a tick is the least of all
            let least = c.open.iter().map(of).min().flatten();
            c.edge = c.edge.max(least);
        }
        c.stale = false;
        c.edge
    }

    /// Track `id` on `clock` is written from now on: it holds the edge back until something is said of it.
    fn add(&mut self, id: TrackId, clock: ClockKey) {
        // the edge as it is without the track
        self.edge(clock);
        self.tracks.insert(id, (clock, None));
        let c = self.clocks.entry(clock).or_default();
        c.open.insert(id);
        c.stale = true;
    }

    /// Every track is written up to `t` of `clock`; whether that moved.
    fn cover_clock(&mut self, clock: ClockKey, t: i64) -> bool {
        self.edge(clock);
        let c = self.clocks.entry(clock).or_default();
        let moved = c.said < Some(t);
        c.said = c.said.max(Some(t));
        c.edge = c.edge.max(c.said);
        moved
    }

    /// Track `id` is written up to `t`; whether that moved. One the producer does not write is passed over.
    fn cover_track(&mut self, id: TrackId, t: i64) -> bool {
        let Some((clock, to)) = self.tracks.get_mut(&id) else {
            return false;
        };
        let moved = *to < Some(t);
        *to = (*to).max(Some(t));
        if let Some(c) = self.clocks.get_mut(&*clock) {
            c.stale |= moved;
        }
        moved
    }

    /// Track `id` gets nothing more; whether it held the edge back until now.
    fn end(&mut self, id: TrackId) -> bool {
        let Some(&(clock, _)) = self.tracks.get(&id) else { return false };
        // the edge as the track lets it: once the last one ended, no track says where it is
        self.edge(clock);
        let Some(c) = self.clocks.get_mut(&clock) else { return false };
        let ended = c.open.remove(&id);
        c.stale |= ended;
        ended
    }
}

/// When a run being written is on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shows {
    /// From its first track.
    AsWritten,
    /// Once a put shows it.
    KeptBack,
}

impl Shows {
    /// As [RunOptions::kept_back](crate::RunOptions::kept_back) says.
    pub(crate) const fn of(kept_back: bool) -> Self {
        if kept_back { Self::KeptBack } else { Self::AsWritten }
    }
}

/// `held` with what the describe records `records` add.
fn with_records(held: &Described, records: &[Vec<u8>]) -> Result<Arc<Described>, StoreError> {
    let mut next = held.clone();
    for r in records {
        next.take(r)?;
    }
    Ok(Arc::new(next))
}

impl LiveRun {
    /// Run `run`, its chunks' verdicts kept in `verdicts`, its pieces only in memory with `memory`, on the timeline as
    /// `shows` says.
    pub(crate) fn new(run: RunId, verdicts: Arc<VerdictTable>, memory: bool, shows: Shows) -> Arc<Self> {
        let marks = verdicts.marks();
        Arc::new(Self {
            run,
            memory,
            shows,
            verdicts,
            tracks: Mutex::new(marks.lock("live.tracks"), Default::default()),
            series: Mutex::new(marks.lock("live.series"), Default::default()),
            series_open: Mutex::new(marks.lock("live.series_open"), Default::default()),
            banks: Mutex::new(marks.lock("live.banks"), Default::default()),
            backfill: Mutex::new(marks.lock("live.backfill"), Default::default()),
            notify: Arc::default(),
            log_written: Arc::default(),
            durable_due: AtomicBool::new(false),
            gone: Arc::default(),
            writer: OnceLock::new(),
            described: Mutex::new(marks.lock("live.described"), Default::default()),
            covered: Mutex::new(marks.lock("live.covered"), Default::default()),
            writer_moves: AtomicU64::new(0),
            left: AtomicBool::new(false),
            whole: AtomicBool::new(false),
            stopped: std::sync::OnceLock::new(),
        })
    }

    /// Its writer keeps it off the timeline until a put shows it.
    pub(crate) fn is_kept_back(&self) -> bool {
        self.shows == Shows::KeptBack
    }

    /// The run's live edge on `clock`, for drawing: the tick up to which its writer said that every track is written
    /// ([crate::RunWriter::cover_to]), or where it said nothing of the clock as a whole, the least of what it said of the clock's
    /// tracks that have not ended ([crate::RunWriter::cover_track_to]). None while one of these has nothing said of it.
    /// It never goes back, not for a track that comes later either.
    ///
    /// A live reader puts its cursor here and draws each track's newest sample up to it. It promises nothing for a
    /// track: a module may say anything, and a track added since may still get items before it. What a track is written
    /// up to is told by a cursor ([crate::RunCursor::complete_to]).
    pub fn covered(&self, clock: ClockKey) -> Option<i64> {
        self.covered.held("no panic holds the covered ticks").edge(clock)
    }

    /// The tick up to which track `id`, on `clock`, is written: the later of what its writer said of the track and of
    /// the whole run on the clock. None on a clock the track does not count.
    pub(crate) fn covered_of(&self, id: TrackId, clock: ClockKey) -> Option<i64> {
        let covered = self.covered.held("no panic holds the covered ticks");
        if covered.tracks.get(&id).is_some_and(|(own, _)| *own != clock) {
            return None;
        }
        let said = covered.clocks.get(&clock).and_then(|c| c.said);
        said.max(covered.tracks.get(&id).and_then(|(_, to)| *to))
    }

    /// The writer has written every track of the run up to `t` of `clock`; a tick before the last one said changes
    /// nothing. Subscribers are raised when it moves.
    pub(crate) fn cover_to(&self, clock: ClockKey, t: i64) {
        self.covers(|c| c.cover_clock(clock, t));
    }

    /// The writer has written track `id` up to `t` of its clock, as [Self::cover_to].
    pub(crate) fn cover_track_to(&self, id: TrackId, t: i64) {
        self.covers(|c| c.cover_track(id, t));
    }

    /// Track `id` gets nothing more and holds the live edge back no longer.
    pub(crate) fn end_track(&self, id: TrackId) {
        self.covers(|c| c.end(id));
    }

    /// The producer writes track `id` on `clock`, which holds the live edge back until something is said of it.
    pub(crate) fn writes_track(&self, id: TrackId, clock: ClockKey) {
        self.covered.held("no panic holds the covered ticks").add(id, clock);
    }

    /// What `change` does to the coverage; subscribers are raised when it says that something moved.
    fn covers(&self, change: impl FnOnce(&mut Coverage) -> bool) {
        let moved = change(&mut self.covered.held("no panic holds the covered ticks"));
        if moved {
            self.writer_moves.fetch_add(1, Ordering::Release);
            self.notify.raise();
        }
    }

    /// The writer added a clock, a map or a bundle, or changed a map: subscribers are raised.
    pub(crate) fn defined(&self) {
        self.writer_moves.fetch_add(1, Ordering::Release);
        self.notify.raise();
    }

    /// How often a covered tick moved or a definition was added.
    pub(crate) fn writer_moves(&self) -> u64 {
        self.writer_moves.load(Ordering::Acquire)
    }

    /// Read the definitions from `writer` from now on.
    pub(crate) fn describe_from(&self, writer: Weak<crate::write::Shared>) {
        // set once, by the writer's maker
        _ = self.writer.set(writer);
    }

    /// The tracks that the project file defines, which [Self::described] does not tell, and the clocks it gives the run
    /// once closed; None once its writer is gone.
    pub(crate) fn in_file(&self) -> Option<(Vec<TrackId>, Vec<eventfull_time::Clock>)> {
        let writer = self.writer.get()?.upgrade()?;
        Some((writer.shared_tracks(), writer.clocks_in_file()))
    }

    /// What the run's definitions and typed items say now, as its files will hold them; only what the writer added
    /// since the last call is decoded. Once the writer is gone, what was read last.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the definitions read (a poisoned lock).
    pub fn described(&self) -> Result<Arc<Described>, StoreError> {
        let (from, held) = {
            let d = self.described.held("no panic holds the definitions read");
            (d.0, Arc::clone(&d.1))
        };
        let Some(writer) = self.writer.get().and_then(Weak::upgrade) else {
            return Ok(held);
        };
        let mut records = Vec::new();
        let to = writer.describe_since(from, &mut records)?;
        if to == from {
            return Ok(held);
        }
        let next = with_records(&held, &records)?;
        let mut d = self.described.held("no panic holds the definitions read");
        // a reader that took more meanwhile keeps its own
        if d.0 < to {
            *d = (to, Arc::clone(&next));
        }
        Ok(Arc::clone(&d.1))
    }

    /// Take the definitions the writer holds, for readers that come once it is gone ([Self::described]). Of a writer whose thread
    /// panicked with them in hand, what was read last stays. Called in a drop: nothing here panics.
    fn take_last_described(&self) {
        let Some(writer) = self.writer.get().and_then(Weak::upgrade) else {
            return;
        };
        let Some((from, held)) = self.described.held_unless_poisoned().map(|d| (d.0, Arc::clone(&d.1))) else {
            return;
        };
        let mut records = Vec::new();
        let Some(Ok(to)) = writer.describe_since_at_drop(from, &mut records) else {
            return;
        };
        // records that don't read were refused as they were made
        let Ok(next) = with_records(&held, &records) else { return };
        if let Some(mut d) = self.described.held_unless_poisoned().filter(|d| d.0 < to) {
            *d = (to, next);
        }
    }

    /// The pieces dropped, shared: a run kept in memory adds to them at each drop.
    pub(crate) fn gone(&self) -> Arc<GonePieces> {
        Arc::clone(&self.gone)
    }

    /// The pieces before `seq` were dropped: every track's list of sealed chunks drops theirs, so a snapshot taken
    /// from now on names none of them. A read through a snapshot taken before, of a chunk no cache holds, answers
    /// [StoreError::NoLongerHeld].
    pub(crate) fn drop_pieces_before(&self, seq: u64) {
        self.gone.drop_before(seq);
        // a track in a chain of its own numbers its pieces otherwise
        for t in self.tracks().iter().filter(|t| Arc::ptr_eq(&t.gone, &self.gone)) {
            t.drop_pieces_before(seq);
        }
    }

    /// The pieces that [MemoryHome::gone] names of the chain that track `id` has to itself were dropped, as
    /// [Self::drop_pieces_before] says, those between others too.
    pub(crate) fn drop_own_pieces(&self, id: TrackId) {
        match self.track(id) {
            Some(t) => t.drop_gone(),
            None => self.series_changed(id),
        }
    }

    /// The chunks of track `id` in a chain of its own are in the project's chain now, each where `placed` says by its first item.
    pub(crate) fn own_moved(&self, id: TrackId, placed: &BTreeMap<u64, (Placed, u32)>) {
        match self.track(id) {
            Some(t) => {
                t.lock().sealed.relocate(placed);
                t.notify.raise();
            }
            None => self.series_changed(id),
        }
    }

    /// The run's live log is written up to sequence number `pushed`; called under the run's shared lock, so logs
    /// are written in the order taken. [Self::wake_durable_if_due] wakes the waits after the lock is let go.
    pub(crate) fn log_written_to(&self, pushed: u64) {
        self.log_written.fetch_max(pushed, Ordering::Release);
        self.durable_due.store(true, Ordering::Release);
    }

    /// Wake the waits for durable counts the live log's writes since the last call reached; called with no lock of
    /// the run held.
    pub(crate) fn wake_durable_if_due(&self) {
        if self.durable_due.swap(false, Ordering::AcqRel) {
            for t in self.tracks() {
                t.waits.log_written(|| t.counts());
            }
        }
    }

    /// The run's writer went without closing it, and its backfill runs' with it: readers of this process find the run
    /// at its end. Nothing is written, so the next open of the project recovers the run.
    pub(crate) fn leave(&self) {
        if let Some(b) = self.backfill() {
            b.leave();
        }
        self.take_last_described();
        self.left.store(true, Ordering::Release);
        self.notify.raise();
    }

    /// Whether the run's writer went without closing it.
    ///
    /// A push looks here before it puts an item in and again after. A reader looks here first, then takes the open
    /// items, under the lock the push puts its item in with. So a push whose item came after the reader took them sees
    /// the run left at its second look and is refused: no push is said to be taken that a reader of the end missed.
    /// One refused so may still be in the run, as its item may have come before the reader's look.
    pub(crate) fn is_left(&self) -> bool {
        self.left.load(Ordering::Acquire)
    }

    /// The run is closed and all it was handed is in files.
    pub(crate) fn end_whole(&self) {
        self.whole.store(true, Ordering::Release);
    }

    /// Whether [Self::end_whole] was said.
    pub(crate) fn is_whole(&self) -> bool {
        self.whole.load(Ordering::Acquire)
    }

    /// A keep rule stops the run, if none did before: each later call that takes data is refused.
    pub(crate) fn stop(&self, why: Stopped) {
        self.stopped.get_or_init(|| why);
    }

    /// Why it takes no more data; None while it does.
    pub(crate) fn stopped(&self) -> Option<&Stopped> {
        self.stopped.get()
    }

    /// End the item waits on this run's tracks and its backfill runs', now and to come: `how` from each track's
    /// counts.
    pub(crate) fn end_waits(&self, how: impl Fn(ItemCounts) -> WaitsEnded + core::marker::Copy) {
        for t in self.tracks() {
            t.waits.end(how(t.counts()));
        }
        if let Some(b) = self.backfill() {
            b.end_waits(how);
        }
    }

    /// A new track of this run, raising its hub at each change, its open items final per `rules`.
    pub(crate) fn add_track(
        &self,
        def: TrackDefOwned,
        kind: EventsDef,
        id: TrackId,
        clock: Option<ClockKey>,
        rules: TrackRules,
    ) -> Arc<LiveTrack> {
        let sealed = ChunkList::new(self.verdicts.track(self.run, id));
        self.add_track_sealed(def, kind, id, clock, rules, sealed)
    }

    /// [Self::add_track] for a track that holds `sealed` already: a reopened run's chunks in its files.
    pub(crate) fn add_track_sealed(
        &self,
        def: TrackDefOwned,
        kind: EventsDef,
        id: TrackId,
        clock: Option<ClockKey>,
        rules: TrackRules,
        sealed: ChunkList,
    ) -> Arc<LiveTrack> {
        let gone = rules.gone.clone().unwrap_or_else(|| Arc::clone(&self.gone));
        let t = Arc::new(LiveTrack {
            stored: StoredValues::of(&def),
            def,
            id,
            clock,
            kind,
            rules,
            log_written: Arc::clone(&self.log_written),
            gone,
            memory: self.memory,
            place: crate::store::Session::place(),
            waits: TrackWaits::new(self.verdicts.marks()),
            state: Mutex::new(self.verdicts.marks().lock("live.track"), TrackState::new(sealed)),
            notify: Arc::clone(&self.notify),
        });
        self.tracks.held("no panic holds the track map").insert(id, Arc::clone(&t));
        self.notify.raise();
        t
    }

    /// Where its chunks' verdicts are kept.
    pub(crate) fn verdicts(&self) -> &Arc<VerdictTable> {
        &self.verdicts
    }

    /// What the block sums kept for its readers hold: chunks, bytes, the most bytes kept.
    pub fn group_sums(&self) -> crate::GroupSumsStats {
        self.verdicts.group_sums()
    }

    /// Chunks whose verdict cells its table holds ([VerdictTable::cells_held]).
    pub fn verdict_cells(&self) -> usize {
        self.verdicts.cells_held()
    }

    /// `b` takes this run's late items from now on; the store this run is written in journals its start.
    pub(crate) fn set_backfill(&self, b: Arc<Self>) -> Result<(), StoreError> {
        if let Some(a) = self.notify.attached() {
            a.registry.backfill_started(b.run, self.run)?;
            b.attach(a.clone());
        }
        let id = b.run;
        *self.backfill.held("no panic holds the backfill") = Some(b);
        self.notify.raise();
        if let Some(a) = self.notify.attached() {
            a.registry.run_ready(id);
        }
        Ok(())
    }

    /// Tell the store `to` of every change of this run and its backfill runs from now on.
    pub(crate) fn attach(&self, to: Attached) {
        let backfill = self.backfill.held("no panic holds the backfill").clone();
        if let Some(b) = backfill {
            b.attach(to.clone());
        }
        self.notify.set(to);
    }

    /// Each track's changes so far, without copying anything; one track's lock at a time.
    pub(crate) fn versions(&self, out: &mut Vec<(TrackId, u64)>) {
        let tracks: Vec<Arc<LiveTrack>> = self.tracks.held("no panic holds the track map").values().cloned().collect();
        out.extend(tracks.iter().map(|t| (t.id, t.version_now())));
        out.extend(self.series.held("no panic holds the series versions").iter().map(|(t, v)| (*t, *v)));
    }

    /// Series track `id` took frames or sealed them into the files: its version moves and subscribers are raised.
    pub(crate) fn series_changed(&self, id: TrackId) {
        *self.series.held("no panic holds the series versions").entry(id).or_default() += 1;
        self.notify.raise();
    }

    /// Series track `id`'s open frames are `frames`, from now on.
    pub(crate) fn add_series(&self, id: TrackId, frames: Arc<dyn AnyFrames>) {
        self.series_open.held("no panic holds the series' open frames").insert(id, frames);
    }

    /// The first and the last start of the items of events track `id` in no chunk yet, those being sealed too.
    pub(crate) fn open_starts(&self, id: TrackId) -> Option<(i64, i64)> {
        self.track(id)?.with_open(|o| Some((*o.starts.iter().min()?, *o.starts.iter().max()?)))
    }

    /// Whether track `id` has items in no chunk yet, or a bank ticks it is known over.
    pub(crate) fn has_open(&self, id: TrackId) -> bool {
        let bank = self.banks.held("no panic holds the banks' open changes").get(&id).map(Arc::clone);
        self.track(id).is_some_and(|t| t.with_open(|o| !o.starts.is_empty()))
            || self.series_open_of(id).is_some()
            || bank.is_some_and(|b| {
                let open = b.open();
                !open.is_empty() || open.known_to() > open.start()
            })
    }

    /// The open changes of bank `id` are `bank`'s, from now on.
    pub(crate) fn add_bank(&self, id: TrackId, bank: Arc<LiveBank>) {
        self.banks.held("no panic holds the banks' open changes").insert(id, bank);
    }

    /// Each bank's open changes now.
    pub(crate) fn banks_open(&self) -> BTreeMap<TrackId, Arc<OpenBank>> {
        let banks = self.banks.held("no panic holds the banks' open changes").clone();
        banks.into_iter().map(|(t, b)| (t, b.open())).collect()
    }

    /// The ticks the open changes of bank `id` are known over; None for no such bank and where no tick was passed.
    pub(crate) fn bank_ticks(&self, id: TrackId) -> Option<TickSpan> {
        let bank = self.banks.held("no panic holds the banks' open changes").get(&id).map(Arc::clone)?;
        let open = bank.open();
        TickSpan::new(eventfull_time::Tick(open.start()), eventfull_time::Tick(open.known_to())).filter(|span| !span.is_instant())
    }

    /// Each series track's open frames now, those holding none left out.
    pub fn series_snapshot(&self) -> BTreeMap<TrackId, OpenSeries> {
        let open: Vec<(TrackId, Arc<dyn AnyFrames>)> = self
            .series_open
            .held("no panic holds the series' open frames")
            .iter()
            .map(|(t, f)| (*t, Arc::clone(f)))
            .collect();
        open.into_iter().map(|(t, f)| (t, f.open_series())).filter(|(_, o)| !o.is_empty()).collect()
    }

    /// The open frames of series track `id` now; None when it holds none, or is no series this run writes. No other
    /// track's frames are taken.
    pub(crate) fn series_open_of(&self, id: TrackId) -> Option<OpenSeries> {
        let frames = self.series_open.held("no panic holds the series' open frames").get(&id).cloned()?;
        Some(frames.open_series()).filter(|o| !o.is_empty())
    }

    /// How many items of track `id` are final, samples of a series all of them; None when this run writes none of it.
    /// Once its writer went all are, as nothing comes any more that could move one.
    pub(crate) fn final_items(&self, id: TrackId) -> Option<u64> {
        if let Some(track) = self.track(id) {
            let left = self.is_left();
            return Some(if left { track.snapshot().len() } else { track.counts().stable });
        }
        let frames = self.series_open.held("no panic holds the series' open frames").get(&id).cloned();
        frames.map(|f| f.end())
    }

    /// How far track `id` was handed over: one past its last item, open ones too; of a bank the tick it is known to. None for a
    /// track this run does not write so.
    pub(crate) fn handed_to(&self, id: TrackId) -> Option<i64> {
        if let Some(track) = self.track(id) {
            let s = track.lock();
            return Some((s.sealed.items() + s.open.starts.len() as u64).cast_signed());
        }
        let banks = self.banks.held("no panic holds the banks' open changes");
        if let Some(bank) = banks.get(&id) {
            return Some(bank.open().known_to());
        }
        drop(banks);
        let frames = self.series_open.held("no panic holds the series' open frames").get(&id).cloned();
        frames.map(|f| f.end().cast_signed())
    }

    /// How far track `id`, counted as [Self::handed_to], is in files.
    pub(crate) fn in_files_to(&self, id: TrackId) -> Option<i64> {
        if let Some(track) = self.track(id) {
            return Some(track.counts().durable.cast_signed());
        }
        let banks = self.banks.held("no panic holds the banks' open changes");
        if let Some(bank) = banks.get(&id) {
            return Some(bank.open().start());
        }
        drop(banks);
        let open = self.series_open_of(id);
        open.map_or_else(|| self.handed_to(id), |o| Some(o.first_item.cast_signed()))
    }

    /// Events track `id` of this run, None when it has none.
    pub(crate) fn track(&self, id: TrackId) -> Option<Arc<LiveTrack>> {
        self.tracks.held("no panic holds the track map").get(&id).cloned()
    }

    /// Track `id` as it is now, None when the run has no such events track: its lock alone is taken.
    pub(crate) fn track_snapshot(&self, id: TrackId) -> Option<TrackSnapshot> {
        let t = self.tracks.held("no panic holds the track map").get(&id).cloned();
        t.map(|t| t.snapshot())
    }

    /// The run late items of this one go to, once there is one.
    pub(crate) fn backfill(&self) -> Option<Arc<Self>> {
        self.backfill.held("no panic holds the backfill").clone()
    }

    /// The tracks, in order of id.
    pub(crate) fn tracks(&self) -> Vec<Arc<LiveTrack>> {
        self.tracks.held("no panic holds the track map").values().cloned().collect()
    }

    /// Every track as it is now. Tracks whose writer doesn't hold them are taken first, without waiting; then each
    /// busy one, waiting only for its writer's short open-chunk lock. One track's lock at a time.
    pub fn snapshot(&self) -> RunSnapshot {
        let (mut snap, busy) = self.snapshot_ready();
        for t in busy {
            snap.tracks.insert(t.id, t.snapshot());
        }
        snap
    }

    /// Every track whose writer doesn't hold it now, without waiting, and the busy ones: a reader takes these later
    /// ([LiveTrack::snapshot], [LiveTrack::try_snapshot]) or draws them from its last snapshot. The backfill run's
    /// tracks are all taken, waiting where busy.
    ///
    /// # Panics
    ///
    /// When another thread panicked while holding the backfill list (a poisoned lock).
    pub fn snapshot_ready(&self) -> (RunSnapshot, Vec<Arc<LiveTrack>>) {
        let backfill = self.backfill.held("no panic holds the backfill").clone();
        let mut tracks = BTreeMap::new();
        let mut busy = Vec::new();
        for t in self.tracks() {
            match t.try_snapshot() {
                Some(s) => {
                    tracks.insert(t.id, s);
                }
                None => busy.push(t),
            }
        }
        let snap = RunSnapshot {
            run: self.run,
            tracks,
            series: self.series_snapshot(),
            backfill: backfill.map(|b| Box::new(b.snapshot())),
            kept_back: self.is_kept_back(),
        };
        (snap, busy)
    }
}

/// Chunks read from their pieces, each checked once and kept parsed, the least recently used dropped past a byte
/// budget; shared by readers.
///
/// Apart from the chunks it keeps their times: an events chunk's head and time columns without its payloads, read
/// from a prefix of its block or taken from its body, under a budget of their own
/// ([Self::times_budget_bytes]). A read of item times takes them and no body, so chunks of large payloads, which
/// their budget holds few of, are not read again for their times (CORE-149).
#[derive(Debug)]
pub struct ChunkCache {
    budget_bytes: AtomicUsize,
    times_budget_bytes: AtomicUsize,
    files: Arc<OpenFiles>,
    inner: Mutex<CacheInner>,
    /// Blocks checked
    checks: AtomicU64,
    /// Chunks kept or let go: what a view compares to learn that what the cache holds changed
    changes: AtomicU64,
    /// Bounds of the relation columns read, by chunk and relation: kept past the chunks, for the chunks whose
    /// bounds the writer's seal didn't give (a follower's)
    relation_bounds: Mutex<BoundsKept<(ChunkKey, u16)>>,
    /// Its bytes and hits as gauges of a trace; none for a store whose marks are off
    _gauges: Option<[Pulled; 2]>,
}

/// A chunk's place, as the cache keys it: its run, its chain's number (0 for the events chain, the track id for a
/// series chain), which bytes a reader read (0 for the pieces as a live run's writer makes them, else the number of
/// the run root's verdict table with the generation of its files, or of a run in memory's own table), its piece's seq
/// and where its block starts in the piece.
pub(crate) type ChunkKey = (RunId, u64, u64, u64, u64);

/// The chunks a [ChunkCache] holds and their times kept apart, the least recently used dropped first; a hit
/// allocates nothing.
#[derive(Debug)]
struct CacheInner {
    /// Chunks and times asked for and held, so far
    hits: u64,
    kept: Kept<ChunkKey, ParsedChunk, Holder>,
    times: Kept<ChunkKey, ChunkTimes, Holder>,
    /// By run and chain, the drops between others ([GonePieces::changes]) whose chunks were let go of
    between_seen: BTreeMap<(RunId, u64), u64>,
}

/// The run and the track a chunk kept is of: what a [ChunkCache] counts its bytes by.
type Holder = (RunId, TrackId);

impl CacheInner {
    fn new(budget_bytes: usize, times_budget_bytes: usize) -> Self {
        Self {
            hits: 0,
            kept: Kept::new(budget_bytes),
            times: Kept::new(times_budget_bytes),
            between_seen: BTreeMap::new(),
        }
    }

    /// Let go of the chunks of the pieces `seqs` of chain `chain` of run `run`, files `generation`: those
    /// its run in memory dropped. O(log + those dropped); true when a chunk went, its times apart or not.
    fn drop_pieces(&mut self, (run, chain): (RunId, u64), generation: u64, seqs: &Range<u64>) -> bool {
        let range = (run, chain, generation, seqs.start, 0)..(run, chain, generation, seqs.end, 0);
        self.times.remove_range(range.clone());
        self.kept.remove_range(range)
    }

    /// Chunk `key` when cached, now used last.
    fn hit(&mut self, key: &ChunkKey) -> Option<Arc<ParsedChunk>> {
        self.kept.get(key)
    }

    /// Let go of chunk `key` and its times apart.
    fn remove(&mut self, key: &ChunkKey) {
        self.kept.remove(key);
        self.times.remove(key);
    }

    /// Keep `chunk` of track `track` as chunk `key`, unless another reader did first (its chunk is returned then),
    /// and drop the least recently used past the budget, all but this one.
    fn insert(&mut self, key: ChunkKey, chunk: Arc<ParsedChunk>, track: TrackId) -> Arc<ParsedChunk> {
        if let Some(c) = self.hit(&key) {
            return c;
        }
        self.kept.put(key, Arc::clone(&chunk), (chunk.held_bytes(), (key.0, track)));
        chunk
    }
}

impl ChunkCache {
    /// A cache of at most `budget_bytes` of chunk bytes, its pieces opened through `files`.
    pub fn new(budget_bytes: usize, files: Arc<OpenFiles>) -> Arc<Self> {
        let marks = files.marks();
        Arc::new_cyclic(|this| Self {
            budget_bytes: AtomicUsize::new(budget_bytes),
            times_budget_bytes: AtomicUsize::new(CHUNK_TIMES_BYTES_DEFAULT),
            files,
            inner: Mutex::new(marks.lock("chunk_cache"), CacheInner::new(budget_bytes, CHUNK_TIMES_BYTES_DEFAULT)),
            checks: AtomicU64::new(0),
            changes: AtomicU64::new(0),
            relation_bounds: Mutex::new(marks.lock("chunk_cache.relations"), Default::default()),
            _gauges: marks.is_on().then(|| Self::gauges(this)),
        })
    }

    /// The bytes the cache `this` holds and its hits so far, read at each drain of the marks.
    fn gauges(this: &Weak<Self>) -> [Pulled; 2] {
        let pull = |name, value: fn(&CacheInner) -> u64| {
            let this = Weak::clone(this);
            logweaver_marks::pull(name, move || {
                let read = this.upgrade().map_or(0, |c| value(&c.lock()));
                i64::try_from(read).unwrap_or(i64::MAX)
            })
        };
        [
            pull("store.cache.bytes", |c| c.kept.bytes() as u64),
            pull("store.cache.hits", |c| c.hits),
        ]
    }

    /// The bounds of relation `relation` in chunk `c` a read learnt; None when not known.
    pub(crate) fn relation_bounds(&self, c: &ChunkLoc, relation: u16) -> Option<(u64, u64)> {
        self.relation_bounds.held("no panic holds the bounds kept").get(&(Self::key(c), relation))
    }

    /// Keep `bounds` of relation `relation` in chunk `c` for the reads after this one.
    pub(crate) fn learn_relation_bounds(&self, c: &ChunkLoc, relation: u16, bounds: (u64, u64)) {
        self.relation_bounds.held("no panic holds the bounds kept").put((Self::key(c), relation), bounds);
    }

    /// The cache every reader of the process keeps its chunks in when no store gives it one.
    ///
    /// Such readers are [RunReader::open](crate::RunReader::open) and a run kept in memory read through
    /// [MemoryChain](crate::MemoryChain). Its budget is [CHUNK_CACHE_BYTES_DEFAULT] until an app
    /// sets another budget ([Self::set_budget]). Its budget bounds those readers together, however many lanes, runs
    /// or chains they read.
    pub fn process() -> Arc<Self> {
        static PROCESS: LazyLock<Arc<ChunkCache>> =
            LazyLock::new(|| ChunkCache::new(CHUNK_CACHE_BYTES_DEFAULT, crate::sources::default_open_files()));
        Arc::clone(&PROCESS)
    }

    /// The most bytes of chunks it keeps.
    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes.load(Ordering::Relaxed)
    }

    /// Keep at most `bytes` of chunks from now on, the least recently used let go at once past it. Only the cache's
    /// copies go: a run's own data, in its files or in memory, is never touched by the cache.
    pub fn set_budget(&self, bytes: usize) {
        self.budget_bytes.store(bytes, Ordering::Relaxed);
        let mut inner = self.lock();
        if inner.kept.set_max_bytes(bytes) {
            self.changed(inner);
        }
    }

    /// Bytes held now: the chunks', their times apart not counted ([Self::times_bytes]).
    pub fn bytes(&self) -> usize {
        self.lock().kept.bytes()
    }

    /// The most bytes of chunks' times it keeps apart from the chunks.
    pub fn times_budget_bytes(&self) -> usize {
        self.times_budget_bytes.load(Ordering::Relaxed)
    }

    /// Keep at most `bytes` of chunks' times apart from now on, the least recently used let go at once past it.
    pub fn set_times_budget(&self, bytes: usize) {
        self.times_budget_bytes.store(bytes, Ordering::Relaxed);
        self.lock().times.set_max_bytes(bytes);
    }

    /// Bytes of the chunks' times it keeps apart now.
    pub fn times_bytes(&self) -> usize {
        self.lock().times.bytes()
    }

    /// Bytes it holds now of track `track` of run `run`: its chunks and their times apart. O(log tracks held).
    pub fn track_bytes(&self, run: RunId, track: TrackId) -> u64 {
        let inner = self.lock();
        let of = (run, track)..=(run, track);
        (inner.kept.group_bytes(of.clone()) + inner.times.group_bytes(of)) as u64
    }

    fn lock(&self) -> MutexGuard<'_, CacheInner> {
        self.inner.held("a reader that panicked holding the cache leaves it in no state to trust")
    }

    /// Blocks the cache checked: one per copy of a chunk it read and kept, whatever the reads of it since.
    pub fn checks(&self) -> u64 {
        self.checks.load(Ordering::Relaxed)
    }

    /// Changes to what the cache holds so far: a chunk kept, let go or dropped past the budget moves it.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    /// Call `f` with each chunk the cache holds from `from` to `to`, both chunks of one run and chain, in order of
    /// place: O(log + those held). `f` runs with the cache unlocked, so it may look in the cache itself.
    pub(crate) fn held_between(&self, from: &ChunkLoc, to: &ChunkLoc, mut f: impl FnMut(u64, u64)) {
        let held: Vec<(u64, u64)> = {
            let inner = self.lock();
            inner
                .kept
                .keys_in(Self::key(from)..=Self::key(to))
                .map(|(_, _, _, seq, offset)| (seq, offset))
                .collect()
        };
        for (seq, offset) in held {
            f(seq, offset);
        }
    }

    /// Chunk `c` of events track `track`, checked ([read_checked]) against its entry, its verdict in `cell`; its
    /// damage when it doesn't read.
    pub(crate) fn checked(
        &self,
        track: TrackId,
        c: &ChunkLoc,
        cell: &dyn VerdictCell,
    ) -> Result<Result<Arc<ParsedChunk>, Damage>, StoreError> {
        let read = read_checked(track, (&c.entry(), None), false, cell, &|copy| self.copy((track, c), copy, Keep::Yes))?;
        if read.is_err() {
            self.forget(&Self::key(c));
        }
        Ok(read.map(|g| g.chunk))
    }

    /// A copy of chunk `c` of track `track`, its block's CRCs checked and parsed: the one kept unless `copy` asks for
    /// a fresh one, else read from its piece, and kept when `keep` says so. [Fetched::Bad] for bytes that are no block.
    pub(crate) fn copy(&self, (track, c): (TrackId, &ChunkLoc), copy: Copy, keep: Keep) -> Result<Fetched, StoreError> {
        let key = Self::key(c);
        self.drop_dropped(c);
        match copy {
            Copy::Any => {
                if let Some(chunk) = self.parsed(&key) {
                    return Ok(Fetched::Parsed(chunk));
                }
            }
            Copy::Fresh => self.forget(&key),
            Copy::Backing => {}
            // a run being written holds each chunk once
            Copy::Other | Copy::OtherToo => return Ok(Fetched::Bad),
        }
        let Some(bytes) = self.fetch(c)? else { return Ok(Fetched::Bad) };
        self.checks.fetch_add(1, Ordering::Relaxed);
        Ok(match (ParsedChunk::parse(Arc::from(bytes), (false, self.marks())), keep) {
            (Some(parsed), Keep::Yes) => Fetched::Parsed(self.keep_parsed((track, key), Arc::new(parsed))),
            (Some(parsed), Keep::No) => Fetched::Parsed(Arc::new(parsed)),
            (None, _) => Fetched::Bad,
        })
    }

    /// Let go of the chunks and relation bounds of the pieces that went from the chain of chunk `c`.
    fn drop_dropped(&self, c: &ChunkLoc) {
        let Some(gone) = c.piece.home.gone_pieces() else { return };
        let (chain, changes) = ((c.piece.run, c.piece.chain), gone.changes());
        self.drop_before(chain, 0, gone.first());
        if changes > 0 && self.lock().between_seen.insert(chain, changes) != Some(changes) {
            for seqs in gone.between() {
                self.drop_pieces(chain, 0, seqs);
            }
        }
    }

    /// Let go of the chunks and relation bounds of the pieces before seq `first` of chain `chain` of run `run`, files
    /// `files` (the third part of a [ChunkKey]): those its run in memory dropped. Only the cache's copies go; the run's own data is
    /// never touched.
    pub(crate) fn drop_before(&self, chain: (RunId, u64), generation: u64, first: u64) {
        self.drop_pieces(chain, generation, 0..first);
    }

    /// [Self::drop_before] for the pieces `seqs`.
    pub(crate) fn drop_pieces(&self, (run, chain): (RunId, u64), generation: u64, seqs: Range<u64>) {
        let mut inner = self.lock();
        if inner.drop_pieces((run, chain), generation, &seqs) {
            self.changed(inner);
        } else {
            drop(inner);
        }
        self.relation_bounds
            .held("no panic holds the bounds kept")
            .remove_range(((run, chain, generation, seqs.start, 0), 0)..((run, chain, generation, seqs.end, 0), 0));
    }

    /// Let go of every chunk and relation bound of run `run`: what a follower does when the file it read them from
    /// is replaced. Only the cache's copies go.
    pub(crate) fn forget_run(&self, run: RunId) {
        // no chunk starts at the last byte a piece could have: the end is past every chunk of the run
        let (from, to) = ((run, 0, 0, 0, 0), (run, u64::MAX, u64::MAX, u64::MAX, u64::MAX));
        let mut inner = self.lock();
        inner.between_seen.retain(|(r, _), _| *r != run);
        inner.times.remove_range(from..to);
        if inner.kept.remove_range(from..to) {
            self.changed(inner);
        } else {
            drop(inner);
        }
        self.relation_bounds.held("no panic holds the bounds kept").remove_range((from, 0)..(to, 0));
    }

    /// Chunk `key` parsed, when the cache holds it: now used last.
    pub(crate) fn parsed(&self, key: &ChunkKey) -> Option<Arc<ParsedChunk>> {
        let held = {
            let mut inner = self.lock();
            let held = inner.hit(key);
            inner.hits += u64::from(held.is_some());
            held
        };
        match held {
            Some(_) => self.hit(),
            None => self.missed(),
        }
        held
    }

    /// A chunk or its times were held.
    fn hit(&self) {
        self.marks().note(|| event!(Level::Trace, "store.cache.hit"));
    }

    /// A chunk or its times were not held, and are read.
    pub(crate) fn missed(&self) {
        self.marks().note(|| event!(Level::Debug, "store.cache.miss"));
    }

    /// The chunks held are others now; `inner` is let go.
    fn changed(&self, inner: MutexGuard<'_, CacheInner>) {
        let bytes = inner.kept.bytes();
        self.changes.fetch_add(1, Ordering::Release);
        drop(inner);
        self.marks().note(|| event!(Level::Debug, "store.residency", bytes: u64));
    }

    /// Whether the store the cache is of marks its operations.
    fn marks(&self) -> Marks {
        self.inner.marks()
    }

    /// Chunk `key` when cached, its use not counted: what a look at what is held takes, allocating nothing.
    pub(crate) fn peek(&self, key: &ChunkKey) -> Option<Arc<ParsedChunk>> {
        self.lock().kept.peek(key).cloned()
    }

    /// Keep `chunk` of track `track`, checked, as chunk `key`, unless another reader did first: the chunk kept is
    /// returned.
    pub(crate) fn keep_parsed(&self, (track, key): (TrackId, ChunkKey), chunk: Arc<ParsedChunk>) -> Arc<ParsedChunk> {
        let mut inner = self.lock();
        let kept = inner.insert(key, chunk, track);
        self.changed(inner);
        kept
    }

    /// Chunk `key`'s times kept apart, when the cache holds them: now used last.
    pub(crate) fn times(&self, key: &ChunkKey) -> Option<Arc<ChunkTimes>> {
        let held = {
            let mut inner = self.lock();
            let held = inner.times.get(key);
            inner.hits += u64::from(held.is_some());
            held
        };
        if held.is_some() {
            self.hit();
        }
        held
    }

    /// Whether it holds chunk `key`'s times, apart or in its body: no use of them.
    pub(crate) fn holds_times(&self, key: &ChunkKey) -> bool {
        let inner = self.lock();
        inner.times.peek(key).is_some() || inner.kept.peek(key).is_some()
    }

    /// Keep `times`, read from chunk `key`'s checked block or a checked prefix of it, as its times apart: track
    /// `track`'s.
    pub(crate) fn keep_times(&self, (track, key): (TrackId, ChunkKey), times: Arc<ChunkTimes>) {
        let bytes = times.held_bytes();
        self.lock().times.put(key, times, (bytes, (key.0, track)));
    }

    /// The first `n` bytes of chunk `c`'s block into `buf`, the bytes it holds already kept: what a read of its
    /// times fetches ([ChunkTimes::from_prefix](crate::read::ChunkTimes)).
    pub(crate) fn read_prefix(&self, c: &ChunkLoc, n: usize, buf: &mut Vec<u8>) -> Result<(), StoreError> {
        let have = buf.len().min(n);
        buf.resize(n, 0);
        let rest = buf.get_mut(have..).expect("resized to n");
        c.piece.read_at(&self.files, c.offset + have as u64, rest)
    }

    /// Let go of chunk `key`'s copy and its times apart.
    pub(crate) fn forget(&self, key: &ChunkKey) {
        let mut inner = self.lock();
        inner.remove(key);
        self.changed(inner);
    }

    /// Chunk `c`'s key.
    pub(crate) fn key(c: &ChunkLoc) -> ChunkKey {
        (c.piece.run, c.piece.chain, 0, c.piece.seq, c.offset)
    }

    /// The bytes of chunk `c`'s block, read from its piece: where the cache's chunk bytes are fetched. None for one
    /// longer than a block can be.
    fn fetch(&self, c: &ChunkLoc) -> Result<Option<Vec<u8>>, StoreError> {
        let len = c.len as usize;
        if len > MAX_BLOCK_LEN {
            return Ok(None);
        }
        let mut buf = vec![0u8; len];
        c.piece.read_at(&self.files, c.offset, &mut buf)?;
        Ok(Some(buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bare(len: usize) -> Arc<ParsedChunk> {
        Arc::new(ParsedChunk::bare(Arc::from(vec![0u8; len])))
    }

    fn piece() -> Arc<PieceLoc> {
        Arc::new(PieceLoc {
            run: RunId { record: [1; 16], nonce: 0 },
            chain: 0,
            home: PieceHome::File(PathBuf::from("/nonexistent")),
            seq: 0,
        })
    }

    fn chunk(at: u64, first_tick: i64, latest_end: i64) -> ChunkLoc {
        ChunkLoc {
            piece: piece(),
            offset: at,
            unit: UnitHash::NONE,
            len: 64,
            first_item: at,
            count: 1,
            first_tick,
            last_tick: first_tick,
            latest_end,
            range: None,
            relation_break: false,
            values: None,
        }
    }

    /// A run of one instants track, number 1.
    fn one_track() -> (Arc<LiveRun>, Arc<LiveTrack>) {
        let def = TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(1, &[ww_tape::Segment::Name("t")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: Vec::new(),
            items: ww_tape::ItemsOwned::WireWeaver {
                api: ww_version::FullVersionOwned::new("t".into(), ww_version::VersionOwned::new(1, 0, 0)),
                bundle: Vec::new(),
                path: Vec::new(),
                keys: Vec::new(),
                item: None,
                wire: Some(ww_tape::WireVersion::new(1, 0)),
            },
            label: "t".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        };
        let run = LiveRun::new(RunId { record: [1; 16], nonce: 0 }, VerdictTable::new(), false, Shows::AsWritten);
        let t = run.add_track(
            def,
            EventsDef::INSTANTS,
            TrackId(1),
            None,
            TrackRules { window: 0, ordered: false, puts: false, logs: true, gone: None },
        );
        (run, t)
    }

    fn copied(t: &LiveTrack) -> u64 {
        t.lock().copied
    }

    /// A snapshot after a push copies the items that changed since the reader's last snapshot, not the open chunk,
    /// once the reader let go of that snapshot (CORE-79).
    #[test]
    fn a_snapshot_copies_only_what_changed_since_a_copy_no_reader_holds() {
        let (_run, t) = one_track();
        let push = |from: i64, to: i64| {
            for s in from..to {
                t.insert((s, s, 0, &s.to_le_bytes()), &[], None).expect("insert");
            }
        };
        push(0, 1000);
        drop(t.snapshot());
        assert_eq!(copied(&t), 1000, "the first copy is whole");
        push(1000, 1010);
        drop(t.snapshot());
        assert_eq!(copied(&t), 1010, "10 pushed");
        push(1010, 1020);
        let held = t.snapshot();
        assert_eq!(copied(&t), 1020, "10 pushed");
        push(1020, 1030);
        let held2 = t.snapshot();
        assert_eq!(copied(&t), 2050, "the copy is held: a new whole copy");
        drop((held, held2));
        // an item placed early in the open chunk: copied from there on
        t.insert((500, 500, 0, b"early"), &[], None).expect("insert");
        let snap = t.snapshot();
        assert_eq!(copied(&t), 2050 + 530, "from its place, 501, on");
        assert_eq!(*snap.open, t.with_open(OpenChunk::clone));
        // a seal drops the copies: the next snapshot copies the 431 items left and the one pushed
        drop(snap);
        let n = 600;
        drop(t.take_front(n));
        t.sealed(n, Vec::new(), None);
        assert!(t.lock().copies.iter().all(Option::is_none), "no copy kept past a seal");
        push(1030, 1031);
        let snap = t.snapshot();
        assert_eq!(copied(&t), 2050 + 530 + 432);
        assert_eq!(*snap.open, t.with_open(OpenChunk::clone));
    }

    proptest::proptest! {
        /// Snapshots equal the open chunk as it was when taken, whatever came between: pushes anywhere, seals,
        /// snapshots held or let go.
        #[test]
        fn snapshots_copy_the_open_chunk_as_it_is(ops in proptest::collection::vec((0u8..4, 0i64..64, 0usize..8), 1..200)) {
            let (_run, t) = one_track();
            let mut held = Vec::new();
            let mut floor = 0i64;
            for (op, x, n) in ops {
                match op {
                    0 | 1 => {
                        let start = floor + x;
                        t.insert((start, start, n as u32, &vec![x as u8; n]), &[], None).expect("insert");
                    }
                    2 => {
                        let n = n.min(t.with_open(OpenChunk::len));
                        let front = t.take_front(n);
                        if let Some(last) = front.starts.last() {
                            floor = floor.max(*last);
                        }
                        t.sealed(n, Vec::new(), None);
                    }
                    _ => {
                        let snap = t.snapshot();
                        proptest::prop_assert_eq!(&*snap.open, &t.with_open(OpenChunk::clone));
                        if n % 2 == 0 {
                            held.push(snap);
                        }
                        if n % 3 == 0 {
                            held.clear();
                        }
                    }
                }
            }
            for snap in &held {
                proptest::prop_assert!(snap.open.len() == snap.open.lengths.len());
            }
        }
    }

    /// Definition of a stream events track numbered 1.
    fn stream_def() -> TrackDefOwned {
        TrackDefOwned {
            number: ww_tape::TrackNum::new(1),
            key: ww_tape::track_key(1, &[ww_tape::Segment::Name("t")]),
            clock: ww_tape::ClockNum::new(1),
            dimensions: Vec::new(),
            items: ww_tape::ItemsOwned::WireWeaver {
                api: ww_version::FullVersionOwned::new("t".into(), ww_version::VersionOwned::new(1, 0, 0)),
                bundle: Vec::new(),
                path: Vec::new(),
                keys: Vec::new(),
                item: None,
                wire: Some(ww_tape::WireVersion::new(1, 0)),
            },
            label: "t".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        }
    }

    #[test]
    fn a_track_logged_while_it_seals_logs_only_the_items_left_open() {
        use shrink_wrap::prelude::*;
        let def = stream_def();
        let run = LiveRun::new(RunId { record: [1; 16], nonce: 0 }, VerdictTable::new(), false, Shows::AsWritten);
        let t = run.add_track(
            def,
            EventsDef::INSTANTS,
            TrackId(1),
            None,
            TrackRules { window: 0, ordered: false, puts: false, logs: true, gone: None },
        );
        let log = Mutex::new(Marks::On.lock("log"), LogWriter::default());
        let at = |ms| LogAt {
            log: &log,
            now: Duration::from_millis(ms),
            latency: Duration::from_millis(50),
            live: &run,
        };
        for s in [10, 20, 30] {
            t.insert((s, s, 0, &[]), &[], Some(&at(0))).expect("insert");
        }
        // two items taken out to be sealed; the track turns slow before they leave the open chunk
        let batch = t.take_front(2);
        assert_eq!(batch.starts, [10, 20]);
        t.check_slow(&at(100)).expect("slow");
        t.sealed(2, Vec::new(), Some(Duration::from_millis(100)));
        let records = log.held("log").records();
        assert_eq!(records.len(), 2, "the mark and the one item left open: {records:?}");
        let (track, mark) = records.first().expect("a mark");
        assert_eq!(*track, crate::livelog::LIVE_LOG_TRACK);
        let mark = LiveLogMark::from_ww_bytes(mark).expect("a mark");
        assert_eq!((mark.on, mark.first_ordinal), (true, 2), "the items being sealed count as sealed");
    }

    /// A track whose log is switched off before a seal: a reader's durable count never falls between the switch and
    /// the seal, and the switch waits while durable items lie past the items sealed.
    #[test]
    fn durable_items_never_fall_when_the_log_is_switched_off_for_a_seal() {
        let run = LiveRun::new(RunId { record: [1; 16], nonce: 0 }, VerdictTable::new(), false, Shows::AsWritten);
        let t = run.add_track(
            stream_def(),
            EventsDef::INSTANTS,
            TrackId(1),
            None,
            TrackRules { window: 0, ordered: true, puts: false, logs: true, gone: None },
        );
        let log = Mutex::new(Marks::On.lock("log"), LogWriter::default());
        let at = |ms| LogAt {
            log: &log,
            now: Duration::from_millis(ms),
            latency: Duration::from_millis(50),
            live: &run,
        };
        t.log_from_start(&at(0)).expect("log on");
        for s in [10, 20, 30, 40, 50] {
            t.insert((s, s, 0, &[]), &[], Some(&at(0))).expect("insert");
        }
        // the log is written: every item is durable
        let pushed = log.held("log").pushed();
        run.log_written_to(pushed);
        assert_eq!(t.snapshot().durable_items(), 5);
        // a seal of 3 would leave durable items 4 and 5 out of the log: the log stays on
        t.check_fast(&at(10), 3).expect("fast");
        assert!(t.lock().logged, "still logged");
        assert_eq!(t.snapshot().durable_items(), 5);
        // a seal of all 5: switched off, and every step between keeps the count
        t.check_fast(&at(10), 5).expect("fast");
        assert!(!t.lock().logged, "switched off");
        assert_eq!(t.snapshot().durable_items(), 5, "after the switch");
        t.insert((60, 60, 0, &[]), &[], Some(&at(10))).expect("insert");
        assert_eq!(t.snapshot().durable_items(), 5, "an item after the switch is not logged");
        let batch = t.take_front(5);
        assert_eq!(batch.len(), 5);
        assert_eq!(t.snapshot().durable_items(), 5, "while sealed");
        let loc = ChunkLoc { count: 5, ..chunk(0, 10, 50) };
        t.sealed(5, vec![(loc, Vec::new(), None)], Some(Duration::from_millis(10)));
        let snap = t.snapshot();
        assert_eq!((snap.sealed_items(), snap.durable_items(), snap.stable_items()), (5, 5, 6));
    }

    #[test]
    fn a_chunk_two_readers_read_is_held_and_counted_once() {
        let mut c = CacheInner::new(100, 100);
        let key = (piece().run, 0, 0, 0, 0);
        let first = c.insert(key, bare(10), TrackId(1));
        let second = c.insert(key, bare(10), TrackId(1));
        assert!(Arc::ptr_eq(&second, &first), "the first reader's chunk is kept");
        assert_eq!(c.kept.bytes(), 10);
        assert_eq!(c.kept.keys_in(..).count(), 1);
    }

    #[test]
    fn the_least_recently_used_chunk_goes_first() {
        let mut c = CacheInner::new(20, 20);
        let key = |n| (piece().run, 0, 0, 0, n);
        c.insert(key(1), bare(10), TrackId(1));
        c.insert(key(2), bare(10), TrackId(1));
        assert!(c.hit(&key(1)).is_some());
        c.insert(key(3), bare(10), TrackId(1));
        assert!(c.hit(&key(2)).is_none(), "2 was used least recently");
        assert!(c.hit(&key(1)).is_some());
        assert!(c.hit(&key(3)).is_some());
        assert_eq!(c.kept.bytes(), 20);
    }

    #[test]
    fn a_chunk_longer_than_a_block_is_not_read() {
        let cache = ChunkCache::new(1 << 20, OpenFiles::new(core::num::NonZeroUsize::MIN));
        let mut c = chunk(0, 0, 0);
        c.len = u32::MAX;
        assert!(
            matches!(cache.copy((TrackId(1), &c), Copy::Any, Keep::Yes), Ok(Fetched::Bad)),
            "nothing is allocated or opened for it"
        );
    }

    /// Chunk `at`, one item, in piece `seq`.
    fn chunk_in(seq: u64, at: u64) -> ChunkLoc {
        let tick = at.cast_signed() * 10;
        let mut c = chunk(at, tick, tick);
        c.piece = Arc::new(PieceLoc { seq, ..(*c.piece).clone() });
        c
    }

    /// Drops that leave the first segment short, then pushes and drops again: every chunk held is found at its place,
    /// the count of items never falls, and the items dropped are named.
    #[test]
    fn a_list_cut_short_at_the_front_finds_its_chunks() {
        let mut list = ChunkList::new(VerdictTable::new().track(RunId { record: [1; 16], nonce: 0 }, TrackId(1)));
        let push = |list: &mut ChunkList, from: u64, n: u64| {
            for at in from..from + n {
                list.push(chunk_in(at / 100, at), None);
            }
            from + n
        };
        let mut next = push(&mut list, 0, 2500);
        for (first_piece, more) in [(3, 0), (5, 1000), (25, 10), (25, 0), (40, 2000), (60, 0)] {
            list.drop_before(first_piece);
            let first = (first_piece * 100).min(next);
            next = push(&mut list, next, more);
            assert_eq!(list.items(), next, "dropped before piece {first_piece}");
            assert_eq!(list.dropped_end(), first);
            assert_eq!(list.len() as u64, next - first);
            for (i, item) in (first..next).enumerate() {
                let c = list.get(i).expect("held");
                assert_eq!(c.first_item, item, "chunk {i} after dropping before piece {first_piece}");
                assert_eq!(list.position(c.piece.seq, c.offset), Some(i));
            }
            assert!(list.get((next - first) as usize).is_none());
        }
        let mut gone = ChunkList::new(VerdictTable::new().track(RunId { record: [1; 16], nonce: 0 }, TrackId(1)));
        gone.pass_dropped(&chunk_in(0, 0));
        assert_eq!(
            (gone.items(), gone.dropped_end(), gone.len()),
            (1, 1, 0),
            "a chunk sealed into a dropped piece is counted, not listed"
        );
    }

    #[test]
    fn the_chunks_reaching_a_tick_are_found_by_search() {
        let mut list = ChunkList::new(VerdictTable::new().track(RunId { record: [1; 16], nonce: 0 }, TrackId(1)));
        let mut chunks = Vec::new();
        for i in 0..3000i64 {
            // most chunks end soon after they start, some reach far
            let end = if i % 97 == 0 { i * 10 + 5000 } else { i * 10 + 3 };
            let c = chunk(i as u64, i * 10, end);
            list.push(c.clone(), None);
            chunks.push(c);
        }
        for tick in (-10..31_000).step_by(7) {
            let mut reach = i64::MIN;
            let first = chunks.iter().position(|c| {
                reach = reach.max(c.latest_end).max(c.last_tick);
                reach >= tick
            });
            let want: Vec<u64> = first.map_or(Vec::new(), |f| chunks.get(f..).unwrap_or_default().iter().map(|c| c.offset).collect());
            let got: Vec<u64> = list.reaching(tick).map(|c| c.offset).collect();
            assert_eq!(got, want, "tick {tick}");
        }
    }
}
