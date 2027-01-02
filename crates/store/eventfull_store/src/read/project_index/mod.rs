//! A project file's index read once and shared by the readers of its runs.
//!
//! Every run of a project keeps its events tracks and slow series in the project file: one chain of pieces holding
//! the tracks of hundreds of runs. A run's reader takes only its own tracks of it ([TrackOwner::Of]), but finding
//! them means reading the piece's whole index: every entry, every definition, every block of records. Read again by
//! each run's reader, a project of 264 runs pays that read 264 times over: a timeline of all its tracks took seconds.
//!
//! [ProjectIndex] reads it once. Each definition is classified by whose it is ([Passed]) and filed under that owner,
//! each entry under the owner of its track, or of the records in its block. A run's reader is given its own alone: its
//! open costs what its own data costs, whatever other runs the project holds. A clock is its run's too, and
//! so is a map between its clocks. What is no one run's goes to every reader: a clock without an owner, a bundle, an entry whose owner can't be told (a block that doesn't read, a track no
//! definition names). So does each definition of a track number that definitions of the file give to several owners: a
//! reader lets its track of that number go where another owner takes it
//! ([Described::pass](crate::describe::Described::pass)).
//!
//! The process keeps the indexes of the last [PROJECT_INDEXES_MAX] project files read, each by the file's identity,
//! size and change time ([PieceId]): the same bytes read the same. Of a file of this PC written on since, the blocks written
//! since are read alone and the index goes on with them ([read_on]); another is read again, its index of fewer bytes let go.
//!
//! The chunk and summary lists of the tracks a definition names are left in their pages, unread ([super::chunk_list]),
//! and each page filed under its track's owner as an entry is: a run's reader pages them as a stream file's reader
//! does.
//!
//! A store open to read follows the file as it grows ([ProjectFollower](crate::follow::ProjectFollower)). Its follow
//! starts right after the newest checkpoint of the file's last piece, or the close the file ends with ([FollowFrom]):
//! what lies before is taken from
//! the index: the blocks of definitions and entries ([ProjectIndex::shared_before]), and the blocks of the runs not
//! closed there ([ProjectIndex::owned_before]), their events pages read then.

mod index_ahead;
mod read_on;
mod resume;
mod tail;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::{Arc, LazyLock, Weak};

use eventfull_core::{ChainRef, RunId, TrackId};
use shrink_wrap::prelude::*;
use ww_tape::index::{IndexEntry, STATE_TRACK_ID};
use ww_tape::{Block, BlockKind, ByteSource, DescribeOwned, ItemHash, OwnerId, PieceInfo, ReadError, RecordTrack, Slot, TapeReader};
use ww_tape_fs::FsError;
use ww_tape_fs::follow::FollowFrom;

use super::shared_pages::SharedPages;
use super::{
    Ahead, Damage, KeptPiece, LostStretch, PassedOver, PieceFound, SourceFound, kept_pieces, opened_blocks, piece_found, piece_owner,
    read_err, source_err,
};
use crate::describe::{Defined, Described, ItemOf, Logged, Passed, TrackOwner, Wires, item_of, tracks_defined_by};
use crate::error::StoreError;
use crate::files::away::whole;
use crate::livelog::{LIVE_LOG_TRACK, LogEnds, LogStep, LogSteps};
use crate::marks::Marks;
use crate::sources::{OpenFiles, PieceFile, PieceFiles, PieceSources};
use crate::sync::Mutex;
use crate::verdicts::PieceId;

/// Project files and piece files whose indexes the process keeps, the least recently used let go past it.
pub const PROJECT_INDEXES_MAX: usize = 256;

/// Bytes of the indexes the process keeps, about: past it the least recently used are let go, down to
/// [PROJECT_INDEXES_KEPT].
pub const PROJECT_INDEXES_BYTES_MAX: usize = 64 << 20;

/// About how many bytes a block of live log records takes beside its steps.
const LOGGED_BLOCK_BYTES: usize = 32;

/// Indexes kept whatever their size: those of the projects open together.
const PROJECT_INDEXES_KEPT: usize = 4;

/// A project file's pieces as [find_pieces] finds them, each piece's entries filed by owner.
#[derive(Debug, Clone)]
pub(crate) struct ProjectIndex {
    infos: Arc<Vec<KeptPiece>>,
    len: u64,
    /// What finding the pieces passed over: every reader reports it
    damage: Vec<Damage>,
    /// What none of the lists of its pieces covers ([LostStretch])
    stretches: Vec<LostStretch>,
    /// Each piece's entries and definitions, None where its index doesn't read
    pieces: Vec<Option<Filed>>,
    /// Whether a reader takes every piece, in the order they lie in the file
    in_order: bool,
    from: WalkStart,
    /// The pages of chunks and summaries its readers read
    pages: Arc<SharedPages>,
    /// The record blocks of the pieces before the newest are left out ([tail])
    is_tail: bool,
    /// The newest piece of such an index says that it holds every definition of those before it
    is_word_taken: bool,
    /// Where an opening starts by such an index: read once for all that ask
    start: Option<crate::project::Start>,
    /// Of a tail, the runs whose logs in the pieces before may hold items that no chunk does
    untold: BTreeSet<[u8; 32]>,
    /// The index with them, once asked for
    whole: std::sync::OnceLock<Arc<Self>>,
    /// What reading it on needs, made when the file first grows
    going: Option<read_on::Going>,
}

/// Where a follower of a file starts: right after its last piece's newest checkpoint, or its last close. It holds every
/// definition in force there, those of closed runs too, about 1.2 KB a track.
#[derive(Debug, Clone, Default)]
pub(crate) enum WalkStart {
    /// Not kept, of a file of this PC: a follow reads it again
    #[default]
    LetGo,
    /// As read with the index. Kept of a file of another PC, where a second look may ask for more blocks
    Read(Option<Box<FollowFrom>>),
}

/// The first `len` bytes of a file: what an index of it covers, whatever was written since.
struct Covered<'a> {
    file: &'a PieceFile,
    len: u64,
}

impl ByteSource for Covered<'_> {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        Ok(self.len)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.file.read_at(offset, buf)
    }
}

/// Whether a reader of the pieces `infos` refuses none of them and takes them in this order.
fn in_order(infos: &[KeptPiece]) -> bool {
    let reads = |p: &KeptPiece| p.version.is_none() && p.close_error.is_none() && p.head_read().is_none_or(|h| h.error.is_none());
    let summaries: Vec<_> = infos.iter().filter_map(|p| p.summary.clone()).collect();
    infos.iter().all(reads)
        && summaries.len() == infos.len()
        && ww_tape::piece::check_chain(&summaries).order.iter().copied().eq(0..infos.len())
}

/// Where a follower of the project file `t` reads may start: right after the newest checkpoint of its last piece, or
/// after its last close in a file that ends there. A file cut short, or with bytes after its last close, is not closed:
/// its last piece's checkpoint is all that bounds the walk.
fn start_of<S: ByteSource>(t: &TapeReader<S>) -> Result<Option<FollowFrom>, ReadError<S::Error>> {
    // a project file is one file: its pieces follow each other in it
    let Some(last) = t.pieces().len().checked_sub(1) else {
        return Ok(None);
    };
    if let Some(from) = FollowFrom::checkpoint(t, last, 0)? {
        return Ok(Some(from));
    }
    let closed = t.pieces().get(last).is_some_and(|p| {
        let tail = p.tail.as_ref().filter(|tail| tail.next.is_none());
        tail.and_then(|tail| p.start.checked_add(tail.piece_len)) == Some(t.len())
    });
    if closed { FollowFrom::after_close(t, last) } else { Ok(None) }
}

/// Whether the scans that found `infos` passed over nothing before byte `at` of the file: no gap, no run dropped, no
/// block taken in place of another, no piece of a format this build doesn't read. A follower starting at `at` takes
/// what lies before from the pieces' indexes only then.
pub(crate) fn scanned_clean<'a>(infos: impl IntoIterator<Item = &'a PieceInfo>, at: u64) -> bool {
    infos
        .into_iter()
        .all(|i| i.version.is_none() && !i.gaps.iter().chain(&i.dropped_runs).any(|(o, _)| *o < at) && !i.replaced.iter().any(|o| *o < at))
}

/// A piece's index with its entries filed by owner.
#[derive(Debug, Clone)]
struct Filed {
    found: PieceFound,
    /// Whose each track number its definitions name is; empty once [Self::file_shared] filed by it, as is [Self::ids]
    tracks: Owners,
    /// Whose each track id its definitions name is, every reader's where they name several owners
    ids: BTreeMap<u64, Whose>,
    /// The tracks its definitions name that the live log holds records of, whose each is; empty as [Self::tracks]
    logs: Vec<(Whose, u32, Logged)>,
    /// A block holds records of a live log and others, so [PieceFound::logged] says nothing of it: of no writer of this crate
    has_unstepped: bool,
    /// Positions in the entries of each owner's, in order
    by_owner: BTreeMap<[u8; 32], Vec<u32>>,
    /// Positions of the entries every reader takes, in order
    every: Vec<u32>,
    /// Positions of the entries of blocks of records that hold definitions or entries, in order
    shared: Vec<u32>,
    /// The definitions, the pages of chunks and summaries, and those of the state tracks' puts
    definitions: ByOwner,
    pages: ByOwner,
    puts: ByOwner,
    /// The pages that name no one run, by track id: their positions in order, and as readers take them
    shared_at: BTreeMap<u64, Vec<u32>>,
    shared_pages: Arc<BTreeMap<u64, super::chunk_list::TrackPages>>,
    /// The definitions every reader takes, all that one of a run with none of its own here does: made once for them all
    for_every: std::sync::OnceLock<Listed>,
    /// Positions of the definitions every reader takes that may say something of clocks
    clocks_for_every: Vec<u32>,
    /// The slots of its definitions, once some were added past them: their list is in slot order without it, and every list
    /// of their positions is by slot with it
    slots: Option<read_on::Slots>,
    /// About how many bytes it holds ([Self::count_bytes])
    bytes: usize,
}

/// Definitions of a piece as a reader takes them, as [PieceFound] holds them.
#[derive(Debug, Clone)]
struct Listed {
    definitions: Arc<Vec<Arc<[u8]>>>,
    hashes: Arc<Vec<ItemHash>>,
    passed: Arc<Vec<Option<Passed>>>,
}

