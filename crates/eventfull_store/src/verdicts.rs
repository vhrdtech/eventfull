//! What checks found of each chunk's stored bytes: one table per run root per process, kept for the process's life
//! and shared by every store of the root, every reader by the index opened on one of its runs (a store's, or
//! [RunReader::open](crate::RunReader::open) and [RunFollower::new](crate::RunFollower::new) alone), every snapshot
//! and opened run, across a live run's hand-over to its files. A root is known by its folder's device and inode, so a
//! symlink or a bind mount to it shares its table. A salvaging reader and a reader of pieces given as bytes keep a
//! table of their own.
//!
//! A verdict belongs to the stored bytes of one backing of a chunk ([Backing]): its piece file, or a piece in memory
//! that is the only copy. It is keyed by run, track, the chunk's first item and the backing; a mirror of the bytes
//! would be another backing with verdicts of its own. A copy of the bytes a cache holds has none: a cached copy that
//! fails its check is dropped and the backing read once more, and only the backing's own bytes are found bad. A read
//! that could not be made (a file that won't open, an I/O error) says nothing of the bytes.
//!
//! Verdicts only move forward, each by one atomic step: unverified, intact, failed, salvaged, damaged. Only a
//! salvaging read tells salvaged from damaged; a read that doesn't salvage finds a bad block failed. A damaged
//! verdict is final for the life of the table, whatever a later read of the same bytes finds. Damaged bytes stay in
//! the file as they are: the store never repairs, rewrites, truncates or drops a damaged chunk; it reports it and
//! reads around it. What a read answers of a chunk follows from its verdict and the read's mode alone
//! ([Verdict::answer]), so the order of reads never changes an answer. An overview counts unread every chunk still
//! unverified, a chunk this process wrote too: the writer knew its items, not the bytes its backing holds.
//!
//! A strict check reads only the chunks still unverified. A verify is a check now: it reads again every chunk of its
//! range whose verdict doesn't answer damage already, an intact one too, from the backing whatever a cache keeps, so
//! bytes that went bad after a good read move their verdict forward to failed, and every read answers damage from
//! then on.
//!
//! A verdict judges a chunk's bytes against its entry in the index: the readers of one table read one index. Two
//! readers of a run on one backing hold the same entries, the writer's own while it writes and the index it wrote
//! after; they differ only when the index on disk changed under a reader that read it before (damage, or a run
//! written again from outside the store). The first entry a chunk's verdict is judged by is kept: a reader whose entry
//! says other things of the chunk is refused ([Refused::EntriesDiffer](crate::Refused::EntriesDiffer)), never judged
//! by the other entry's verdict. A salvaging reader takes its entries from the blocks, so it keeps a table of its own;
//! a store's readers all read by the index, so a store's table holds unverified, intact and failed verdicts only. A
//! salvaging reader sharing a store's table would leave salvaged and damaged ones there, which a store's reads would
//! take as damage like a failed one, and its entries, from the blocks, would be refused wherever the index differs.
//!
//! Verdicts are kept in memory only, never written to a file, for every chunk any reader saw, until the run is
//! deleted, collected or straightened, or its folder is made again ([VerdictTable::forget]). [VerdictTable::run]
//! reads those of a run, and [ChunkVerdict::record] gives the typed record an application may append to a track of
//! its own. Two chunks claiming the same first item (a copy damage left in a chain) share one verdict: a check of
//! either moves it, so a bad one marks both bad, and the good one is read around too.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use eventfull_core::{ChunkVerdictKind, ChunkVerdictRecord, RunId, TrackId};

/// Verdicts in one segment of a [TrackVerdicts].
pub(crate) const CELLS: usize = 64;

/// What checks found of a chunk's stored bytes, in the order verdicts move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// No read checked them yet.
    Unverified = 0,
    /// They passed their check: the block's CRCs, its head against the chunk's entry, its columns.
    Intact = 1,
    /// They failed their check, and no salvaging read tried them yet.
    Failed = 2,
    /// They failed their check and a salvaging read took what it could.
    Salvaged = 3,
    /// They failed their check and a salvaging read found nothing to take.
    Damaged = 4,
}