/// Positions in a list of a piece, by the reader that takes what is there.
#[derive(Debug, Clone, Default)]
struct ByOwner {
    /// Of each owner's, in order
    of: BTreeMap<[u8; 32], Vec<u32>>,
    /// Of what every reader takes, in order
    every: Vec<u32>,
}

impl ByOwner {
    /// File position `n`, past every one filed before.
    fn put(&mut self, n: usize, whose: Whose) {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        match whose {
            Whose::Of(o) => self.of.entry(o).or_default().push(n),
            Whose::Every => self.every.push(n),
            Whose::Nobody => {}
        }
    }

    /// What a reader of `owner`'s tracks takes of `list`, in order.
    fn taken<T: Clone>(&self, owner: OwnerId, list: &[T]) -> Vec<T> {
        let own = self.of.get(&owner.0).map_or(&[][..], Vec::as_slice);
        merged(own, &self.every).filter_map(|n| list.get(n as usize).cloned()).collect()
    }
}

/// API bundles by the hash of the definition holding each: the bundle's own hash and its bytes. Every run's reader takes
/// every bundle of the file, so the bytes are shared: a project keeps a set per release of each of its apps.
pub(crate) type Bundles = BTreeMap<ItemHash, (Vec<u8>, Arc<[u8]>)>;

/// Whether `e` lists a definition.
fn is_definition(e: &IndexEntry) -> bool {
    e.track_id == STATE_TRACK_ID && e.state().is_some_and(|s| s.slot.is_definition())
}

/// Whose each track and clock number of a file is by all its pieces' definitions: every reader's where they name several
/// owners.
#[derive(Debug, Clone, Default)]
struct Numbers {
    tracks: Owners,
    clocks: Owners,
}

/// Whose each of some numbers is. An owner takes 33 bytes and owns many numbers that follow on each other, so each number
/// names the owner's place in a list.
#[derive(Debug, Clone, Default)]
struct Owners {
    of: BTreeMap<u32, u32>,
    owners: Vec<Whose>,
}

impl Owners {
    /// The newest owners looked through for one named before; an older one is listed once more.
    const NEWEST: usize = 64;

    fn get(&self, number: u32) -> Option<Whose> {
        self.owners.get(*self.of.get(&number)? as usize).copied()
    }

    /// `number` is `whose` from now on.
    fn set(&mut self, number: u32, whose: Whose) {
        let newest = self.owners.iter().enumerate().rev().take(Self::NEWEST);
        let at = newest.filter(|(_, o)| **o == whose).map(|(at, _)| at).next().unwrap_or_else(|| {
            self.owners.push(whose);
            self.owners.len() - 1
        });
        self.of.insert(number, u32::try_from(at).unwrap_or(u32::MAX));
    }

    /// `number` is `whose` by one more definition, every reader's where another says otherwise; whether none did.
    fn note(&mut self, number: u32, whose: Whose) -> bool {
        match self.get(number) {
            Some(known) if known == whose => return true,
            Some(_) => self.set(number, Whose::Every),
            None => {
                self.set(number, whose);
                return true;
            }
        }
        false
    }
}

/// Who takes an entry of a piece read for one owner's tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The reader of this owner's tracks
    Of([u8; 32]),
    /// Every reader: what it is can't be told
    Every,
    /// No reader of one owner's tracks: an entry track, the piece's own tracks in a piece no run owns
    Nobody,
}

/// About how many bytes the state of a run takes in memory.
const RUN_BYTES: usize = 2 << 10;

impl ProjectIndex {
    /// Read the index of the project file or piece file `file`: from its newest piece where that stands for the pieces
    /// before ([tail]), else whole.
    pub(crate) fn read_file(file: &Arc<PieceFile>) -> Result<Self, StoreError> {
        Ok(Self::read_to_follow(file)?.0)
    }

    /// [Self::read_file] for a follow that starts now, with where it starts: the index of a file of this PC doesn't keep it.
    pub(crate) fn read_to_follow(file: &Arc<PieceFile>) -> Result<(Self, WalkStart), StoreError> {
        let _hold = file.hold();
        let _asked = file.ask_ends(crate::sources::PROJECT_TAIL_LEN);
        let mut index = match Self::read_tail(file)? {
            Some(index) => index,
            None => Self::read_whole(file)?,
        };
        let start = index.let_go_start(file);
        Ok((index, start))
    }

    /// Take where a follow starts out of the index of `file`, a file of this PC; that of another PC's stays.
    fn let_go_start(&mut self, file: &PieceFile) -> WalkStart {
        if file.is_here() {
            std::mem::take(&mut self.from)
        } else {
            WalkStart::LetGo
        }
    }

    /// Read the index of every block of `file`, in file order, each once.
    fn read_whole(file: &Arc<PieceFile>) -> Result<Self, StoreError> {
        let _hold = file.hold();
        let ahead = |info: &PieceInfo, entries: &[IndexEntry]| file.read_ahead(opened_blocks(info, entries, crate::read::CopiesRead::All));
        Self::read_with(&**file, &ahead)
    }

    /// Read the index of the project file `src`, its source 0, `ahead` told of each piece's entries before their blocks
    /// are read.
    fn read_with<S: ByteSource + ?Sized>(src: &S, ahead: Ahead<'_>) -> Result<Self, StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let (mut damage, mut stretches) = (Vec::new(), Vec::new());
        let mut passed = PassedOver { damage: &mut damage, stretches: &mut stretches };
        let mut t = TapeReader::open(src).map_err(read_err)?;
        let mut pieces = Vec::with_capacity(t.pieces().len());
        let mut known = super::known::KnownDefinitions::default();
        let mut numbers = Numbers::default();
        let mut found = Vec::with_capacity(t.pieces().len());
        for piece in 0..t.pieces().len() {
            found.push(piece_found(&mut t, (piece, 0), true, ahead, (&mut known, &mut passed))?);
        }
        // the entries are filed in `pieces`: a reader keeps the pieces without them
        let infos = kept_pieces(&t)?;
        for (info, f) in infos.iter().zip(found) {
            pieces.push(f.map(|f| file(src, info, f, &mut numbers)).transpose()?);
        }
        // once every piece's definitions are known: a number may change hands in a later piece
        for (info, f) in infos.iter().zip(&mut pieces) {
            if let Some(f) = f {
                f.file_shared(piece_owner(info), &numbers);
            }
        }
        let from = WalkStart::Read(start_of(&t).map_err(read_err)?.map(Box::new));
        let in_order = in_order(&infos);
        Ok(Self {
            infos,
            len: t.len(),
            damage,
            stretches,
            pieces,
            in_order,
            from,
            pages: Arc::default(),
            is_tail: false,
            is_word_taken: false,
            start: None,
            untold: BTreeSet::new(),
            whole: std::sync::OnceLock::new(),
            going: None,
        })
    }

    /// [Self::read_with], nothing read ahead.
    #[cfg(test)]
    fn read<S: ByteSource + ?Sized>(src: &S) -> Result<Self, StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        Self::read_with(src, &super::not_ahead)
    }

    /// About how many bytes it holds.
    fn bytes(&self) -> usize {
        let whole = self.whole.get().map_or(0, |w| w.bytes());
        let runs = self.start.as_ref().map_or(0, |s| s.model.state.runs.len());
        self.pieces.iter().flatten().map(|f| f.bytes).sum::<usize>() + whole + runs * RUN_BYTES
    }

    /// The pages of chunks and summaries read of the file, shared by its readers.
    pub(crate) fn pages(&self) -> Arc<SharedPages> {
        Arc::clone(&self.pages)
    }

    /// Where the live log of each track ends in the file; None where the index doesn't tell it of every block.
    pub(crate) fn log_ends(&self) -> Option<LogEnds> {
        let mut ends = LogEnds::default();
        for piece in &self.pieces {
            let piece = piece.as_ref().filter(|p| !p.has_unstepped && self.in_order)?;
            piece.found.logged.values().flat_map(|steps| steps.iter()).for_each(|s| ends.take(s));
        }
        Some(ends)
    }

    /// Where the blocks with records of the live logs of `owner`'s tracks lie, in file order: the piece of each, its place
    /// in the file and its length.
    pub(crate) fn log_blocks(&self, owner: OwnerId) -> Vec<(usize, u64, u32)> {
        let mut blocks = Vec::new();
        for (n, (info, f)) in self.infos.iter().zip(&self.pieces).enumerate() {
            let Some(f) = f else { continue };
            let own = f.by_owner.get(&owner.0).map_or(&[][..], Vec::as_slice);
            let entries = own.iter().filter_map(|i| f.found.entries.get(*i as usize));
            let logged = entries.filter(|e| f.found.logged.contains_key(&e.offset));
            blocks.extend(logged.map(|e| (n, info.start.saturating_add(e.offset), e.len)));
        }
        blocks
    }

    /// The pieces as found.
    pub(crate) fn infos(&self) -> &[KeptPiece] {
        &self.infos
    }

    /// Where a follower of the file starts when the index holds all that lies before it: no piece whose index
    /// doesn't read, and before the start no block whose owner can't be told, nothing a scan passed over, dropped or
    /// took in place of another. What lies after (a torn end, a block being written) is the follower's to read. None
    /// when the follower reads the file from its first block. `file` is the file the index is of, `read` the start that came with the index where it was
    /// [read for this follow](Self::read_to_follow).
    pub(crate) fn follow_from(&self, file: &PieceFile, read: WalkStart) -> Result<Option<FollowFrom>, StoreError> {
        if !self.damage.is_empty() || !self.stretches.is_empty() {
            return Ok(None);
        }
        let from = match (read, &self.from) {
            (WalkStart::Read(from), _) => from.map(|from| *from),
            (WalkStart::LetGo, WalkStart::Read(from)) => from.as_deref().cloned(),
            (WalkStart::LetGo, WalkStart::LetGo) => {
                let covered = Covered { file, len: self.len };
                start_of(&TapeReader::open(&covered).map_err(read_err)?).map_err(read_err)?
            }
        };
        Ok(from.filter(|from| self.covers(from)))
    }

    /// Whether the index holds all that lies before `from`.
    fn covers(&self, from: &FollowFrom) -> bool {
        let at = from.offset();
        let before = |start: u64, offset: u64| start.saturating_add(offset) < at;
        let pieces = self.infos.iter().zip(&self.pieces).all(|(i, p)| {
            p.as_ref()
                .is_some_and(|f| !f.every.iter().any(|n| f.found.entries.get(*n as usize).is_none_or(|e| before(i.start, e.offset))))
        });
        pieces && scanned_clean(self.infos.iter().map(|p| &p.info), at)
    }

    /// The blocks of definitions and entries that start before byte `at` of the file, in file order: each once, as
    /// (piece, entry). Of a [tail](Self::is_tail) those with entries alone: it [holds](Self::held_definitions) the definitions.
    pub(crate) fn shared_before(&self, at: u64) -> Vec<(usize, IndexEntry)> {
        self.before(at, |f| {
            let is_read = |n: &u32| !self.is_tail || f.found.entries.get(*n as usize).is_none_or(|e| !is_definition(e));
            f.shared.iter().copied().filter(is_read).collect()
        })
    }

    /// The blocks of the tracks of `owners` that start before byte `at` of the file `src`, in file order: each once,
    /// as (piece, entry). Their events chunks' pages are read from `src`; with the blocks, the pages that didn't read.
    pub(crate) fn owned_before<S: ByteSource + ?Sized>(
        &self,
        src: &S,
        owners: &BTreeSet<[u8; 32]>,
        at: u64,
    ) -> Result<(Vec<(usize, IndexEntry)>, u64), StoreError>
    where
        S::Error: core::fmt::Debug + Send + Sync + 'static,
    {
        let mut out = self.before(at, |f| {
            let mut own: Vec<u32> = owners.iter().filter_map(|o| f.by_owner.get(o)).flatten().copied().collect();
            own.sort_unstable();
            own
        });
        let mut unread = 0;
        for (piece, (info, f)) in self.infos.iter().zip(&self.pieces).enumerate() {
            let Some(f) = f else { continue };
            let own = owners.iter().filter_map(|o| f.pages.of.get(o)).flatten();
            let pages = own.filter_map(|n| f.found.pages.pages.get(*n as usize)).filter(|p| p.key.kind == BlockKind::Events);
            for page in pages {
                match self.pages.read(src, info, page, Marks::On) {
                    Ok(entries) => {
                        let before = entries.iter().copied().filter(|e| info.start.saturating_add(e.offset) < at);
                        out.extend(before.map(|e| (piece, e)));
                    }
                    Err(ReadError::Source(e)) => return Err(source_err(e)),
                    Err(_) => unread += 1,
                }
            }
        }
        // stable: a block of state records keeps its one entry where it was
        out.sort_by_key(|(piece, e)| (*piece, e.offset));
        Ok((out, unread))
    }

    /// The bytes a copy of the file `file` loses without the tracks of `owners`, at least: the blocks that hold nothing but
    /// data of theirs, and their definitions, as far as the index lists them. A page that doesn't read, one of several owners
    /// and a block of records shared with others count nothing.
    pub(crate) fn bytes_of(&self, file: &PieceFile, owners: &BTreeSet<[u8; 32]>) -> Result<u64, StoreError> {
        let read = self.infos.iter().zip(&self.pieces).filter_map(|(info, f)| Some((info, f.as_ref()?)));
        read.map(|(info, f)| f.bytes_of(owners, |page| self.pages.read(file, info, page, Marks::On)))
            .try_fold(0, |sum: u64, bytes| Ok(sum.saturating_add(bytes?)))
    }

    /// The bytes of the indexes that a copy of the file `file` without the tracks of `owners` writes for the last piece where that is not closed yet, at
    /// most, by the policy `policy`, less those the piece holds, which the copy leaves out.
    pub(crate) fn index_lacking(
        &self,
        file: &PieceFile,
        owners: &BTreeSet<[u8; 32]>,
        policy: &ww_tape::IndexPolicy,
    ) -> Result<u64, StoreError> {
        match self.infos.iter().zip(&self.pieces).next_back() {
            Some((info, Some(f))) if info.tail.is_none() => {
                f.index_lacking((info, policy), owners, |page| self.pages.read(file, info, page, Marks::On))
            }
            _ => Ok(0),
        }
    }

    /// The events chunks of tracks `tracks`, whoever owns them: the track, the first item and the bytes of each.
    pub(crate) fn chunks_of(
        &self,
        file: &PieceFile,
        tracks: &BTreeSet<ww_tape::TrackId>,
    ) -> Result<Vec<(ww_tape::TrackId, u64, u64)>, StoreError> {
        let mut chunks = Vec::new();
        let is_theirs = |track: ww_tape::TrackId, kind| kind == BlockKind::Events && tracks.contains(&track);
        let mut add = |e: &IndexEntry| chunks.push((e.track_id, e.first_item.get(), u64::from(e.len)));
        for (info, f) in self.infos.iter().zip(&self.pieces) {
            let Some(f) = f else { continue };
            f.found.entries.iter().filter(|e| is_theirs(e.track_id, e.kind)).for_each(&mut add);
            for page in f.found.pages.pages.iter().filter(|p| is_theirs(p.track_id, p.key.kind)) {
                self.pages.read(file, info, page, Marks::On).map_err(read_err)?.iter().for_each(&mut add);
            }
        }
        Ok(chunks)
    }

    /// The entries at the positions `of` gives of each piece, before byte `at` of the file, one per block.
    fn before(&self, at: u64, of: impl Fn(&Filed) -> Vec<u32>) -> Vec<(usize, IndexEntry)> {
        let mut out: Vec<(usize, IndexEntry)> = Vec::new();
        for (piece, (info, f)) in self.infos.iter().zip(&self.pieces).enumerate() {
            let Some(f) = f else { continue };
            for n in of(f) {
                let Some(e) = f.found.entries.get(n as usize) else { continue };
                if info.start.saturating_add(e.offset) >= at {
                    break;
                }
                // a block of state records has an entry per record
                if out.last().is_some_and(|(p, last)| *p == piece && last.offset == e.offset) {
                    continue;
                }
                out.push((piece, *e));
            }
        }
        out
    }

    /// Take into `d` the definitions in force at each piece's end that a reader of its owner's tracks takes: those of
    /// other owners pass, as [index_piece](super::index_piece) passes them. One that doesn't take leaves `d` as it was.
    pub(crate) fn describe(&self, d: &mut Described) {
        for f in self.pieces.iter().flatten() {
            for n in f.by_slot() {
                if let (Some(item), Some(hash)) = (f.found.definitions.get(n), f.found.hashes.get(n)) {
                    _ = f.found.give((n, item, hash), d);
                }
            }
        }
    }

    /// The definitions that say what clocks the run of `owner` has, and what it notes of itself, as a reader of its tracks
    /// takes them, its tracks with stream files of their own as the project file defines them beside
    /// ([stream_tracks](crate::project::stream_tracks)), and those that only their stream files define: each brings its clock from there. None where the
    /// index can't tell for such a reader: a file it may refuse or whose pieces it takes in another order, a run without
    /// a describe item, a definition that does not decode. The run is to be opened then.
    pub(crate) fn clocks_of(&self, owner: OwnerId) -> Option<(Described, Vec<TrackId>)> {
        if !self.in_order {
            return None;
        }
        let mut d = self.says_of(owner, |p| matches!(p, None | Some(Passed::Clock { .. } | Passed::Run { describe: true, .. })))?;
        let mut elsewhere = streams_of(&d);
        if !elsewhere.is_empty() {
            let here = self.tracks_of(owner);
            elsewhere.retain(|t| !here.contains(t));
        }
        if let Some(run) = d.id.filter(|_| !elsewhere.is_empty()) {
            self.take_beside(&mut d, run)?;
            elsewhere.retain(|t| d.track_by_id(*t).is_none());
        }
        (d.id.is_some() && d.refused().is_none()).then_some((d, elsewhere))
    }

    /// Take into `d`, what is known of run `run`, its tracks with stream files of their own that `d` does not define, as
    /// the project file defines them beside ([stream_tracks](crate::project::stream_tracks)). None when a definition does
    /// not decode.
    pub(crate) fn take_beside(&self, d: &mut Described, run: RunId) -> Option<()> {
        let told = self.beside(run)?;
        for track in streams_of(d) {
            let number = told.track_by_id(track).map(|def| def.number.get());
            crate::parts::take_stream_def(d, track, (&told, number)).ok()?;
        }
        Some(())
    }

    /// What the project file says of the tracks of run `run` that have stream files of their own
    /// ([stream_tracks](crate::project::stream_tracks)), with their clocks. None when a definition does not decode.
    pub(crate) fn beside(&self, run: RunId) -> Option<Described> {
        let owner = crate::project::stream_tracks::owner_of(run);
        self.says_of(owner, |p| matches!(p, None | Some(Passed::Clock { .. } | Passed::Track { .. })))
    }

    /// The definitions a reader of `owner`'s tracks takes, those among them that `of` takes and that may say something of
    /// clocks. None when one does not decode.
    fn says_of(&self, owner: OwnerId, of: impl Fn(Option<&Passed>) -> bool) -> Option<Described> {
        let mut d = Described::of(TrackOwner::Of(owner));
        for (info, f) in self.infos.iter().zip(&self.pieces).filter_map(|(i, f)| Some((i, f.as_ref()?))) {
            d.at_piece(piece_owner(info));
            d.take_wires(&f.found.wires);
            let own = f.definitions.of.get(&owner.0).map_or(&[][..], Vec::as_slice);
            for n in f.merged(own, &f.clocks_for_every) {
                let n = n as usize;
                let (item, hash) = (f.found.definitions.get(n)?, f.found.hashes.get(n)?);
                if of(f.found.passed.get(n)?.as_ref()) {
                    f.found.give((n, item, hash), &mut d).ok()?;
                }
            }
        }
        Some(d)
    }

    /// The number the project file gives each track of run `run` that has a stream file of its own and is defined beside
    /// ([stream_tracks](crate::project::stream_tracks)).
    pub(crate) fn stream_numbers(&self, run: RunId) -> crate::parts::StreamNumbers {
        let held = self.numbers_of(crate::project::stream_tracks::owner_of(run));
        held.into_iter().map(|(number, track)| (track, number)).collect()
    }

    /// The tracks of `owner` that the file's definitions leave a reader of them.
    fn tracks_of(&self, owner: OwnerId) -> BTreeSet<TrackId> {
        self.numbers_of(owner).into_values().collect()
    }

    /// The tracks of `owner` that the file's definitions leave a reader of them, by number: one that changes hands or is
    /// defined again taken as [Described::take] and [Described::pass] take it.
    fn numbers_of(&self, owner: OwnerId) -> BTreeMap<u32, TrackId> {
        let mut held = BTreeMap::new();
        for (info, f) in self.infos.iter().zip(&self.pieces).filter_map(|(i, f)| Some((i, f.as_ref()?))) {
            let own = f.definitions.of.get(&owner.0).map_or(&[][..], Vec::as_slice);
            for passed in f
                .merged(own, &f.clocks_for_every)
                .into_iter()
                .filter_map(|n| f.found.passed.get(n as usize)?.as_ref())
            {
                let Passed::Track { owner: of, number, id, entry } = *passed else {
                    continue;
                };
                if whose_track(of, (number, entry), piece_owner(info)) == Whose::Of(owner.0) {
                    held.insert(number, id);
                } else {
                    held.remove(&number);
                }
            }
        }
        held
    }

    /// What finding the pieces passed over.
    pub(crate) fn damage(&self) -> &[Damage] {
        &self.damage
    }

    /// What none of the lists of its pieces covers.
    pub(crate) fn stretches(&self) -> &[LostStretch] {
        &self.stretches
    }

    /// Where the blocks of definitions and entries lie in the file, and those every reader takes. Of a [tail](Self::is_tail)
    /// those of definitions are left out, which it holds.
    pub(crate) fn shared_blocks(&self) -> Vec<Range<u64>> {
        let pieces = self.infos.iter().zip(&self.pieces).filter_map(|(info, f)| Some((info, f.as_ref()?)));
        pieces
            .flat_map(|(info, f)| {
                let is_read = |e: &&IndexEntry| !self.is_tail || !is_definition(e);
                opened_blocks(info, f.shared_entries().filter(is_read), crate::read::CopiesRead::All)
            })
            .collect()
    }

    /// The pieces as [find_pieces] finds them, each with only the entries a reader of the tracks `owner` names takes. None
    /// for the pieces' own tracks, which it doesn't file.
    pub(crate) fn taken_by(&self, owner: TrackOwner) -> Option<SourceFound> {
        match owner {
            TrackOwner::Of(owner) => Some(self.of(owner)),
            TrackOwner::Entries => Some(self.of_entries()),
            TrackOwner::Piece => None,
        }
    }

    /// [Self::taken_by] for the reader of the entries: every definition and page, which it passes over itself, and the blocks
    /// that may hold an entry.
    fn of_entries(&self) -> SourceFound {
        let found = self.pieces.iter().map(|p| {
            p.as_ref().map(|f| PieceFound {
                entries: f.shared_entries().copied().collect(),
                pages: f.found.pages.clone(),
                definitions: f.in_slot_order(&f.found.definitions),
                hashes: f.in_slot_order(&f.found.hashes),
                passed: f.in_slot_order(&f.found.passed),
                wires: f.found.wires,
                bundles: Arc::clone(&f.found.bundles),
                lost: Arc::clone(&f.found.lost),
                partial: f.found.partial,
                check: Arc::clone(&f.found.check),
                logged: Arc::clone(&f.found.logged),
            })
        });
        (Arc::clone(&self.infos), self.len, found.collect())
    }

    /// [Self::taken_by] for a reader of `owner`'s tracks.
    pub(crate) fn of(&self, owner: OwnerId) -> SourceFound {
        let found = self.pieces.iter().map(|p| p.as_ref().map(|f| f.of(owner))).collect();
        (Arc::clone(&self.infos), self.len, found)
    }
}