/// What a read answers of a chunk, from its verdict ([Verdict::answer]).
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
            1 => Verdict::Intact,
            2 => Verdict::Failed,
            3 => Verdict::Salvaged,
            4 => Verdict::Damaged,
            _ => Verdict::Unverified,
        }
    }

    /// Whether the bytes failed their check: failed, salvaged or damaged.
    pub fn is_bad(self) -> bool {
        self >= Verdict::Failed
    }

    /// What a read answers of a chunk with this verdict: one that doesn't `salvage` gives the damage of every bad
    /// chunk; a salvaging one gives that of a damaged chunk and reads the others.
    pub(crate) fn answer(self, salvage: bool) -> Answer {
        let damage = if salvage { self == Verdict::Damaged } else { self.is_bad() };
        if damage { Answer::Damage } else { Answer::Read }
    }
}

/// Which stored copy of a chunk's bytes a verdict is of. Only the store makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Backing(u8);

impl Backing {
    /// The chunk's piece, a file or a piece in memory that is the only copy.
    pub const PRIMARY: Backing = Backing(0);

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
            Verdict::Unverified => return None,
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

/// A track of a run, as the table keys its verdicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TrackKey {
    run: RunId,
    track: TrackId,
    backing: Backing,
}

/// Which run root a table is of: the runs folder's device and inode where the system has them, which a bind mount
/// or a symlink to the folder shares and a folder made again in its place most often does not; else its canonical
/// path.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RootKey {
    #[cfg(unix)]
    Inode { dev: u64, ino: u64 },
    #[cfg(not(unix))]
    Path(std::path::PathBuf),
}

impl RootKey {
    fn of(root: &Path) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let m = std::fs::metadata(root)?;
            Ok(RootKey::Inode { dev: m.dev(), ino: m.ino() })
        }
        #[cfg(not(unix))]
        {
            std::fs::canonicalize(root).map(RootKey::Path)
        }
    }
}

/// The table of each run root opened in this process, kept for the process's life; its one owner is
/// [VerdictTable::of_root]. Verdicts are facts of a file's bytes, so two stores of one root in one process (an
/// application's recorder and viewer, or a test playing two processes) and readers opened on its runs alone share
/// them, and a bad verdict outlives every store and reader of the root.
static ROOTS: Mutex<BTreeMap<RootKey, Arc<VerdictTable>>> = Mutex::new(BTreeMap::new());

/// The verdicts of a run root, see the [module docs](self).
#[derive(Debug, Default)]
pub struct VerdictTable {
    tracks: Mutex<BTreeMap<TrackKey, Arc<TrackVerdicts>>>,
}

impl VerdictTable {
    /// A table of its own, for readers outside any run root: pieces given as bytes, salvaging readers.
    pub(crate) fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The table of run root `root` in this process: the one every store and reader of it holds, made at the first
    /// ask. A root that can't be looked at (gone, no access) gets a table of its own: its readers can read nothing
    /// there to share.
    pub(crate) fn of_root(root: &Path) -> Arc<Self> {
        let Ok(key) = RootKey::of(root) else {
            return VerdictTable::new();
        };
        let mut roots = ROOTS.lock().expect("no panic holds the roots' tables");
        Arc::clone(roots.entry(key).or_default())
    }