/// The positions of `a` and `b`, both ascending, in order and each once.
fn merged<'a>(a: &'a [u32], b: &'a [u32]) -> impl Iterator<Item = u32> + 'a {
    let (mut i, mut j) = (0, 0);
    core::iter::from_fn(move || {
        let (x, y) = (a.get(i).copied(), b.get(j).copied());
        match (x, y) {
            (Some(x), Some(y)) if x == y => {
                i += 1;
                j += 1;
                Some(x)
            }
            (Some(x), Some(y)) if x < y => {
                i += 1;
                Some(x)
            }
            (Some(x), None) => {
                i += 1;
                Some(x)
            }
            (_, Some(y)) => {
                j += 1;
                Some(y)
            }
            (None, None) => None,
        }
    })
}

impl Filed {
    /// What a reader of `owner`'s tracks takes of the piece.
    fn of(&self, owner: OwnerId) -> PieceFound {
        let own = self.by_owner.get(&owner.0).map_or(&[][..], Vec::as_slice);
        let entries = merged(own, &self.every).filter_map(|n| self.found.entries.get(n as usize).copied()).collect();
        let Listed { definitions, hashes, passed } = match self.definitions.of.get(&owner.0) {
            Some(own) => self.listed(&self.merged(own, &self.definitions.every)),
            None => self.for_every.get_or_init(|| self.listed(&self.definitions.every)).clone(),
        };
        PieceFound {
            entries,
            pages: self.pages_of(owner),
            definitions,
            hashes,
            passed,
            wires: self.found.wires,
            bundles: Arc::clone(&self.found.bundles),
            lost: Arc::clone(&self.found.lost),
            partial: self.found.partial,
            check: Arc::clone(&self.found.check),
            logged: Arc::clone(&self.found.logged),
        }
    }

    /// The pages a reader of `owner`'s tracks takes: its own, those of their ids that name no one run among them in their
    /// order, and the others of no one run as filed.
    fn pages_of(&self, owner: OwnerId) -> super::chunk_list::PagesFound {
        let all = &self.found.pages;
        let mut at = self.pages.of.get(&owner.0).cloned().unwrap_or_default();
        let id = |n: &u32| all.pages.get(*n as usize).map(|p| p.track_id.get());
        let ids: BTreeSet<u64> = at.iter().filter_map(id).collect();
        at.extend(ids.iter().filter_map(|id| self.shared_at.get(id)).flatten());
        at.sort_unstable();
        super::chunk_list::PagesFound {
            pages: at.iter().filter_map(|n| all.pages.get(*n as usize).copied()).collect(),
            stretches: ids.iter().filter_map(|id| Some((*id, all.stretches.get(id)?.clone()))).collect(),
            puts: self.puts.taken(owner, &all.puts),
            shared: Arc::clone(&self.shared_pages),
        }
    }

    /// Its definitions at the positions `of`.
    fn listed(&self, of: &[u32]) -> Listed {
        Listed {
            definitions: listed(of, &self.found.definitions),
            hashes: listed(of, &self.found.hashes),
            passed: listed(of, &self.found.passed),
        }
    }

    /// File the pages that name no one run by track id, as every reader of one of them takes them.
    fn share_pages(&mut self) {
        let all = &self.found.pages;
        self.shared_at = BTreeMap::new();
        for n in &self.pages.every {
            if let Some(page) = all.pages.get(*n as usize) {
                self.shared_at.entry(page.track_id.get()).or_default().push(*n);
            }
        }
        let list = |(id, at): (&u64, &Vec<u32>)| {
            let pages = at.iter().filter_map(|n| all.pages.get(*n as usize).copied()).collect();
            (*id, super::chunk_list::TrackPages::of(pages, all.stretches.get(id).cloned()))
        };
        self.shared_pages = Arc::new(self.shared_at.iter().map(list).collect());
    }

    /// The entries a reader of the project's entries takes, in file order: those of the blocks that hold definitions or
    /// entries, or whose owner can't be told, and every state record's, whose block is not read for a put.
    fn shared_entries(&self) -> impl Iterator<Item = &IndexEntry> {
        let mut shared = merged(&self.every, &self.shared).peekable();
        self.found.entries.iter().zip(0u32..).filter_map(move |(e, n)| {
            let is_shared = shared.next_if_eq(&n).is_some();
            (is_shared || e.track_id == STATE_TRACK_ID).then_some(e)
        })
    }

    /// The entries of the blocks that hold nothing but data of the tracks of `owners`, by their places.
    fn alone(&self, owners: &BTreeSet<[u8; 32]>) -> BTreeSet<u32> {
        let others = self.by_owner.iter().filter(|(owner, _)| !owners.contains(*owner));
        let of_others: BTreeSet<u32> = others.flat_map(|(_, of)| of).copied().collect();
        let own = owners.iter().filter_map(|o| self.by_owner.get(o)).flatten();
        let alone = own.filter(|n| !of_others.contains(n) && self.shared.binary_search(n).is_err());
        alone.copied().collect()
    }

    /// The bytes of the blocks that hold nothing but data of the tracks of `owners`, `read` giving the entries of a page:
    /// their chunks, the summaries over them, and blocks of their records alone; with their definitions.
    fn bytes_of(
        &self,
        owners: &BTreeSet<[u8; 32]>,
        read: impl Fn(&ww_tape::IndexPage) -> Result<Arc<[IndexEntry]>, ReadError<FsError>>,
    ) -> Result<u64, StoreError> {
        // a copy writes a block of definitions anew without theirs
        let defined = owners.iter().filter_map(|o| self.definitions.of.get(o)).flatten();
        let defined = defined.filter_map(|n| self.found.definitions.get(*n as usize)).map(|d| d.len() as u64);
        let (mut bytes, mut last) = (defined.fold(0, u64::saturating_add), None);
        for e in self.alone(owners).into_iter().filter_map(|n| self.found.entries.get(n as usize)) {
            // a block of state records has an entry per record
            if last.replace(e.offset) != Some(e.offset) {
                bytes = bytes.saturating_add(u64::from(e.len));
            }
        }
        for n in owners.iter().filter_map(|o| self.pages.of.get(o)).flatten() {
            let Some(page) = self.found.pages.pages.get(*n as usize) else {
                continue;
            };
            match read(page) {
                Ok(entries) => bytes = entries.iter().fold(bytes, |sum, e| sum.saturating_add(u64::from(e.len))),
                Err(ReadError::Source(e)) => return Err(source_err(e)),
                Err(_) => {}
            }
        }
        Ok(bytes)
    }

    /// [ProjectIndex::index_lacking] of this piece `info`, `read` giving the entries of a page.
    fn index_lacking(
        &self,
        (info, policy): (&PieceInfo, &ww_tape::IndexPolicy),
        owners: &BTreeSet<[u8; 32]>,
        read: impl Fn(&ww_tape::IndexPage) -> Result<Arc<[IndexEntry]>, ReadError<FsError>>,
    ) -> Result<u64, StoreError> {
        let (mut lists, mut blocks, mut rows) = (BTreeSet::new(), BTreeMap::new(), 0_usize);
        let mut add = |e: &IndexEntry, stays: bool| {
            blocks.insert(e.offset, u64::from(e.len));
            if stays {
                lists.insert((e.track_id, e.number, e.list()));
                rows += 1;
            }
        };
        let alone = self.alone(owners);
        for (e, n) in self.found.entries.iter().zip(0..) {
            add(e, !alone.contains(&n));
        }
        let own: BTreeSet<u32> = owners.iter().filter_map(|o| self.pages.of.get(o)).flatten().copied().collect();
        let pages = self.found.pages.pages.iter().zip(0..).map(|(page, n)| (page, !own.contains(&n)));
        for (page, stays) in pages.chain(self.found.pages.puts.iter().map(|page| (page, true))) {
            read(page).map_err(read_err)?.iter().for_each(|e| add(e, stays));
        }
        // a list ends in a page of its own, whatever its length
        let pages = rows / usize::try_from(policy.page_entries.get()).map_or(1, |n| n.max(1)) + lists.len();
        let of_lists = lists.len().saturating_mul(ww_tape::index::LIST_LEN + ww_tape::index::STRETCH_LEN);
        let of_rows = rows.saturating_mul(ww_tape::index::ENTRY_LEN);
        let index = of_rows.saturating_add(of_lists).saturating_add(pages.saturating_mul(ww_tape::index::PAGE_LEN)) as u64;
        let span = info.end.saturating_sub(info.start);
        let listed = blocks.values().fold(0, |sum: u64, len| sum.saturating_add(*len));
        Ok(index.saturating_sub(span.saturating_sub(listed)))
    }

    /// About how many bytes it holds: its definitions and its entries.
    fn count_bytes(&self) -> usize {
        let definitions: usize = self.found.definitions.iter().map(|d| d.len()).sum();
        // those of no one run are held once more, by track id
        let pages = self.found.pages.pages.len() + self.found.pages.puts.len() + self.pages.every.len();
        let logged: usize = self.found.logged.values().map(|s| LOGGED_BLOCK_BYTES + s.len() * size_of::<LogStep>()).sum();
        definitions + logged + self.found.entries.len() * size_of::<IndexEntry>() + pages * size_of::<ww_tape::IndexPage>()
    }

    /// File the definitions and the pages of puts of a piece `piece` owns, by the owners `numbers` gives the file's
    /// track and clock numbers.
    fn file_shared(&mut self, piece: Option<OwnerId>, numbers: &Numbers) {
        for (n, passed) in self.found.passed.iter().enumerate() {
            self.definitions.put(n, whose_definition(passed.as_ref(), numbers, piece));
        }
        self.clocks_for_every = self.definitions.every.iter().copied().filter(|n| self.is_of_clocks(*n as usize)).collect();
        self.logs = Vec::new();
        // a number this piece doesn't define may be one a reader holds from the piece before
        let (tracks, ids) = (std::mem::take(&mut self.tracks), std::mem::take(&mut self.ids));
        let of_number = |n: u32| tracks.get(n).and_then(|_| numbers.tracks.get(n)).unwrap_or(Whose::Every);
        for (n, page) in self.found.pages.pages.iter().enumerate() {
            let whose = match page.row.number {
                Some(number) => of_number(number),
                // a page of several tracks of one identity: runs of one producer
                None => ids.get(&page.track_id.get()).copied().unwrap_or(Whose::Every),
            };
            self.pages.put(n, whose);
        }
        for (n, page) in self.found.pages.puts.iter().enumerate() {
            self.puts.put(n, of_number(page.key.state_track));
        }
        self.share_pages();
        self.bytes = self.count_bytes();
    }

    /// Whether the definition at `n`, one every reader takes, may say something of clocks.
    fn is_of_clocks(&self, n: usize) -> bool {
        let (passed, item) = (self.found.passed.get(n), self.found.definitions.get(n));
        matches!(passed, Some(Some(_))) || item.is_some_and(|item| says_of_clocks(item))
    }
}

/// Those of `list` at the positions `of`.
fn listed<T: Clone>(of: &[u32], list: &[T]) -> Arc<Vec<T>> {
    Arc::new(of.iter().filter_map(|n| list.get(*n as usize).cloned()).collect())
}

/// Whose a definition is that is `passed` to a reader of another owner's tracks, in a piece `piece` owns, by the owners
/// `numbers` gives the file's track and clock numbers.
fn whose_definition(passed: Option<&Passed>, numbers: &Numbers, piece: Option<OwnerId>) -> Whose {
    let of_clock = |n: u32| numbers.clocks.get(n).unwrap_or(Whose::Every);
    match passed {
        None => Whose::Every,
        Some(Passed::Run { run, .. }) => Whose::Of(run.to_tape().0),
        Some(Passed::Clock { number, .. }) => of_clock(*number),
        // a map between the clocks of two owners is nobody's: every reader passes it over
        Some(Passed::Map { from, to }) => {
            let whose = of_clock(*from);
            if whose == of_clock(*to) { whose } else { Whose::Every }
        }
        Some(Passed::Track { owner, number, entry, .. }) => match numbers.tracks.get(*number) {
            Some(Whose::Every) => Whose::Every,
            _ => whose_track(*owner, (*number, *entry), piece),
        },
    }
}

/// Whether `d`, what is known of a run, leaves out a track with a stream file of its own ([ProjectIndex::take_beside]).
pub(crate) fn lacks_streams(d: &Described) -> bool {
    streams_of(d).into_iter().any(|t| d.track_by_id(t).is_none())
}

/// The tracks that the manifest of `d` says have stream files of their own.
fn streams_of(d: &Described) -> Vec<TrackId> {
    let stream = |c: &ChainRef| if let ChainRef::Stream(t) = c { Some(*t) } else { None };
    d.manifest.keys().filter_map(stream).collect()
}

/// Whether definition `record`, one of no single owner, may give a reader a clock: a clock or a map, or a declaration of
/// some. One that does not decode may.
fn says_of_clocks(record: &[u8]) -> bool {
    match DescribeOwned::from_ww_bytes_owned(record) {
        Ok(DescribeOwned::Clock(_) | DescribeOwned::Map(_)) | Err(_) => true,
        Ok(DescribeOwned::Item(item)) => matches!(item_of(&item), ItemOf::Declared(_)),
        Ok(_) => false,
    }
}

/// Whose a track definition naming `owner` (zeros for the piece's) is, of number `number` and an entry track's when
/// `entry`, in a piece `piece` owns.
fn whose_track(owner: [u8; 32], (number, entry): (u32, bool), piece: Option<OwnerId>) -> Whose {
    if number == crate::livelog::LIVE_LOG_TRACK || entry {
        Whose::Nobody
    } else if owner != [0; 32] {
        Whose::Of(owner)
    } else {
        // the piece's own tracks are its owner's: a run's in its own piece, nobody's in the project's
        piece.map_or(Whose::Nobody, |p| Whose::Of(p.0))
    }
}

/// Set what the definitions of `found` are to every reader, each decoded once for all of it; the tracks they define, in
/// order. One that does not decode is every reader's and says nothing.
fn classify(found: &mut PieceFound) -> Vec<Defined> {
    let mut passed = Vec::with_capacity(found.definitions.len());
    let (mut wires, mut bundles, mut defined) = (Wires::default(), Bundles::new(), Vec::new());
    for (item, hash) in found.definitions.iter().zip(found.hashes.iter()) {
        let Ok(d) = DescribeOwned::from_ww_bytes_owned(item) else {
            passed.push(None);
            continue;
        };
        passed.push(Passed::of_decoded(&d));
        wires.take(&d);
        defined.extend(tracks_defined_by(&d));
        if let DescribeOwned::Bundle { hash: name, bytes } = d {
            bundles.insert(*hash, (name, Arc::from(bytes.as_slice())));
        }
    }
    found.passed = Arc::new(passed);
    found.wires = wires;
    found.bundles = Arc::new(bundles);
    defined
}

/// What the live log's records of each track of `defined` are, by its number; None for a track it holds none of, and where
/// two definitions of the number differ.
fn logs_of(defined: &[Defined]) -> BTreeMap<u32, Option<Logged>> {
    let mut logs = BTreeMap::from([(LIVE_LOG_TRACK, Some(Logged::Marks))]);
    for t in defined {
        let known = logs.entry(t.number).or_insert(t.logged);
        if *known != t.logged {
            *known = None;
        }
    }
    logs
}

/// Piece `info` of `src` as `found` lists it, its definitions classified and its entries filed by owner. Its tracks'
/// numbers go to `numbers`; [Filed::file_shared] files the rest by them.
fn file<S: ByteSource + ?Sized>(src: &S, info: &PieceInfo, mut found: PieceFound, numbers: &mut Numbers) -> Result<Filed, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let defined = classify(&mut found);
    file_defined(src, info, (found, &defined), numbers)
}