    /// The table of the run root holding run folder `dir`.
    pub(crate) fn of_run(dir: &crate::RunDir) -> Arc<Self> {
        match dir.path().parent() {
            Some(root) => Self::of_root(root),
            None => VerdictTable::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<TrackKey, Arc<TrackVerdicts>>> {
        self.tracks.lock().expect("no panic holds the verdict table")
    }

    /// The verdicts of track `track` of run `run`, primary backing.
    pub(crate) fn track(&self, run: RunId, track: TrackId) -> Arc<TrackVerdicts> {
        let key = TrackKey { run, track, backing: Backing::PRIMARY };
        let mut t = self.lock();
        Arc::clone(
            t.entry(key)
                .or_insert_with(|| Arc::new(TrackVerdicts { key, arena: RwLock::default(), bad: AtomicU32::new(0) })),
        )
    }

    /// The verdicts known of run `run`'s chunks, unverified ones left out, by track, first item and backing.
    pub fn run(&self, run: RunId) -> Vec<ChunkVerdict> {
        let range = TrackKey { run, track: TrackId(0), backing: Backing(0) }..;
        let held: Vec<_> = self.lock().range(range).take_while(|(k, _)| k.run == run).map(|(_, v)| Arc::clone(v)).collect();
        held.iter().flat_map(|v| v.known()).collect()
    }

    /// Drop the verdicts of run `run`, deleted or replaced; readers holding some keep theirs.
    pub(crate) fn forget(&self, run: RunId) {
        self.lock().retain(|k, _| k.run != run);
    }
}

/// A segment of [CELLS] verdicts, with counts that let a range of whole segments be judged without reading each.
#[derive(Debug)]
pub(crate) struct Cells {
    cells: [AtomicU8; CELLS],
    /// Verdicts past unverified
    known: AtomicU32,
    /// Verdicts failed, salvaged or damaged
    bad: AtomicU32,
    /// Verdicts damaged
    damaged: AtomicU32,
    /// By cell, the mark of the index entry its chunk was first judged by; 0 before any
    marks: [AtomicU32; CELLS],
}

impl Default for Cells {
    fn default() -> Self {
        Cells {
            cells: std::array::from_fn(|_| AtomicU8::new(Verdict::Unverified as u8)),
            known: AtomicU32::new(0),
            bad: AtomicU32::new(0),
            damaged: AtomicU32::new(0),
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

    /// Move cell `off` forward to `v`; the verdict it moved from, None when it stayed.
    #[expect(deprecated, reason = "try_update, its new name, is past the MSRV 1.89")]
    fn advance(&self, off: usize, v: Verdict) -> Option<Verdict> {
        let old = self
            .cell(off)
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| (Verdict::from_u8(c) < v).then_some(v as u8))
            .ok()?;
        let prev = Verdict::from_u8(old);
        if prev == Verdict::Unverified {
            self.known.fetch_add(1, Ordering::AcqRel);
        }
        if !prev.is_bad() && v.is_bad() {
            self.bad.fetch_add(1, Ordering::AcqRel);
        }
        if v == Verdict::Damaged {
            self.damaged.fetch_add(1, Ordering::AcqRel);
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
        self.known.load(Ordering::Acquire)
    }

    /// Cells failed, salvaged or damaged.
    pub(crate) fn bad(&self) -> u32 {
        self.bad.load(Ordering::Acquire)
    }

    /// Cells damaged.
    pub(crate) fn damaged(&self) -> u32 {
        self.damaged.load(Ordering::Acquire)
    }
}

/// The verdicts of one track of a run, see the [module docs](self): a cell per chunk, given in the order the chunks
/// are first seen, which readers of one track see in the same order, by first item.
#[derive(Debug)]
pub(crate) struct TrackVerdicts {
    key: TrackKey,
    arena: RwLock<Arena>,
    /// Chunks found bad: a track with none needs no range of its verdicts looked at
    bad: AtomicU32,
}

#[derive(Debug, Default)]
struct Arena {
    segments: Vec<Arc<Cells>>,
    len: usize,
    /// Each chunk's first item and its cell, by first item
    by_first: Vec<(u64, u32)>,
}

impl Arena {
    /// The cell of the chunk starting at `first_item`, given now when it has none.
    fn cell_of(&mut self, first_item: u64) -> u32 {
        let at = self.by_first.partition_point(|(f, _)| *f < first_item);
        if let Some((f, c)) = self.by_first.get(at)
            && *f == first_item
        {
            return *c;
        }
        let c = u32::try_from(self.len).expect("a track has fewer than u32::MAX chunks");
        if self.len == self.segments.len() * CELLS {
            self.segments.push(Arc::default());
        }
        self.len += 1;
        self.by_first.insert(at, (first_item, c));
        c
    }

    fn segment(&self, c: u32) -> &Arc<Cells> {
        self.segments.get(c as usize / CELLS).expect("c is a cell given")
    }
}

impl TrackVerdicts {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Arena> {
        self.arena.read().expect("no panic holds the verdicts")
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Arena> {
        self.arena.write().expect("no panic holds the verdicts")
    }

    /// The cells of the chunks starting at `first_items`, in order, given now to those without one.
    pub(crate) fn cells_of(&self, first_items: impl IntoIterator<Item = u64>) -> Vec<u32> {
        let mut a = self.write();
        first_items.into_iter().map(|f| a.cell_of(f)).collect()
    }

    /// The segments from segment `from` on.
    pub(crate) fn segments_from(&self, from: usize) -> Vec<Arc<Cells>> {
        self.read().segments.get(from..).unwrap_or_default().to_vec()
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
            let c = a.cell_of(first_item);
            (Arc::clone(a.segment(c)), c)
        });
        Cell { track: Arc::clone(self), cells, off: c as usize % CELLS }
    }

    /// Move the verdict in cell `off` of `cells` forward to `v`.
    pub(crate) fn advance(&self, cells: &Cells, off: usize, v: Verdict) {
        if let Some(prev) = cells.advance(off, v)
            && !prev.is_bad()
            && v.is_bad()
        {
            self.bad.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Whether some chunk of the track may be bad: false only when none is.
    pub(crate) fn any_bad(&self) -> bool {
        self.bad.load(Ordering::Acquire) > 0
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

/// Where a read finds and moves a chunk's verdict.
pub(crate) trait VerdictCell {
    fn get(&self) -> Verdict;
    /// Move the verdict forward to `v`; one past it stays.
    fn advance(&self, v: Verdict);
}

/// One chunk's verdict cell.
#[derive(Debug, Clone)]
pub(crate) struct Cell {
    track: Arc<TrackVerdicts>,
    cells: Arc<Cells>,
    off: usize,
}

impl VerdictCell for Cell {
    fn get(&self) -> Verdict {
        self.cells.get(self.off)
    }

    fn advance(&self, v: Verdict) {
        self.track.advance(&self.cells, self.off, v);
    }
}

/// How the cells `range` of a track's verdicts stand, judged a segment at a time where a segment is inside whole and
/// cell by cell at the edges: `f` gets each stretch of cells, with its segment and whether it is a whole segment.
pub(crate) fn by_segment(segments: &[Arc<Cells>], range: Range<usize>, mut f: impl FnMut(&Cells, Range<usize>, bool) -> bool) {
    let mut at = range.start;
    while at < range.end {
        let s = at / CELLS;
        let end = ((s + 1) * CELLS).min(range.end);
        let Some(seg) = segments.get(s) else { return };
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
        assert!(table.run(run(2)).is_empty());
        table.forget(run(1));
        assert!(table.run(run(1)).is_empty());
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
        let mut whole = Vec::new();
        by_segment(&segs, 3..CELLS + 2, |_, r, w| {
            whole.push((r, w));
            true
        });
        assert_eq!(whole, vec![(3..CELLS, false), (CELLS..CELLS + 2, false)]);
        whole.clear();
        by_segment(&segs, 0..CELLS, |_, r, w| {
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
            Verdict::Intact,
            Verdict::Failed,
            Verdict::Salvaged,
            Verdict::Damaged,
        ];
        let prefix: Vec<_> = all.iter().map(|v| v.answer(false)).collect();
        let salvage: Vec<_> = all.iter().map(|v| v.answer(true)).collect();
        assert_eq!(prefix, [Read, Read, Damage, Damage, Damage]);
        assert_eq!(salvage, [Read, Read, Read, Read, Damage]);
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

    #[cfg(unix)]
    /// Two opens of one root share a table, through a symlink too, and it outlives every holder; another root has
    /// its own, and so has a root that isn't there.
    #[test]
    fn one_table_per_root() {
        let (a, b) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
        let t = VerdictTable::of_root(a.path());
        assert!(Arc::ptr_eq(&t, &VerdictTable::of_root(&a.path().join("."))));
        let link = b.path().join("link");
        std::os::unix::fs::symlink(a.path(), &link).expect("symlink");
        assert!(Arc::ptr_eq(&t, &VerdictTable::of_root(&link)), "a symlink names the same folder");
        assert!(!Arc::ptr_eq(&t, &VerdictTable::of_root(b.path())));
        let weak = Arc::downgrade(&t);
        drop(t);
        assert!(weak.upgrade().is_some(), "kept for the process's life");
        let gone = a.path().join("gone");
        assert!(!Arc::ptr_eq(&VerdictTable::of_root(&gone), &VerdictTable::of_root(&gone)), "no folder, no sharing");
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