/// [file] of a piece whose definitions are classified and define the tracks `defined`.
fn file_defined<S: ByteSource + ?Sized>(
    src: &S,
    info: &PieceInfo,
    (found, defined): (PieceFound, &[Defined]),
    numbers: &mut Numbers,
) -> Result<Filed, StoreError>
where
    S::Error: core::fmt::Debug + Send + Sync + 'static,
{
    let logs = logs_of(defined);
    let piece = piece_owner(info);
    // whose each track number is, by the definitions in force at the piece's end, as a reader holds them
    let mut tracks = Owners::default();
    let mut logged_tracks = Vec::new();
    // and each track id's, every reader's where two definitions name other owners
    let mut ids: BTreeMap<u64, Whose> = BTreeMap::new();
    for passed in found.passed.iter().flatten() {
        if let Passed::Clock { owner, number } = *passed {
            numbers.clocks.note(number, Whose::Of(owner));
        }
    }
    for t in defined {
        let whose = whose_track(t.owner, (t.number, t.entry), piece);
        tracks.set(t.number, whose);
        numbers.tracks.note(t.number, whose);
        logged_tracks.extend(t.logged.map(|logged| (whose, t.number, logged)));
        let known = ids.entry(t.id.0).or_insert(whose);
        if *known != whose {
            *known = Whose::Every;
        }
    }
    let mut filed = Filed {
        found,
        tracks: Owners::default(),
        ids,
        logs: logged_tracks,
        has_unstepped: false,
        by_owner: BTreeMap::new(),
        every: Vec::new(),
        shared: Vec::new(),
        definitions: ByOwner::default(),
        pages: ByOwner::default(),
        puts: ByOwner::default(),
        shared_at: BTreeMap::new(),
        shared_pages: Arc::default(),
        for_every: std::sync::OnceLock::new(),
        clocks_for_every: Vec::new(),
        slots: None,
        bytes: 0,
    };
    filed.file_entries(0, (&tracks, &logs), |e, buf| {
        buf.resize(e.len as usize, 0);
        src.read_at(info.start + e.offset, buf).map_err(source_err)
    })?;
    filed.tracks = tracks;
    Ok(filed)
}

impl Filed {
    /// File the entries from position `from` on by the owners `tracks` gives the piece's track numbers and what `logs` says
    /// their live log's records are, `read` giving the bytes of an entry's block.
    fn file_entries(
        &mut self,
        from: usize,
        (tracks, logs): (&Owners, &BTreeMap<u32, Option<Logged>>),
        mut read: impl FnMut(&IndexEntry, &mut Vec<u8>) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let of_track = |number: u32| tracks.get(number).unwrap_or(Whose::Every);
        let Self { found, by_owner, every, shared, has_unstepped, .. } = self;
        let PieceFound { entries, lost, logged, .. } = found;
        let logged = Arc::make_mut(logged);
        let mut put = |n: usize, whose: &[Whose]| {
            let n = u32::try_from(n).unwrap_or(u32::MAX);
            if whose.contains(&Whose::Every) {
                every.push(n);
                return;
            }
            for w in whose {
                if let Whose::Of(o) = w {
                    let list = by_owner.entry(*o).or_default();
                    if list.last() != Some(&n) {
                        list.push(n);
                    }
                }
            }
        };
        let mut buf = Vec::new();
        let mut n = from;
        while let Some(e) = entries.get(n) {
            match e.kind {
                BlockKind::Events | BlockKind::Series | BlockKind::Levels | BlockKind::Summary => {
                    put(n, &[of_track(e.number)]);
                    n += 1;
                }
                BlockKind::Records | BlockKind::KeyedPuts => {
                    // a block of state records has an entry per record: the block's entries go together
                    let end = n + entries
                        .get(n..)
                        .unwrap_or_default()
                        .iter()
                        .take_while(|x| x.offset == e.offset && x.kind == e.kind)
                        .count();
                    let (whose, is_shared) = match entries.get(n..end) {
                        Some(listed) if e.track_id == STATE_TRACK_ID && !lost.contains(&e.offset) => state_owners(listed, &of_track),
                        _ => {
                            let owners = if lost.contains(&e.offset) {
                                BlockOwners::every()
                            } else {
                                read(e, &mut buf)?;
                                block_owners(&buf, (&of_track, logs))
                            };
                            *has_unstepped |= owners.steps.is_none() && owners.is_logged;
                            if let Some(steps) = owners.steps {
                                logged.insert(e.offset, steps);
                            }
                            (owners.whose, owners.shared)
                        }
                    };
                    for m in n..end {
                        put(m, &whose);
                        if is_shared {
                            shared.push(u32::try_from(m).unwrap_or(u32::MAX));
                        }
                    }
                    n = end;
                }
                // of no writer of this crate: every reader tells it as lost
                BlockKind::CodedRecords => {
                    put(n, &[Whose::Every]);
                    shared.push(u32::try_from(n).unwrap_or(u32::MAX));
                    n += 1;
                }
                // definitions are taken from the lookup, a piece head or close from the piece: no reader reads it here
                BlockKind::Parity
                | BlockKind::Index
                | BlockKind::Close
                | BlockKind::Tail
                | BlockKind::PieceHead
                | BlockKind::AppendHead
                | BlockKind::CloseSummary
                | BlockKind::TileSummary
                | BlockKind::Other(_) => n += 1,
            }
        }
        Ok(())
    }
}

/// Whose the records of the block of records `bytes` are: the owners of their tracks, or every reader where the block
/// doesn't read or holds a record of a track no definition names.
fn block_owners(bytes: &[u8], (of_track, logs): (&impl Fn(u32) -> Whose, &BTreeMap<u32, Option<Logged>>)) -> BlockOwners {
    let every = BlockOwners::every();
    let Ok(block) = Block::read(bytes) else {
        return every;
    };
    let mut decoded = Vec::new();
    let Ok(block) = block.decode(&mut decoded) else {
        return every;
    };
    let mut whose = Vec::new();
    let mut shared = false;
    let mut steps = Some(LogSteps::default());
    let mut is_logged = false;
    for r in block.records() {
        let Ok(r) = r else { return every };
        match r.track {
            RecordTrack::Data(track) => {
                is_logged |= logs.get(&track.get()).copied().flatten().is_some();
                match (&mut steps, logs.get(&track.get()).copied().flatten()) {
                    // a record without a tick is no item to any reader
                    (Some(_), _) if r.at.is_none() => {}
                    (Some(s), Some(logged)) => s.push(track.get(), logged, r.item),
                    _ => steps = None,
                }
                let w = of_track(track.get());
                shared |= w == Whose::Nobody;
                if !whose.contains(&w) {
                    whose.push(w);
                }
            }
            RecordTrack::Definitions => shared = true,
        }
    }
    let steps = steps.map(LogSteps::into_steps);
    BlockOwners { whose, shared, steps, is_logged }
}

/// What [block_owners] tells of a block of records.
struct BlockOwners {
    whose: Vec<Whose>,
    /// Whether it holds a definition, or a record of a track no run's reader takes (an entry)
    shared: bool,
    /// What its records did to the live log; None for a block that doesn't read or holds a record of another kind
    steps: Option<Box<[LogStep]>>,
    /// Whether it holds a record of a live log
    is_logged: bool,
}

impl BlockOwners {
    /// What is told of a block that doesn't read: every reader takes it, and says so.
    fn every() -> Self {
        Self {
            whose: vec![Whose::Every],
            shared: true,
            steps: None,
            is_logged: false,
        }
    }
}

/// Whose the records of a block of state records are, by its index entries `listed`, one per record, as
/// [block_owners] tells them: a block of puts is never read to file it.
fn state_owners(listed: &[IndexEntry], of_track: &impl Fn(u32) -> Whose) -> (Vec<Whose>, bool) {
    let mut whose = Vec::new();
    let mut shared = false;
    for e in listed {
        let Some(s) = e.state() else {
            return (vec![Whose::Every], true);
        };
        match s.slot {
            Slot::State { track } | Slot::Keyed { track, .. } => {
                let w = of_track(track.get());
                shared |= w == Whose::Nobody;
                if !whose.contains(&w) {
                    whose.push(w);
                }
            }
            _ => shared = true,
        }
    }
    (whose, shared)
}

/// Project indexes by the piece file each was read of, the most recently used last.
type Kept = VecDeque<(PieceId, KeptIndex)>;

/// An index the process keeps.
#[derive(Debug)]
struct KeptIndex {
    index: Arc<ProjectIndex>,
    /// About how many bytes it holds
    bytes: usize,
}

/// The indexes let go past the bounds that somebody may hold still: found again they take no more memory.
type LetGo = Vec<(PieceId, Weak<ProjectIndex>)>;

/// The indexes the process keeps, and those it let go.
#[derive(Debug, Default)]
struct Indexes {
    kept: Kept,
    let_go: LetGo,
}

/// The indexes the process keeps.
// spirit-level: allow(static-interior-mutability) a project file's index is shared by every store and reader of it in the process, as its verdicts are
static KEPT: LazyLock<Mutex<Indexes>> = LazyLock::new(|| Mutex::new(Marks::On.lock("project_indexes"), Indexes::default()));

/// The index of the project file whose open piece file is `id`, opened by `file` when it is to be read: kept when the process
/// read the same bytes before, whether a writer wrote them then or not, else the file's older index
/// [read on](ProjectIndex::read_on), else read anew. It is kept in place of the older, unless a newer one is kept. A reader
/// holds the index it took as long as it lives.
///
/// Read on is only the index of a file that `grows`, one a project open here writes or follows. An opening reads the file
/// anew: while nobody had it open its bytes may have been written over, which an index read on would not tell.
pub(crate) fn kept(
    id: &PieceId,
    grows: bool,
    file: impl FnOnce() -> Result<Arc<PieceFile>, StoreError>,
) -> Result<Arc<ProjectIndex>, StoreError> {
    let older = {
        let mut kept = KEPT.held("no panic holds the project indexes");
        if let Some(index) = same_bytes(&mut kept, id) {
            return Ok(index);
        }
        // taken out: an index nobody else holds goes on in place
        let older = kept.kept.iter().position(|(k, _)| grows && k.grew_to(id));
        older.and_then(|at| kept.kept.remove(at)).map(|(_, k)| k.index)
    };
    // read with no lock held: another file's readers go on meanwhile
    let index = whole(|| {
        let file = file()?;
        if let Some(older) = older.filter(|_| file.is_here())
            && let Some(index) = Arc::unwrap_or_clone(older).read_on(&*file)?
        {
            return Ok(index);
        }
        ProjectIndex::read_file(&file)
    })?;
    Ok(keep(id, index))
}

/// [kept], an index of other bytes read anew by `read`.
pub(crate) fn kept_by(
    id: &PieceId,
    file: impl FnOnce() -> Result<Arc<PieceFile>, StoreError>,
    read: impl FnOnce(&Arc<PieceFile>) -> Result<ProjectIndex, StoreError>,
) -> Result<Arc<ProjectIndex>, StoreError> {
    if let Some(index) = same_bytes(&mut KEPT.held("no panic holds the project indexes"), id) {
        return Ok(index);
    }
    Ok(keep(id, whole(|| read(&file()?))?))
}

/// The index kept of the same bytes as `id`'s, now the last used.
fn same_bytes(indexes: &mut Indexes, id: &PieceId) -> Option<Arc<ProjectIndex>> {
    let kept = &mut indexes.kept;
    let Some(at) = kept.iter().position(|(k, _)| k.same_bytes(id)) else {
        // not kept again: whoever holds it does
        return indexes.let_go.iter().find(|(k, _)| k.same_bytes(id)).and_then(|(_, index)| index.upgrade());
    };
    let hit = kept.remove(at)?;
    let index = Arc::clone(&hit.1.index);
    kept.push_back(hit);
    Some(index)
}

/// Keep `index` of the file `id` in place of an older one of it, unless a newer one is kept.
fn keep(id: &PieceId, index: ProjectIndex) -> Arc<ProjectIndex> {
    let index = Arc::new(index);
    let bytes = index.bytes();
    let mut kept = KEPT.held("no panic holds the project indexes");
    // an older index of a file serves no later reader, whoever looked at the file: the newest is kept alone
    let newer = kept.kept.iter().any(|(k, _)| k.same_bytes(id) || (k.same_file(id) && k.newer_than(id)));
    if !newer {
        kept.kept.retain(|(k, _)| !k.same_file(id));
        kept.let_go.retain(|(k, _)| !k.same_file(id));
        let index = Arc::clone(&index);
        kept.kept.push_back((id.clone(), KeptIndex { index, bytes }));
    }
    drop_past_max(&mut kept);
    index
}

/// Count what the kept index `index` holds again: it took more in.
fn count_again(index: &Arc<ProjectIndex>) {
    let bytes = index.bytes();
    let mut kept = KEPT.held("no panic holds the project indexes");
    if let Some((_, k)) = kept.kept.iter_mut().find(|(_, k)| Arc::ptr_eq(&k.index, index)) {
        k.bytes = bytes;
        drop_past_max(&mut kept);
    }
}

/// Let the least recently used indexes go past [PROJECT_INDEXES_MAX] and [PROJECT_INDEXES_BYTES_MAX].
fn drop_past_max(Indexes { kept, let_go }: &mut Indexes) {
    let mut bytes: usize = kept.iter().map(|(_, k)| k.bytes).sum();
    while kept.len() > PROJECT_INDEXES_MAX || (kept.len() > PROJECT_INDEXES_KEPT && bytes > PROJECT_INDEXES_BYTES_MAX) {
        let Some((id, gone)) = kept.pop_front() else { break };
        bytes -= gone.bytes;
        let_go.push((id, Arc::downgrade(&gone.index)));
    }
    let_go.retain(|(_, index)| index.strong_count() > 0);
}

/// The index of every piece of the project folder at `path`, for a question to each of its runs: held until the last is
/// answered, none is read again for the next, whatever the process keeps. None of a project in one file, whose index is kept.
pub(crate) fn of_folder(path: &std::path::Path, open: &Arc<OpenFiles>, newest: bool) -> Vec<Option<Arc<ProjectIndex>>> {
    if !open.through().is_dir(path) {
        return Vec::new();
    }
    // a folder that doesn't list is what each run's own opening says
    crate::sources::FolderChain::new(path.to_path_buf(), Arc::clone(open), None)
        .map(|pieces| indexes_of(&crate::sources::ProjectPieces::Folder(pieces), newest))
        .unwrap_or_default()
}

/// The index of the project file at `path` as a reader of its runs takes it now, `newest` as of this moment; None where
/// opening a run is to say why it does not read.
pub(crate) fn index_at(path: &std::path::Path, open: &Arc<OpenFiles>, newest: bool) -> Option<Arc<ProjectIndex>> {
    // a file kept open that a compact of another process renamed a new one over is let go
    open.look(path, newest)?;
    let files = PieceFiles::pinned(path.to_path_buf(), Arc::clone(open)).ok()?;
    let id = files.pinned_id(newest)?;
    kept(&id, newest, || files.open(0)).ok()
}

/// The index of each source held of `sources` that is a piece file, as the process holds it or reads it
/// now; None for one that isn't, or that a reader is to read itself and say why it doesn't read.
pub(crate) fn indexes_of(sources: &impl PieceSources, newest: bool) -> Vec<Option<Arc<ProjectIndex>>> {
    let index = |i: usize| {
        let file = sources.file(i)?;
        kept(&file.id_now(sources.path(i)?, newest)?, newest, || Ok(Arc::clone(&file))).ok()
    };
    sources.held().into_iter().flatten().map(index).collect()
}

#[cfg(test)]
mod logged_tests;
#[cfg(test)]
mod read_on_tests;
#[cfg(test)]
mod tests {
    use super::*;

    /// The index of the project file at `path` as a store open to read takes it, and the file's look then.
    fn index_now(path: &std::path::Path) -> PieceId {
        let files = PieceFiles::pinned(path.to_path_buf(), crate::sources::default_open_files()).expect("pinned");
        let id = files.pinned_id(false).expect("the file's look");
        kept_by(&id, || files.open(0), |file| ProjectIndex::read(&**file)).expect("the index");
        id
    }

    /// The record of a run of these tests.
    pub(super) fn record() -> eventfull_core::RunRecordOwned {
        eventfull_core::RunRecordOwned {
            producer: eventfull_core::ProducerOwned {
                id: "grow".into(),
                version: ww_version::FullVersionOwned::new("eventfull_store".into(), ww_version::VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
            covers_parts: Vec::new(),
        }
    }

    /// A reader that doesn't write the file it reads keeps one index of it as it grows: the newest.
    #[test]
    fn the_index_of_a_grown_file_takes_the_place_of_the_older() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let project = crate::ProjectFile::create(&path, crate::ProjectOptions::deterministic()).expect("created");
        project.flush().expect("flush");
        let first = index_now(&path);
        let mut w = crate::RunWriter::begin_in(&project, &record(), crate::RunOptions::deterministic()).expect("run");
        w.close(crate::CloseAs::Closed).expect("closed");
        project.flush().expect("flush");
        let second = index_now(&path);
        assert!(!second.same_bytes(&first), "the file grew");
        let kept: Vec<PieceId> = KEPT.held("no panic holds the project indexes").kept.iter().map(|(k, _)| k.clone()).collect();
        let of_file: Vec<&PieceId> = kept.iter().filter(|k| k.same_file(&second)).collect();
        assert_eq!(of_file.len(), 1, "one index of the file is kept");
        assert!(of_file.iter().all(|k| k.same_bytes(&second)), "the newest");
        index_now(&path);
        drop(project);
    }

    /// A folder whose indexes are more than the process keeps is read once for all its runs: those held are found again, and
    /// none is once nobody holds it.
    #[test]
    fn an_index_let_go_is_found_while_somebody_holds_it() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p");
        let options = crate::ProjectOptions {
            layout: crate::ProjectLayout::Pieces,
            ..crate::ProjectOptions::deterministic()
        };
        let project = crate::ProjectFile::create(&path, options).expect("created");
        for _ in 0..3 {
            project.cut().expect("cut");
        }
        project.close().expect("closed");
        let open = crate::sources::default_open_files();
        let held = of_folder(&path, &open, false);
        assert_eq!(held.iter().flatten().count(), 4);
        // as other files past the bounds do
        let let_all_go = || {
            let indexes = &mut *KEPT.held("no panic holds the project indexes");
            for (_, k) in &mut indexes.kept {
                k.bytes = PROJECT_INDEXES_BYTES_MAX;
            }
            let first = indexes.kept.front().map(|(id, k)| (id.clone(), Arc::clone(&k.index))).expect("kept");
            for _ in 0..PROJECT_INDEXES_KEPT {
                let index = KeptIndex {
                    index: Arc::new(ProjectIndex::clone(&first.1)),
                    bytes: PROJECT_INDEXES_BYTES_MAX,
                };
                indexes.kept.push_back((first.0.clone(), index));
            }
            drop_past_max(indexes);
            indexes.kept.clear();
        };
        let_all_go();
        let again = of_folder(&path, &open, false);
        let same = |a: &Option<Arc<ProjectIndex>>, b: &Option<Arc<ProjectIndex>>| {
            a.as_ref().zip(b.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
        };
        assert!(held.iter().zip(&again).all(|(a, b)| same(a, b)), "none is read again");
        drop((held, again));
        let mut indexes = KEPT.held("no panic holds the project indexes");
        drop_past_max(&mut indexes);
        assert_eq!(indexes.let_go.len(), 0, "nothing is kept of them");
    }

    /// What pass one finds of a piece whose only definitions are `tracks`, each a number and an owner.
    fn found_of(tracks: &[(u32, OwnerId)]) -> PieceFound {
        let definitions: Vec<Arc<[u8]>> = tracks
            .iter()
            .map(|(number, owner)| {
                let name = format!("t{number}");
                let track = ww_tape::TrackDefOwned {
                    owner: owner.0,
                    ..crate::describe::store_track(*number, 1, &name, "Entry")
                };
                ww_tape::DescribeOwned::Track(track).to_ww_bytes_owned().expect("a definition").into()
            })
            .collect();
        PieceFound {
            entries: Vec::new(),
            pages: crate::read::chunk_list::PagesFound::default(),
            hashes: Arc::new(definitions.iter().map(|d| ww_tape::ItemHash::of(d)).collect()),
            definitions: Arc::new(definitions),
            passed: Arc::default(),
            wires: Wires::default(),
            bundles: Arc::default(),
            lost: Arc::from([]),
            partial: false,
            check: Arc::default(),
            logged: Arc::default(),
        }
    }

    /// The numbers of the tracks a reader of `owner`'s holds after each of `founds`, taken as an open takes a piece.
    fn held(owner: OwnerId, info: &PieceInfo, founds: &[PieceFound]) -> Vec<Vec<u32>> {
        let mut described = Described::of(crate::TrackOwner::Of(owner));
        let (mut records, mut entries, mut damage) = (BTreeMap::new(), Vec::new(), Vec::new());
        let (mut log, mut puts) = (crate::livelog::LogReader::default(), crate::read::state_puts::StatePuts::default());
        let mut known: Arc<[ww_tape::ItemHash]> = Arc::from([]);
        let mut out = Vec::new();
        for (piece, found) in founds.iter().enumerate() {
            let into = crate::read::Taken {
                described: &mut described,
                records: &mut records,
                entries: &mut entries,
                log: &mut log,
                damage: &mut damage,
                stretches: &mut Vec::new(),
                puts: (&mut puts, piece),
                known: &known,
            };
            let taken = crate::read::index_piece(&[][..], 0, info, found, into, |_| {}).expect("taken");
            known = taken;
            out.push(described.tracks.keys().copied().collect());
        }
        out
    }

    /// A reader lets its track go where a later piece gives the track's number to another owner, and takes it again
    /// where a piece gives it back: the definitions it is given say so, as the whole piece's do.
    #[test]
    fn a_track_number_another_run_took_is_no_longer_the_first_runs() {
        const A: OwnerId = OwnerId([0xa1; 32]);
        const B: OwnerId = OwnerId([0xb2; 32]);
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let project = crate::ProjectFile::create(&path, crate::ProjectOptions::deterministic()).expect("created");
        project.close().expect("closed");
        let read = ProjectIndex::read(&std::fs::read(&path).expect("the file")[..]).expect("the index");
        let info = read.infos.first().expect("a piece").clone();
        let pieces = || {
            [
                found_of(&[(5, A), (6, A), (7, B)]),
                found_of(&[(5, B), (6, A), (7, B)]),
                found_of(&[(5, A), (6, A), (7, B)]),
            ]
        };

        let mut numbers = Numbers::default();
        let mut filed: Vec<Filed> = pieces().into_iter().map(|f| file(&[][..], &info, f, &mut numbers).expect("filed")).collect();
        for f in &mut filed {
            f.file_shared(piece_owner(&info), &numbers);
        }
        let index = ProjectIndex {
            in_order: false,
            infos: Arc::new(vec![info.clone(); 3]),
            len: read.len,
            damage: Vec::new(),
            stretches: Vec::new(),
            pieces: filed.into_iter().map(Some).collect(),
            from: WalkStart::LetGo,
            pages: Arc::default(),
            is_tail: false,
            is_word_taken: false,
            start: None,
            untold: BTreeSet::new(),
            whole: std::sync::OnceLock::new(),
            going: None,
        };
        for (owner, expected) in [(A, [vec![5, 6], vec![6], vec![5, 6]]), (B, [vec![7], vec![5, 7], vec![7]])] {
            let (_, _, given) = index.of(owner);
            let given: Vec<PieceFound> = given.into_iter().map(|f| f.expect("a piece")).collect();
            assert_eq!(held(owner, &info, &pieces()), expected, "{owner:?}: given every definition");
            assert_eq!(held(owner, &info, &given), expected, "{owner:?}: given its part");
        }
        let (_, _, given) = index.of(B);
        let first = given.into_iter().flatten().next().expect("the first piece");
        assert_eq!(first.definitions.len(), 2, "not the track that is only the other run's");
    }

    /// A project of two pieces with a run on a clock, written to `path`; the run.
    fn clocked(path: &std::path::Path) -> OwnerId {
        use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
        let project = crate::ProjectFile::create(path, crate::ProjectOptions::deterministic()).expect("created");
        let mut w = crate::RunWriter::begin_in(&project, &record(), crate::RunOptions::deterministic()).expect("run");
        let rate = Rate::new(ww_tape::Magnitude::pow10(9));
        let clock = Clock::with_tick_resolution(ClockKey(7), ClockOrigin::Boot, rate, "c".into()).expect("a clock");
        let clock = w.add_clock(&clock).expect("defined");
        w.add_events_track(&crate::describe::store_track(1, clock, "t", "Entry")).expect("added");
        project.cut().expect("cut");
        let run = w.id().to_tape();
        w.close(crate::CloseAs::Closed).expect("closed");
        project.close().expect("closed");
        run
    }

    /// The index of a file of this PC keeps no start of a walk. Read once a follow asks, from a file written on since, it is
    /// the start that an index read with it kept.
    #[test]
    fn the_start_of_a_walk_is_read_when_a_follow_asks() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        clocked(&path);
        let kept = ProjectIndex::read(&std::fs::read(&path).expect("the file")[..]).expect("the index");
        let WalkStart::Read(Some(want)) = &kept.from else {
            panic!("no start is kept: {:?}", kept.from)
        };

        let files = PieceFiles::pinned(path.clone(), crate::sources::default_open_files()).expect("pinned");
        let index = ProjectIndex::read_file(&files.open(0).expect("open")).expect("the index");
        assert!(matches!(index.from, WalkStart::LetGo), "kept: {:?}", index.from);

        let project = crate::ProjectFile::open(&path, crate::ProjectOptions::deterministic()).expect("opened to write");
        project.cut().expect("cut");
        project.close().expect("closed");
        let grown = PieceFiles::pinned(path.clone(), OpenFiles::new(std::num::NonZeroUsize::MIN)).expect("pinned");
        let grown = grown.open(0).expect("open");
        assert!(grown.size().expect("the size") > index.len, "written on");
        let got = index.follow_from(&grown, WalkStart::LetGo).expect("reads").expect("a start");
        assert_eq!(got.offset(), want.offset());
    }

    /// A reader takes the pieces in the order of their chain, the index holds them as they lie: where the two differ, the
    /// index says nothing of a run's clocks, and the run is to be opened.
    #[test]
    fn an_index_of_pieces_out_of_order_tells_no_clocks() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let run = clocked(&path);
        let bytes = std::fs::read(&path).expect("the file");
        let index = ProjectIndex::read(&bytes[..]).expect("the index");
        let (said, elsewhere) = index.clocks_of(run).expect("pieces in order tell");
        assert_eq!((said.clocks.len(), elsewhere), (1, Vec::new()));

        let at = |p: &KeptPiece| usize::try_from(p.start).expect("small")..usize::try_from(p.end).expect("small");
        let [first, second] = &index.infos[..] else {
            panic!("two pieces: {}", index.infos.len())
        };
        let swapped = [second, first].map(|p| bytes.get(at(p)).expect("in the file")).concat();
        let index = ProjectIndex::read(&swapped[..]).expect("the index");
        assert_eq!(index.infos.len(), 2, "both pieces read");
        assert!(index.damage.is_empty() && index.pieces.iter().all(Option::is_some), "no damage but the order");
        assert!(index.clocks_of(run).is_none(), "the order a reader takes them in is another");
    }

    /// A definition that does not decode may be a clock of any run: the index says nothing of a run's clocks then, and
    /// opening the run says what is wrong.
    #[test]
    fn an_index_with_a_definition_that_does_not_decode_tells_no_clocks() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let run = clocked(&path);
        let bytes = std::fs::read(&path).expect("the file");
        // the file's index, its last piece with one definition more
        let told = |more: Option<Vec<u8>>| {
            let mut index = ProjectIndex::read(&bytes[..]).expect("the index");
            let info = index.infos.last().expect("a piece").clone();
            let mut found = index.pieces.pop().flatten().expect("reads").found;
            let hashes = more.iter().map(|d| ItemHash::of(d));
            found.hashes = Arc::new(found.hashes.iter().copied().chain(hashes).collect());
            found.definitions = Arc::new(found.definitions.iter().cloned().chain(more.map(Arc::from)).collect());
            let mut numbers = Numbers::default();
            let mut filed = file(&bytes[..], &info, found, &mut numbers).expect("filed");
            filed.file_shared(piece_owner(&info), &numbers);
            index.pieces.push(Some(filed));
            index.clocks_of(run).map(|(d, _)| d.clocks.len())
        };
        assert_eq!(told(None), Some(1));
        let index = ProjectIndex::read(&bytes[..]).expect("the index");
        let mut definitions = index.pieces.iter().flatten().flat_map(|p| p.found.definitions.iter());
        let clock = definitions
            .find(|d| matches!(DescribeOwned::from_ww_bytes_owned(d), Ok(DescribeOwned::Clock(_))))
            .expect("a clock");
        let short: Vec<u8> = clock.iter().copied().take(clock.len() / 2).collect();
        assert!(DescribeOwned::from_ww_bytes_owned(&short).is_err(), "does not decode");
        assert_eq!(told(Some(short)), None);
    }

    /// A bundle of the file is read once: every run's reader holds the same bytes, however many runs there are.
    #[test]
    fn the_readers_of_a_file_share_its_bundles() {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("p.wwt");
        let project = crate::ProjectFile::create(&path, crate::ProjectOptions::deterministic()).expect("created");
        let mut w = crate::RunWriter::begin_in(&project, &record(), crate::RunOptions::deterministic()).expect("run");
        w.close(crate::CloseAs::Closed).expect("closed");
        project.close().expect("closed");
        let index = ProjectIndex::read(&std::fs::read(&path).expect("the file")[..]).expect("the index");
        let bundles = |owner| {
            let mut d = Described::of(crate::TrackOwner::Of(OwnerId([owner; 32])));
            index.describe(&mut d);
            let info = index.infos.first().expect("a piece");
            let mut opened = Described::of(crate::TrackOwner::Of(OwnerId([owner; 32])));
            let (mut records, mut entries, mut damage) = (BTreeMap::new(), Vec::new(), Vec::new());
            let (mut log, mut puts) = (crate::livelog::LogReader::default(), crate::read::state_puts::StatePuts::default());
            let known: Arc<[ItemHash]> = Arc::from([]);
            let found = index.of(OwnerId([owner; 32])).2.into_iter().flatten().next().expect("a piece");
            let into = crate::read::Taken {
                described: &mut opened,
                records: &mut records,
                entries: &mut entries,
                log: &mut log,
                damage: &mut damage,
                stretches: &mut Vec::new(),
                puts: (&mut puts, 0),
                known: &known,
            };
            crate::read::index_piece(&[][..], 0, info, &found, into, |_| {}).expect("taken");
            (d.bundles, opened.bundles)
        };
        let ((a, b), (c, _)) = (bundles(1), bundles(2));
        assert!(!a.is_empty(), "the project's own types");
        for of in [&b, &c] {
            assert_eq!(&a, of);
            assert!(a.iter().all(|(hash, bytes)| Arc::ptr_eq(bytes, &of[hash])), "the same bytes, not a copy");
        }
    }
}
