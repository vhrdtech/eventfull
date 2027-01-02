//! Following a project file another process writes: [ProjectFollower], the reader of a store open to read
//! ([Store::open_read](crate::Store::open_read)).
//!
//! One [ChainFollower](ww_tape_fs::follow::ChainFollower) walks the project file as it grows and hands out each block once it checks, in file order,
//! never one a resume of the writer may still take back. Each block goes to whose it is, by the owner its track's
//! definition names, as [ChainFollower::track_of](ww_tape_fs::follow::ChainFollower::track_of) tells owners apart:
//!
//! - entries, of the project track and of every run's facts track, are applied to the project's model in file order
//!   ([ProjectInner::apply_followed]): runs begun, closed or reopened, puts and withdrawals;
//! - a run's chunk blocks, live log records and state records go to that run's [RunFollow]: its sealed chunks by
//!   place, its logged items past them, its definitions ([Described]).
//!
//! A track in a stream file of its own (an events track's [EventsChain::Own](crate::EventsChain::Own)) is followed
//! in that file ([StreamFollow]), from when the run's manifest names the file until the run is closed: its chunks
//! join the track's sealed chunks, the file's own definitions tell its tracks apart, and damage in it ends that track
//! alone. A refresh reads the project file first, so a stream file is read once the run that names it is known. A
//! wait wakes on the project file; a stream file's chunks are read at the next refresh, at most a wait's timeout
//! later. A run reopened follows its stream files again from their first block, its chunks held passed over.
//!
//! [ProjectFollower::snapshot] gives a run the same [RunSnapshot] a reader in the writer's process gets, without the
//! open chunk's items the live log has not written yet. A closed run is read from its files: its follow lets go of
//! its chunks, logged items and state records at its close, and keeps its definitions. A run reopened by the writer
//! takes its blocks before the reopen from the project file's index, read as the file is then, and is followed on
//! from there.
//!
//! The walk starts right after the newest checkpoint of the file's last piece, as the project file's index found it
//! ([ProjectIndex]); the first [refresh](ProjectFollower::refresh) takes what lies before from that index, read once
//! per process. It applies the blocks of definitions and entries in file order, then the blocks of the runs not
//! closed there: a project of hundreds of closed runs opens at the cost of its open runs and its entries. A run closed
//! there takes its blocks when it is reopened, as any closed run does. Where the index can't vouch for all before the checkpoint (damage, a
//! block whose owner it can't tell), or the piece has no checkpoint, the walk reads the whole file from its first
//! block. After that each refresh reads what was added. Where the walk stops at bytes that are not a good block and that the
//! writer is not writing (damage), what lies after is [ProjectFollower::damage], and every run's count names it after
//! its last chunk. The walk reads no further until the store is opened again (CORE-123).
//!
//! The entries the file lacks are said as an open to write says them ([ProjectFile::lost](crate::ProjectFile::lost)):
//! the first refresh reads the entries as that open does, and a later one does where the walk met a sign of a loss (a
//! gap in the entries' places, an entry or block passed over, damage, slots past the entries). The project then shows
//! the state that open makes. Nothing is written.
//!
//! A file that another one is renamed over while it is read (a compact) is never mixed with it: before a block is taken, the
//! path is seen to name still the file that the follow began with. Else the follow begins anew in the same refresh, a bounded
//! number of times ([ANEW_MAX]).
//!
//! A stream file's walk starts the same way, right after the newest checkpoint or close of its newest piece that has
//! one, its chunks before taken from its pieces' indexes: a stream file of hours opens at the cost of its indexes and
//! its last stretch. A damaged chunk the indexes list there is a chunk that doesn't read, as in a closed run; damage
//! after the start ends the track. Where an index can't vouch for all before the start, the walk reads the file from
//! its first block.
//!
//! A track in a folder of piece files ([EventsChain::Pieces](crate::EventsChain::Pieces)) is followed from file to file in the same
//! way; where its newest file has no checkpoint yet, the walk starts at that file's first block. Each refresh looks at the folder
//! too: the chunks of files that went, and those an entry names as let go of, leave the track ([FolderWatch]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eventfull_core::{CallOwned, ChainRef, EntryOwned, RunId, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::index::IndexEntry;
use ww_tape::piece::PieceHeadBlock;
use ww_tape::{Block, BlockKind, DescribeOwned, OwnerId, PieceTapes, RecordTrack, TrackKindOwned};
use ww_tape_fs::follow::{ChainWake, FollowError, FollowFrom, FollowOptions, FollowStart, Followed};

use crate::clock_graph::RunClocks;
use crate::describe::{Described, Passed, TrackOwner, track_def_id};
use crate::error::{Refused, StoreError};
use crate::file_hold::Hold;
use crate::files::away::whole;
use crate::files::{FileId, ReadView, StoreFiles};
use crate::folder_watch::{FolderWatch, Settled};
use crate::hidden::Hidden;
use crate::keep_hole::Gone;
use crate::live::{ChunkList, ChunkLoc, FolderPieces, OpenChunk, PieceHome, PieceLoc, RunSnapshot, TrackSnapshot};
use crate::livelog::{LIVE_LOG_TRACK, LogReader};
use crate::marks::Marks;
use crate::project::ProjectInner;
use crate::read::project_index::{self, ProjectIndex, WalkStart};
use crate::read::{Damage, LostStates, TrackRecords, is_state_block, state_items, state_part, unowned_after};
use crate::relations::StoredValues;
use crate::sources::{PieceFiles, PieceSources, open_files_over};
use crate::stream_place::{StreamPlace, find_stream};
use crate::verdicts::{PieceId, VerdictTable};
use crate::walk::{ANEW_MAX, ChainWalk, Looks, Step, id_at, is_replaced, replaced_too_often};

/// What one [ProjectFollower::refresh] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Refreshed {
    /// Runs whose chunks, logged items, state records or definitions changed.
    pub runs: BTreeSet<RunId>,
    /// Entries were applied to the project's model.
    pub project: bool,
    /// The damage the walk stopped at changed.
    pub damage: bool,
    /// What runs that were followed say of clocks, as of their close in this refresh; not one with stream files
    pub closed: BTreeMap<RunId, RunClocks>,
    /// The project file was replaced by a compact and read again from its first block: what was read of the old one
    /// is let go.
    pub replaced: bool,
    /// The stream files of runs followed, by run and track, that another file took the place of: read again from it.
    pub streams_replaced: BTreeSet<(RunId, TrackId)>,
}

impl Refreshed {
    /// Whether nothing changed.
    pub(crate) fn is_empty(&self) -> bool {
        self.runs.is_empty() && !self.project && !self.damage && !self.replaced
    }
}

/// One events track as a follower holds it.
#[derive(Debug)]
struct FollowedTrack {
    sealed: ChunkList,
    /// Chunks taken
    version: u64,
}

/// Take chunk `e` at byte `offset` of the piece `loc` names into track `e.track_id` of `tracks`, of run `run`;
/// whether it was taken. A chunk the writer placed again after a resume, or one read again, holds items the track
/// holds: it is passed over.
fn take_chunk(
    tracks: &mut BTreeMap<TrackId, FollowedTrack>,
    (verdicts, run): (&VerdictTable, RunId),
    loc: Arc<PieceLoc>,
    offset: u64,
    e: &IndexEntry,
) -> bool {
    let id = TrackId(e.track_id.get());
    let t = tracks
        .entry(id)
        .or_insert_with(|| FollowedTrack { sealed: ChunkList::new(verdicts.track(run, id)), version: 0 });
    if e.first_item.get() < t.sealed.items() && !t.sealed.is_empty() {
        return false;
    }
    t.sealed.push(
        ChunkLoc {
            piece: loc,
            offset,
            unit: e.unit,
            len: e.len,
            first_item: e.first_item.get(),
            count: e.count,
            first_tick: e.first_tick,
            last_tick: e.last_tick,
            latest_end: e.latest_end,
            range: e.range,
            relation_break: e.relation_break,
            values: None,
        },
        None,
    );
    t.version += 1;
    true
}

/// The piece `seq` of run `run`'s chain numbered `chain` in `home`: `last` when it names that piece, else a new one
/// kept there.
fn piece_loc(last: &mut Option<Arc<PieceLoc>>, (run, chain): (RunId, u64), home: &PieceHome, seq: u64) -> Arc<PieceLoc> {
    match last {
        Some(l) if l.seq == seq => Arc::clone(l),
        _ => {
            let l = Arc::new(PieceLoc { run, chain, home: home.clone(), seq });
            *last = Some(Arc::clone(&l));
            l
        }
    }
}

/// Where `chain`, reading piece `piece` of `home`, whose files are of `files`, stopped: at damage, the rest of the piece's file from `end`, the
/// end of the last block handed out; at a block being written or the end, nothing.
fn stopped_at(files: &dyn StoreFiles, chain: &ChainWalk, home: &PieceHome, piece: u64, end: u64) -> Result<Vec<Damage>, StoreError> {
    if !chain.is_damaged() {
        return Ok(Vec::new());
    }
    let path = match home {
        PieceHome::Folder(f) => f.path_of(piece)?.ok_or(StoreError::NoLongerHeld { piece })?,
        _ => home.file().expect("a follower reads files").to_path_buf(),
    };
    let len = files.stat(&path).map_err(crate::error::io("reading the length of", &path))?.len;
    let piece = usize::try_from(piece).unwrap_or(usize::MAX);
    Ok(vec![Damage::new(piece, end, len.saturating_sub(end))])
}

/// What one [StreamFollow::refresh] found.
enum StreamRead {
    /// The file was read on; whether a chunk was taken or the damage changed
    On(bool),
    /// Another file is at its path: it is to be followed anew
    Replaced,
}

/// What lies before a stream file's follow start, taken from the file's index in file order instead of walked.
enum Seeded {
    /// A piece starts: its sequence number and owner, as its head names them
    Piece(u64, Option<OwnerId>),
    /// A block of records, its bytes
    Records(Vec<u8>),
    /// A chunk at a byte of the file
    Chunk(u64, IndexEntry),
}

/// A stream file of a run, followed while the run is not closed; see the [module docs](self).
struct StreamFollow {
    /// Where the file lies
    through: Arc<dyn StoreFiles>,
    /// The stream file
    home: PieceHome,
    /// Its path
    path: PathBuf,
    /// What goes from it, where it is a folder of piece files
    watch: Option<FolderWatch>,
    /// Which file is at its path since the follow began; None while none is there, or where files have no identity
    identity: Option<FileId>,
    chain: ChainWalk,
    /// The tracks its chunks went to
    taken: BTreeSet<TrackId>,
    /// The blocks and records of it passed over
    passed: u64,
    /// The file's own definitions: which tracks its chunks are of
    described: Described,
    /// The sequence number of the piece read now, as its head names it
    piece: u64,
    /// The piece its chunks are in now
    loc: Option<Arc<PieceLoc>>,
    /// Where the last block handed out ends
    end: u64,
    /// What lies after a block the walk stopped at that the writer is not writing
    damage: Vec<Damage>,
    /// What lies before the follow start, taken at the first refresh; empty once taken, or where the walk starts at
    /// the first block
    seed: Vec<Seeded>,
    /// Where the walk started in the newest file: right after its newest checkpoint, or 0 at its first block where older pieces
    /// lie before; None for a walk from the first block
    start: Option<u64>,
}

impl StreamFollow {
    /// Follow the chain at `place` of `files`, of run `run`, a wait looking again at least every `poll`: right after the
    /// newest checkpoint of its newest piece that has one, what lies before taken from its pieces' indexes, where they hold all of
    /// it; else from its first block. The file need not be there yet.
    fn new(files: &Arc<dyn StoreFiles>, place: &StreamPlace, run: RunId, poll: Duration, marks: Marks) -> Result<Self, StoreError> {
        let is_folder = place.is_folder();
        let tapes = if is_folder { PieceTapes::Each } else { PieceTapes::One };
        // a folder's files keep their names, and none takes another's place
        let identity_now = |path: &Path| if is_folder { Ok(None) } else { id_at(&**files, path) };
        let path = place.path().to_path_buf();
        let before = identity_now(&path)?;
        let folder = is_folder.then(|| FolderPieces::new(Arc::clone(files), path.clone(), marks));
        // before the walk: one that comes behind its place is met later
        let there = folder.as_ref().and_then(|f| f.listed().ok()).unwrap_or_default();
        let there = there.iter().map(|f| f.seq).collect();
        // an index that is away is waited for: the walk from the first block would ask for the whole file
        let seed = whole(|| Ok(stream_seed(files, place)))?;
        // the seed is of the file the walk opens, or it is not used
        let identity = identity_now(&path)?;
        let seed = seed.filter(|_| identity == before);
        let follow = |start, from| files.follow(&path, FollowOptions { start, poll, tapes }, from).map_err(follow_error);
        let (chain, start, seed) = match seed {
            Some((SeedStart::After(from), seed)) => {
                let at = from.offset();
                (follow(FollowStart::First, Some(*from))?, Some(at), seed)
            }
            Some((SeedStart::Newest(file), seed)) => {
                let chain = follow(FollowStart::Newest, None)?;
                // it starts in a newer piece where one was cut meanwhile
                let is_same = place.newest(&**files).path == file;
                if is_same {
                    (chain, Some(0), seed)
                } else {
                    (follow(FollowStart::First, None)?, None, Vec::new())
                }
            }
            None => (follow(FollowStart::First, None)?, None, Vec::new()),
        };
        Ok(Self {
            chain: ChainWalk::new(chain, Looks::of(is_folder)),
            through: Arc::clone(files),
            watch: folder.clone().map(|f| FolderWatch::new(f, there)),
            home: folder.map_or_else(|| PieceHome::File(path.clone()), PieceHome::Folder),
            path,
            identity,
            taken: BTreeSet::new(),
            passed: 0,
            described: Described::of(TrackOwner::Of(run.to_tape())),
            piece: 0,
            loc: None,
            end: start.unwrap_or(0),
            damage: Vec::new(),
            seed,
            start,
        })
    }

    /// Take what lies before the follow start, as the walk would have: chunks into `tracks` of run `run`, chain
    /// `number`; whether a chunk was taken.
    fn take_seed(
        &mut self,
        (run, number): (RunId, u64),
        tracks: &mut BTreeMap<TrackId, FollowedTrack>,
        verdicts: &VerdictTable,
        passed: &mut u64,
    ) -> bool {
        let mut changed = false;
        for s in std::mem::take(&mut self.seed) {
            match s {
                Seeded::Piece(seq, owner) => {
                    self.at_piece(seq);
                    self.described.at_piece(owner);
                }
                Seeded::Records(bytes) => match Block::read(&bytes) {
                    Ok(b) => self.definitions(&b, passed),
                    Err(_) => *passed += 1,
                },
                Seeded::Chunk(offset, e) => {
                    if self.described.lists_chunks(e.number) {
                        let loc = piece_loc(&mut self.loc, (run, number), &self.home, self.piece);
                        self.taken.insert(TrackId(e.track_id.get()));
                        changed |= take_chunk(tracks, (verdicts, run), loc, offset, &e);
                    }
                }
            }
        }
        changed
    }

    /// False for a folder that is gone.
    fn is_there(&self) -> bool {
        self.watch.is_none() || self.through.is_dir(&self.path)
    }

    fn at_piece(&mut self, seq: u64) {
        self.piece = seq;
        if let Some(w) = &mut self.watch {
            w.at_piece(seq);
        }
    }

    /// Of a folder: take the pieces that the close `b` names as removed.
    fn pieces_removed(&mut self, b: &Block<'_>) {
        if let Some((w, close)) = self.watch.as_mut().zip(ww_tape::piece::CloseBlock::read(b).ok()) {
            w.removed(close.removed().map(|hole| (hole.first, hole.last)));
        }
    }

    /// Of a folder: the chunks of `track` of `tracks` that are gone from it, or that entries name as `named`, leave it. Whether any
    /// did, or that the folder is to be read anew.
    fn let_gone_go(
        &mut self,
        track: TrackId,
        tracks: &mut BTreeMap<TrackId, FollowedTrack>,
        named: impl FnOnce() -> (Gone, bool),
    ) -> Result<StreamRead, StoreError> {
        // removed by a prune or a compact, which the project file tells next
        if !self.is_there() {
            return Ok(StreamRead::On(false));
        }
        let Some((w, t)) = self.watch.as_mut().zip(tracks.get_mut(&track)) else {
            return Ok(StreamRead::On(false));
        };
        let (named, in_memory) = named();
        match w.settle(&mut t.sealed, named, in_memory)? {
            Settled::Same => Ok(StreamRead::On(false)),
            Settled::Changed => {
                t.version += 1;
                Ok(StreamRead::On(true))
            }
            Settled::CameBetween => Ok(StreamRead::Replaced),
        }
    }

    /// Whether the track has a folder now that was looked for as a stream file, before its writer made either.
    fn is_elsewhere(&self, files: &Path, (run, track): (RunId, TrackId)) -> Result<bool, StoreError> {
        let waits = self.identity.is_none() && self.watch.is_none() && self.end == 0;
        Ok(waits && matches!(find_stream(&*self.through, files, run, track)?, StreamPlace::Folder(_)))
    }

    /// Read every block written since the last refresh, its chunks into `tracks` of run `run`, chain `number`, their
    /// verdicts kept in `verdicts`, a block passed over counted in `passed`. Nothing is taken of another file than the one
    /// the follow began with.
    fn refresh(
        &mut self,
        (run, number): (RunId, u64),
        tracks: &mut BTreeMap<TrackId, FollowedTrack>,
        verdicts: &VerdictTable,
        passed: &mut u64,
    ) -> Result<StreamRead, StoreError> {
        if self.identity.is_none() && self.end == 0 && self.watch.is_none() {
            self.identity = id_at(&*self.through, &self.path)?;
        }
        if self.is_replaced()? {
            return Ok(StreamRead::Replaced);
        }
        let mut changed = self.take_seed((run, number), tracks, verdicts, passed);
        loop {
            let (through, path, identity) = (&*self.through, &self.path, self.identity);
            let f = match self.chain.next(|| is_replaced(through, path, identity)) {
                Ok(Step::Block(f)) => f,
                Ok(Step::End) => break,
                Ok(Step::Passed) => {
                    *passed += 1;
                    continue;
                }
                Ok(Step::Removed) => continue,
                Ok(Step::Stuck) => {
                    *passed += 1;
                    break;
                }
                // removed by a prune or a compact, which the project file tells next: what was read of it stays
                Ok(Step::Replaced) | Err(_)
                    if self.identity.is_some() && id_at(&*self.through, &self.path)?.is_none() || !self.is_there() =>
                {
                    return Ok(StreamRead::On(changed));
                }
                Ok(Step::Replaced) => return Ok(StreamRead::Replaced),
                Err(e) => return Err(e),
            };
            let b = f.block.block();
            self.end = f.offset + b.bytes().len() as u64;
            match b.kind {
                BlockKind::PieceHead => {
                    if let Ok(h) = PieceHeadBlock::read(&b) {
                        self.at_piece(h.head().ident.seq);
                        self.described.at_piece(Some(h.head().ident.owner));
                    }
                }
                BlockKind::Close => self.pieces_removed(&b),
                BlockKind::Records => self.definitions(&b, passed),
                BlockKind::Events => {
                    let Some(e) = IndexEntry::of_block(0, &b) else { continue };
                    if !self.described.reads(e.number) {
                        continue;
                    }
                    let loc = piece_loc(&mut self.loc, (run, number), &self.home, self.piece);
                    self.taken.insert(TrackId(e.track_id.get()));
                    changed |= take_chunk(tracks, (verdicts, run), loc, f.offset, &e);
                }
                _ => {}
            }
        }
        // a stream file of eventfull_core's types on a wire this build doesn't read: its chunks are not read
        if let Some(refused) = self.described.refused() {
            return Err(StoreError::Refused(refused));
        }
        let damage = stopped_at(&*self.through, &self.chain, &self.home, self.piece, self.end)?;
        if self.is_replaced()? {
            return Ok(StreamRead::Replaced);
        }
        if damage != self.damage {
            self.damage = damage;
            changed = true;
        }
        Ok(StreamRead::On(changed))
    }

    /// Whether another file is at the path than the one the follow began with.
    fn is_replaced(&self) -> Result<bool, StoreError> {
        is_replaced(&*self.through, &self.path, self.identity)
    }

    /// Let go of the chunks of `tracks` of run `run` that lie in the file, their places in it being another file's now.
    fn let_go(&self, run: RunId, tracks: &mut BTreeMap<TrackId, FollowedTrack>, verdicts: &VerdictTable) {
        for id in &self.taken {
            if let Some(t) = tracks.get_mut(id) {
                t.sealed = ChunkList::new(verdicts.track(run, *id));
                t.version += 1;
            }
        }
    }

    /// Take the definitions of a block of records, a record that doesn't read counted in `passed`.
    fn definitions(&mut self, b: &Block<'_>, passed: &mut u64) {
        let mut buf = Vec::new();
        let Ok(block) = b.decode(&mut buf) else {
            *passed += 1;
            return;
        };
        for r in block.records() {
            match r {
                Ok(r) if matches!(r.track, RecordTrack::Definitions) => _ = self.described.take(r.item),
                Ok(_) => {}
                Err(_) => *passed += 1,
            }
        }
    }
}

/// One run of the project file as the follower reads it.
struct RunFollow {
    run: RunId,
    /// Which session of the run it follows, a number given once in a process ([Session::place](crate::store::Session::place)):
    /// its tracks' changes are counted anew from there
    place: u64,
    /// What its definitions say, as far as they were taken: the rest by [Self::settle], before anything reads it
    described: Described,
    /// How many of the follower's common definitions [Self::described] took
    common_taken: usize,
    /// Its own definitions not taken yet, in file order, each with the count of common definitions before it
    pending: Vec<(usize, DescribeOwned)>,
    /// The changes of [Self::described] a refresh told last
    told: u64,
    /// [Self::described] with its stream files' tracks as last shared, and the counts of changes then: of
    /// [Self::described], of [Self::stream_defs]; None when not made since the run's close
    shared: Option<((u64, u64), Arc<Described>)>,
    records: TrackRecords,
    /// Items of the live log not in a chunk
    log: LogReader,
    tracks: BTreeMap<TrackId, FollowedTrack>,
    /// The piece its chunks are in now
    loc: Option<Arc<PieceLoc>>,
    /// State records that didn't read: none, a follower hands out only blocks that check
    lost_states: LostStates,
    empty: Arc<OpenChunk>,
    /// Its tracks' stream files followed, by track: while the run is not closed
    streams: BTreeMap<TrackId, StreamFollow>,
    /// The project file's numbers of its tracks in stream files
    numbers: crate::parts::StreamNumbers,
    /// Changes of its stream files' definitions and numbers, and of which files are followed
    stream_defs: u64,
    /// A [Closed](CallOwned::Closed) entry of it was read, and no [Reopened](CallOwned::Reopened) after
    closed: bool,
    /// A refresh ended with it open and showed it: its definitions are taken up to there
    shown: bool,
}

impl RunFollow {
    fn new(run: RunId, project: OwnerId) -> Self {
        Self {
            run,
            place: crate::store::Session::place(),
            described: Self::described_new(run, project),
            common_taken: 0,
            pending: Vec::new(),
            told: 0,
            shared: Some(((0, 0), Arc::default())),
            records: TrackRecords::new(),
            log: LogReader::default(),
            tracks: BTreeMap::new(),
            loc: None,
            lost_states: LostStates::default(),
            empty: Arc::default(),
            streams: BTreeMap::new(),
            numbers: BTreeMap::new(),
            stream_defs: 0,
            closed: false,
            shown: false,
        }
    }

    /// What run `run` of the project file of owner `project` says before any of its definitions is taken.
    fn described_new(run: RunId, project: OwnerId) -> Described {
        let mut d = Described::of(TrackOwner::Of(run.to_tape()));
        d.at_piece(Some(project));
        d
    }

    /// Let go of the run's definitions: it is closed, read from its files, and a reopen takes them again from the
    /// project file's index ([ProjectFollower::take_unread]).
    fn forget_described(&mut self, project: OwnerId) {
        self.replace_described(Self::described_new(self.run, project), 0);
        self.shared = None;
    }

    /// Say `described` from now on, which took the first `common_taken` common definitions and all of its own.
    fn replace_described(&mut self, described: Described, common_taken: usize) {
        self.described = described;
        self.common_taken = common_taken;
        self.pending = Vec::new();
        self.told = 0;
    }

    /// Take the definitions that came since the last call, its own and those of `common`, in file order; how many. A
    /// run takes them when its data is read or a refresh ends with it open: one closed before that takes none, so a
    /// project's closed runs don't each take every common definition. One that doesn't take leaves those before it.
    fn settle(&mut self, common: &[DescribeOwned]) -> u64 {
        // read from its files: a reopen takes them
        if self.closed {
            return 0;
        }
        let from = self.common_taken;
        let own = self.pending.len();
        for (before, d) in std::mem::take(&mut self.pending) {
            self.take_common(common, before);
            _ = self.described.take_decoded(&d);
        }
        self.take_common(common, common.len());
        (own + self.common_taken - from) as u64
    }

    /// Take the definitions of `common` up to `to`.
    fn take_common(&mut self, common: &[DescribeOwned], to: usize) {
        for d in common.get(self.common_taken..to).unwrap_or_default() {
            _ = self.described.take_decoded(d);
        }
        self.common_taken = self.common_taken.max(to);
    }

    /// Let go of the run's chunks, logged items, state records and shared definitions: it is closed, and read from its
    /// files.
    fn forget(&mut self) {
        self.place = crate::store::Session::place();
        self.tracks = BTreeMap::new();
        self.log = LogReader::default();
        self.records = TrackRecords::new();
        self.lost_states = LostStates::default();
        self.loc = None;
        self.shared = None;
    }

    /// Follow each stream file of folder `files`, of `through`, its manifest names that is not followed yet, unless the run is closed;
    /// then read what each was written since, a wait of one looking again at least every `poll`; whether anything
    /// changed. One that another file took the place of is read anew, and told in `replaced`.
    fn refresh_streams(
        &mut self,
        (project, files): (&ProjectInner, &Path),
        poll: Duration,
        (verdicts, replaced): (&VerdictTable, &mut BTreeSet<(RunId, TrackId)>),
        passed: &mut u64,
    ) -> Result<bool, StoreError> {
        if self.closed {
            return Ok(false);
        }
        let through = project.through();
        let named = |id: TrackId| {
            let of = |r: &eventfull_core::RunState| {
                let holes = r.keep.holes.get(&id).map(|h| h.iter().map(|h| (h.gone.first, h.gone.end)).collect());
                (holes.unwrap_or_default(), r.keep.in_memory.contains_key(&id))
            };
            project.with_run(self.run, of).unwrap_or_default()
        };
        for c in self.described.manifest.keys() {
            let ChainRef::Stream(id) = *c else { continue };
            if !self.streams.contains_key(&id) {
                let place = find_stream(&**through, files, self.run, id)?;
                self.streams.insert(id, StreamFollow::new(through, &place, self.run, poll, project.marks())?);
                self.stream_defs += 1;
            }
        }
        let mut changed = false;
        let mut failed = None;
        for (id, s) in &mut self.streams {
            let mut anew_left = ANEW_MAX;
            loop {
                let (before, passed_before) = (s.described.changes(), *passed);
                // one that failed took what it read until then, and reads on from there
                let read = match s.is_elsewhere(files, (self.run, *id)) {
                    Ok(true) => Ok(StreamRead::Replaced),
                    Ok(false) => s.refresh((self.run, id.0), &mut self.tracks, verdicts, passed),
                    Err(e) => Err(e),
                };
                let read = read.and_then(|read| match (read, s.let_gone_go(*id, &mut self.tracks, || named(*id))?) {
                    (StreamRead::On(took), StreamRead::On(went)) => Ok(StreamRead::On(took | went)),
                    _ => Ok(StreamRead::Replaced),
                });
                // the counts only grow while the file is followed: their sum changes with any of them
                self.stream_defs += s.described.changes() - before;
                s.passed += *passed - passed_before;
                let begun = match read {
                    Ok(StreamRead::On(took)) => {
                        changed |= took;
                        break;
                    }
                    Err(e) => Err(e),
                    // the next refresh finds it replaced still
                    Ok(StreamRead::Replaced) if anew_left == 0 => Err(replaced_too_often()),
                    Ok(StreamRead::Replaced) => find_stream(&**through, files, self.run, *id)
                        .and_then(|place| StreamFollow::new(through, &place, self.run, poll, project.marks())),
                };
                match begun {
                    Ok(anew) => {
                        s.let_go(self.run, &mut self.tracks, verdicts);
                        // they are met again
                        *passed -= s.passed;
                        *s = anew;
                        self.stream_defs += 1;
                        replaced.insert((self.run, *id));
                        (changed, anew_left) = (true, anew_left - 1);
                    }
                    Err(e) => {
                        failed.get_or_insert(e);
                        break;
                    }
                }
            }
        }
        failed.map_or(Ok(changed), Err)
    }

    /// One data record of track `number` at tick `at`, of a block of state records or not: as a reader takes it.
    fn record(&mut self, number: u32, at: i64, item: &[u8], state_block: bool) {
        let d = &self.described;
        if !d.reads(number) {
            return;
        }
        if !state_block {
            let mark = d.is_log_track(number);
            if mark || d.tracks.get(&number).is_some_and(|t| matches!(t.kind, TrackKindOwned::Events(_))) {
                // the log reader names the mark track by the store's number for it, whatever the file numbers it
                self.log.record(if mark { LIVE_LOG_TRACK } else { number }, at, item);
                return;
            }
        }
        self.records.entry(number).or_default().push((at, item.to_vec()));
    }

    /// The chunk block of entry `e` at byte `offset` of piece `seq` of the file at `path`; whether it was taken.
    fn chunk(&mut self, (home, seq): (&PieceHome, u64), offset: u64, e: &IndexEntry, verdicts: &VerdictTable) -> bool {
        if !self.described.reads(e.number) {
            return false;
        }
        self.log.chunk(e.number, e.first_item.get(), e.count);
        let loc = piece_loc(&mut self.loc, (self.run, crate::write::EVENTS_CHAIN), home, seq);
        // a chunk passed over is taken still: its items are held
        take_chunk(&mut self.tracks, (verdicts, self.run), loc, offset, e);
        true
    }

    /// Records of track `number` read so far when it is a state track, else 0.
    fn state_changes(&self, number: u32) -> u64 {
        let state = self.described.tracks.get(&number).is_some_and(|d| d.repeat.state().is_some());
        if state {
            self.records.get(&number).map_or(0, |r| r.len() as u64)
        } else {
            0
        }
    }

    /// [Self::described] with the tracks its stream files define behind an [Arc], made again only when either
    /// changed since the last call. A stream file's definition that doesn't take is left out, as a closed run's
    /// reader leaves it.
    fn described_shared(&mut self) -> Arc<Described> {
        let now = (self.described.changes(), self.stream_defs);
        if let Some((at, shared)) = &self.shared
            && *at == now
        {
            return Arc::clone(shared);
        }
        let mut d = self.described.clone();
        let streams = self.streams.iter().map(|(id, s)| (*id, &s.described)).collect();
        _ = crate::parts::take_stream_defs(&mut d, streams, &self.numbers);
        let shared = Arc::new(d);
        self.shared = Some((now, Arc::clone(&shared)));
        shared
    }

    /// The run as read so far: every events track's sealed chunks, and its items the live log holds past them; with
    /// its definitions, its stream files' tracks among them.
    fn snapshot(&mut self, verdicts: &VerdictTable, damage: &[Damage]) -> (RunSnapshot, Arc<Described>) {
        let described = self.described_shared();
        let none = BTreeSet::new();
        let mut tracks = BTreeMap::new();
        for def in described.tracks.values() {
            let TrackKindOwned::Events(kind) = def.kind else { continue };
            let id = track_def_id(def);
            let number = def.number.get();
            let followed = self.tracks.get(&id);
            // a state track's items are puts, in no chunk: they show as open, read by tick and never stable; a logged
            // item's ordinal is provisional, as the follower knows no window
            let state = def.repeat.state().is_some();
            let open = match state_items(&described, &self.records, &self.lost_states, id) {
                Some(items) => Arc::new(state_part(items).0),
                None => self
                    .log
                    .open(number, kind, StoredValues::of(def).len())
                    .map_or_else(|| Arc::clone(&self.empty), |(_, o)| Arc::new(o)),
            };
            let sealed = followed.map_or_else(|| ChunkList::new(verdicts.track(self.run, id)), |t| t.sealed.clone());
            // a track in a stream file of its own is lost to that file's damage alone
            let damage = if described.manifest.contains_key(&ChainRef::Stream(id)) {
                self.streams.get(&id).map_or(&[][..], |s| &s.damage[..])
            } else {
                damage
            };
            let tail = unowned_after(damage, &none, TrackSnapshot::last_place(&sealed));
            let snap = TrackSnapshot::followed(
                id,
                number,
                described.clocks.get(&def.clock.get()).map(eventfull_time::Clock::key),
                sealed,
                (open, state),
                (
                    self.place,
                    followed.map_or(0, |t| t.version) + self.log.changes(number) + self.state_changes(number),
                ),
                tail,
            );
            tracks.insert(id, snap);
        }
        (
            RunSnapshot {
                run: self.run,
                tracks,
                series: BTreeMap::new(),
                backfill: None,
                kept_back: false,
            },
            described,
        )
    }
}

/// The project file another process writes, followed; see the [module docs](self).
pub(crate) struct ProjectFollower {
    path: PathBuf,
    /// Where its pieces are: the project file, or its folder of piece files
    home: PieceHome,
    /// The first piece held in a folder: the pieces before it were trimmed, their chunks let go
    first_piece: u64,
    /// The project's folder, of its stream files
    files: PathBuf,
    /// How often a wait looks again at least
    poll: Duration,
    chain: ChainWalk,
    project: Hidden<Arc<ProjectInner>>,
    /// The project's owner: of its pieces, and of the tracks defined with no owner
    owner: OwnerId,
    verdicts: Arc<VerdictTable>,
    /// The entry tracks' definitions: of the project track and of every run's facts track
    entries: Described,
    /// Definitions every run takes (clocks without an owner, maps between them, bundles, declared items), in file order,
    /// one that says again what holds left out: a run's follow takes them when its data is read ([RunFollow::settle]).
    /// A run's own items, clocks and maps are taken by that run's follow alone.
    common: Vec<DescribeOwned>,
    /// The bytes of each of [Self::common]
    common_seen: BTreeSet<Vec<u8>>,
    /// Own items of runs not followed yet, given to each run's follow when it starts
    early: BTreeMap<OwnerId, Vec<DescribeOwned>>,
    /// Whose each track is, by number
    owners: BTreeMap<u32, OwnerId>,
    /// Whose each clock is, by number; none for one without an owner
    clock_owners: BTreeMap<u32, OwnerId>,
    runs: BTreeMap<OwnerId, RunFollow>,
    /// The sequence number of the piece read now, as its head names it
    piece: u64,
    /// Where the last block handed out ends
    end: u64,
    /// What lies after a block the walk stopped at that the writer is not writing
    damage: Vec<Damage>,
    /// Entries passed over: not a whole entry, or a call the model refused
    passed: u64,
    /// The project file's identity when the follow began: another one at its path is a compact's copy
    identity: Option<FileId>,
    /// The project file, held open for as long as it is followed: no other file gets its identity meanwhile
    _pinned: Option<PieceFiles>,
    /// Why the file is not read on: eventfull_core's types on a wire this build doesn't read, met before the entry it
    /// holds back
    refused: Option<Refused>,
    /// The entry or slot of a need the host does not know was met, or a reference to a project that has one: nothing after it is
    /// taken
    needs_unknown: Option<Box<crate::NeedsRefused>>,
    /// What the walk didn't read, taken from the project file's index at the first refresh, then let go
    seed: Option<Seed>,
    /// Where the walk started: right after the newest checkpoint; None for a walk from the first block
    start: Option<u64>,
    /// Where the block taken now starts
    block: u64,
    /// Definitions its runs took so far, one taken by two runs counted twice
    settled: u64,
    /// Closed runs whose chunks, logged items and state records the follow does not hold: taken from the project
    /// file's index when the run is reopened
    unread: BTreeSet<[u8; 32]>,
    /// The model was started from the slots where the pieces held lack the first, or are read from the newest
    seeded: bool,
    /// An entry walked takes back one before those slots: the next look takes the model of the whole file
    reaches: bool,
    /// Entries may be lost, not looked at yet: the first refresh looks always, a later one after a gap, an entry or
    /// block passed over, damage, or slots past the entries
    look: bool,
    /// [Self::passed] at the last look
    looked_passed: u64,
    /// The number of the project's state track, once defined
    slots: Option<u32>,
    /// The place after the entries the newest head slot walked is the state of
    slots_at: Option<u64>,
    /// What a refresh that failed found: the next one that doesn't says it
    unsaid: Refreshed,
    /// Why a run's stream files were not read on at the last refresh, their bytes being away
    behind: Option<StoreError>,
    /// The follow lacks blocks it can't come back to, or met another file at its path: it begins anew, as after a compact
    anew: bool,
    /// Why, when they are away: the refresh that met it ends there
    cut_off: Option<StoreError>,
}

/// The blocks before the walk's start, taken from the project file's index instead of walked.
struct Seed {
    index: Arc<ProjectIndex>,
    /// The project file, pinned, its blocks read through it
    files: PieceFiles,
    /// The file when its index was looked for
    id: PieceId,
    /// The definitions and entries are taken, the runs' blocks not yet
    shared_taken: bool,
    /// Where the walk starts in the file; None at its first block, nothing being taken from the index then
    at: Option<u64>,
    /// What the open reads of the file, each place once
    _hold: Hold,
}

impl Seed {
    /// The file and its index for another read of it; None when it was written since.
    fn unchanged(&self) -> Option<(&PieceFiles, &Arc<ProjectIndex>)> {
        let same = self.files.pinned_id(false).is_some_and(|now| now.same_bytes(&self.id));
        same.then_some((&self.files, &self.index))
    }
}

/// The records of a block a follow takes.
#[derive(Clone, Copy)]
enum Part<'a> {
    /// Every record
    All,
    /// Definitions and entries
    Shared,
    /// The data records of the tracks of these owners' runs
    Data(&'a BTreeSet<[u8; 32]>),
}

/// The identity of the file at `path` of `files`; none where files have none.
fn identity(files: &dyn StoreFiles, path: &Path) -> Result<Option<FileId>, StoreError> {
    Ok(files.stat(path).map_err(crate::error::io("looking at the project file", path))?.id)
}

/// Whether another file than the one of identity `was`, or none, is at the project's path `path` of `files`; never where files
/// have no identity.
fn is_project_replaced(files: &dyn StoreFiles, path: &Path, was: Option<FileId>) -> Result<bool, StoreError> {
    Ok(was.is_some() && identity(files, path)? != was)
}

impl ProjectFollower {
    /// A follower of the project file at `path`, through the files `project` is read through and into it, its chunks' verdicts kept in `verdicts`; a wait
    /// looks again at least every `poll`. The project file's index is read now, unless the process holds it; no
    /// block is applied before [Self::refresh].
    pub(crate) fn new(path: &Path, project: Arc<ProjectInner>, verdicts: Arc<VerdictTable>, poll: Duration) -> Result<Self, StoreError> {
        let _hushed = project.marks().hush();
        let through = Arc::clone(project.through());
        let folder = through.is_dir(path);
        // taken before the walk opens the file: a file renamed over it between is found before a block of it is taken
        let pinned = if folder {
            None
        } else {
            Some(PieceFiles::pinned(path.to_path_buf(), open_files_over(&through))?)
        };
        let identity = match &pinned {
            Some(file) => file.pinned_file()?,
            None => identity(&*through, path)?,
        };
        let tapes = if folder { PieceTapes::Each } else { PieceTapes::One };
        let options = FollowOptions { start: FollowStart::First, poll, tapes };
        // a folder is walked from its first piece file: the project file's index is of one file
        let (seed, from) = pinned.clone().map(seed_of).transpose()?.flatten().unzip();
        let from = from.flatten();
        let chain = through.follow(path, options, from).map_err(follow_error)?;
        let chain = ChainWalk::new(chain, Looks::of(folder));
        let owner = project.id_owner();
        let home = if folder {
            PieceHome::Folder(crate::live::FolderPieces::new(through, path.to_path_buf(), project.marks()))
        } else {
            PieceHome::File(path.to_path_buf())
        };
        Ok(Self {
            path: path.to_path_buf(),
            home,
            first_piece: 0,
            files: crate::layout::files_dir(path),
            poll,
            chain,
            project: project.into(),
            owner,
            verdicts,
            entries: Described::of(TrackOwner::Entries),
            common: Vec::new(),
            common_seen: BTreeSet::new(),
            early: BTreeMap::new(),
            owners: BTreeMap::new(),
            clock_owners: BTreeMap::new(),
            runs: BTreeMap::new(),
            piece: 0,
            end: 0,
            damage: Vec::new(),
            passed: 0,
            identity,
            _pinned: pinned,
            refused: None,
            needs_unknown: None,
            start: seed.as_ref().and_then(|s| s.at),
            seed,
            block: 0,
            unread: BTreeSet::new(),
            seeded: false,
            reaches: false,
            look: true,
            looked_passed: 0,
            slots: None,
            slots_at: None,
            settled: 0,
            unsaid: Refreshed::default(),
            behind: None,
            anew: false,
            cut_off: None,
        })
    }

    /// Read every block written since the last refresh, never waiting. A project file another process compacted
    /// (another file at its path, [Store::compact](crate::Store::compact)) is read again from its first block, the
    /// project's model emptied first ([Refreshed::replaced]). One compacted while it is read is begun anew in the same call,
    /// at most [ANEW_MAX] times. On a system without file identities a compact goes unseen until the walk opens the file
    /// again: the follow reads on in the old file.
    ///
    /// After one that failed, the next says what both found. A run whose stream files are away fails nothing: the others
    /// are read on, and [Self::take_behind] says why.
    pub(crate) fn refresh(&mut self) -> Result<Refreshed, StoreError> {
        let _hushed = self.project.marks().hush();
        let mut out = std::mem::take(&mut self.unsaid);
        match self.read_on(&mut out) {
            Ok(()) => Ok(out),
            Err(e) => {
                self.unsaid = out;
                Err(e)
            }
        }
    }

    /// Why the last refresh left a run's stream files unread, their bytes being away; told once.
    pub(crate) fn take_behind(&mut self) -> Option<StoreError> {
        self.behind.take()
    }

    /// [Self::refresh], what it found into `out`.
    fn read_on(&mut self, out: &mut Refreshed) -> Result<(), StoreError> {
        if self.anew || self.is_replaced()? {
            self.begin_anew(out)?;
        }
        for _ in 0..ANEW_MAX {
            let read = self.read_through(out);
            // an error may be of the file replaced
            if !matches!(read, Ok(false)) && !self.is_replaced()? {
                return read.map(drop);
            }
            self.begin_anew(out)?;
        }
        // whatever this one gives is of one file: when that is not the one there now, the next refresh begins anew
        match self.read_through(out) {
            Ok(true) => Ok(()),
            Ok(false) => {
                self.anew = true;
                Err(replaced_too_often())
            }
            Err(e) => Err(e),
        }
    }

    /// Whether another file is at the project's path than the one the follow began with; never where files have no identity.
    fn is_replaced(&self) -> Result<bool, StoreError> {
        is_project_replaced(&**self.project.through(), &self.path, self.identity)
    }

    /// Follow the file at the project's path now from its start, the project's model emptied.
    fn begin_anew(&mut self, out: &mut Refreshed) -> Result<(), StoreError> {
        *self = Self::new(&self.path, Arc::clone(&self.project), Arc::clone(&self.verdicts), self.poll)?;
        self.project.reset_followed();
        out.replaced = true;
        // said of the file before
        out.closed.clear();
        Ok(())
    }

    /// Read every block there now, what it found into `out`: all of one file. False when another file took its place
    /// before the walk was through, or the walk lost its own.
    fn read_through(&mut self, out: &mut Refreshed) -> Result<bool, StoreError> {
        // a folder whose first pieces were trimmed: its runs and state are those of the slots
        if !self.seeded {
            if matches!(self.home, PieceHome::Folder(_))
                && let Some(model) = crate::project::model_held(self.project.through(), &self.path, self.project.project_id())?
            {
                self.seed(model, out);
            }
            let from_tail = self.seed.as_ref().filter(|s| s.at.is_some()).and_then(|s| s.index.tail_start());
            if let Some(model) = from_tail.map(|start| start.model.clone()) {
                self.seed(model, out);
            }
            self.seeded = true;
        }
        self.understood()?;
        let mut seed = self.seed.take();
        if let Some(taken) = &mut seed
            && let Some(at) = taken.at
            && let Err(e) = self.take_seed(taken, at, out)
        {
            // taken again at the next refresh
            self.seed = seed;
            return Err(e);
        }
        loop {
            self.understood()?;
            if let Some(refused) = self.refused {
                return Err(StoreError::Refused(refused));
            }
            if let Some(e) = self.cut_off.take() {
                return Err(e);
            }
            if self.anew {
                return Ok(false);
            }
            let (through, path, was) = (self.project.through(), &self.path, self.identity);
            match self.chain.next(|| is_project_replaced(&**through, path, was))? {
                Step::Block(f) => self.take(&f, out),
                Step::End => break,
                Step::Passed => self.passed += 1,
                // the pieces trimmed, or entries lost with them: the state is that of the slots
                Step::Removed => self.look = true,
                Step::Stuck => {
                    self.passed += 1;
                    break;
                }
                Step::Replaced => return Ok(false),
            }
        }
        // a wire met after the entries before it: what follows is not read
        self.refused = self.refused.or_else(|| self.entries.refused());
        if let Some(refused) = self.refused {
            return Err(StoreError::Refused(refused));
        }
        self.note_damage(out)?;
        self.look |= out.damage;
        self.look_for_lost(seed.as_ref(), out)?;
        // of a project referenced meanwhile: looked for at the end, as a later entry may let it go again
        self.needs_unknown = self.needs_unknown.take().or_else(|| self.project.needs_of_named());
        self.understood()?;
        if let Some(e) = self.cut_off.take() {
            return Err(e);
        }
        if self.anew {
            return Ok(false);
        }
        self.let_trimmed_go(out)?;
        self.behind = None;
        for run in self.runs.values_mut().filter(|r| !r.closed) {
            self.settled += run.settle(&self.common);
            if run.told != run.described.changes() {
                run.told = run.described.changes();
                out.runs.insert(run.run);
            }
            let kept = (&*self.verdicts, &mut out.streams_replaced);
            match run.refresh_streams((&self.project, &self.files), self.poll, kept, &mut self.passed) {
                Ok(changed) => {
                    if changed {
                        out.runs.insert(run.run);
                    }
                }
                Err(e) => {
                    // it may have read some of them on
                    out.runs.insert(run.run);
                    if !e.is_away() {
                        return Err(e);
                    }
                    self.behind.get_or_insert(e);
                }
            }
        }
        Ok(true)
    }

    /// Read the project file's entries once more as an open to write reads them, when the walk met a sign that some
    /// are lost: the project says what is ([ProjectFile::lost](crate::ProjectFile::lost)), and its state is the one
    /// that open shows. A read that failed is made again at the next refresh. The file and its index as `seed` read them
    /// are read again only when the file was written since.
    fn look_for_lost(&mut self, seed: Option<&Seed>, out: &mut Refreshed) -> Result<(), StoreError> {
        self.look |= self.slots_at.take().is_some_and(|at| at > self.project.followed_place()) || self.passed != self.looked_passed;
        if !self.look {
            return Ok(());
        }
        // a walk that stopped at damage knows nothing of what lies after it, which the file's index still lists
        let is_short = self.reaches || !self.damage.is_empty();
        let (changed, model) = self
            .project
            .read_lost(&self.path, seed.and_then(Seed::unchanged), is_short, || Ok(!self.is_replaced()?))?;
        if self.is_replaced()? {
            self.anew = true;
            return Ok(());
        }
        self.look = false;
        self.reaches = false;
        self.looked_passed = self.passed;
        out.project |= changed;
        // a read of a file shorter than the walk's, one compacted meanwhile, is behind: the next refresh reads the new
        if let Some(model) = model.filter(|m| m.next_place() >= self.project.followed_place()) {
            // every block walked is taken: a run the walk didn't know takes its own from the index
            self.block = self.end;
            self.seed(model, out);
        }
        Ok(())
    }

    /// In a folder, the chunks of the pieces trimmed since the last refresh leave every run's tracks: a snapshot
    /// taken from now on names none of them.
    fn let_trimmed_go(&mut self, out: &mut Refreshed) -> Result<(), StoreError> {
        let PieceHome::Folder(folder) = &self.home else { return Ok(()) };
        let files = folder.listed()?;
        let Some(first) = files.first().map(|f| f.seq).filter(|f| *f > self.first_piece) else {
            return Ok(());
        };
        self.first_piece = first;
        folder.trimmed_before(first);
        for run in self.runs.values_mut() {
            for t in run.tracks.values_mut() {
                t.sealed.drop_before(first);
                t.version += 1;
            }
            out.runs.insert(run.run);
        }
        Ok(())
    }

    /// A wait for the project file to change, without the follower ([FollowChain::wake]).
    pub(crate) fn wake(&self) -> Box<dyn ChainWake> {
        self.chain.wake()
    }

    /// What the walk stopped at and the writer is not writing: the rest of the file, from the end of the last good
    /// block. Empty while the walk reads to the end, or waits at a block the writer writes.
    pub(crate) fn damage(&self) -> &[Damage] {
        &self.damage
    }

    /// Where the walk started: right after the newest checkpoint, the blocks before taken from the index; None for a
    /// walk from the first block.
    pub(crate) fn start(&self) -> Option<u64> {
        self.start
    }

    /// Where the walk of run `run`'s stream file of track `track` started: right after the newest checkpoint of its
    /// newest piece that has one, the blocks before taken from the file's index; None for a walk from the first block, or a file not
    /// followed.
    pub(crate) fn stream_start(&self, run: RunId, track: TrackId) -> Option<u64> {
        self.runs.values().find(|f| f.run == run)?.streams.get(&track)?.start
    }

    /// Definitions its runs took so far, one taken by two runs counted twice.
    pub(crate) fn settled(&self) -> u64 {
        self.settled
    }

    /// Entries passed over so far: not whole, or a call the model refused (one about a run whose start was lost).
    pub(crate) fn passed(&self) -> u64 {
        self.passed
    }

    /// Run `run` as read so far; None for a run no entry named yet.
    pub(crate) fn snapshot(&mut self, run: RunId) -> Option<(Arc<RunSnapshot>, Arc<Described>)> {
        let f = self.runs.get_mut(&run.to_tape())?;
        self.settled += f.settle(&self.common);
        f.shown = true;
        let (snap, described) = f.snapshot(&self.verdicts, &self.damage);
        Some((Arc::new(snap), described))
    }

    /// Take block `f`, handed out in file order.
    fn take(&mut self, f: &Followed, out: &mut Refreshed) {
        let b = f.block.block();
        self.block = f.offset;
        self.end = f.offset + b.bytes().len() as u64;
        match b.kind {
            BlockKind::PieceHead => {
                if let Ok(h) = PieceHeadBlock::read(&b) {
                    self.piece = h.head().ident.seq;
                }
            }
            BlockKind::Records | BlockKind::KeyedPuts => self.records(&b, Part::All, out),
            BlockKind::CodedRecords => self.passed += 1,
            BlockKind::Events => {
                let Some(e) = IndexEntry::of_block(0, &b) else { return };
                let Some(run) = self.owners.get(&e.number).and_then(|o| self.runs.get_mut(o)) else {
                    return;
                };
                self.settled += run.settle(&self.common);
                if run.chunk((&self.home, self.piece), f.offset, &e, &self.verdicts) {
                    out.runs.insert(run.run);
                }
            }
            _ => {}
        }
    }

    /// Take the blocks before the walk's start from the index: those of definitions and entries in file order, then
    /// those of the runs not closed there.
    fn take_seed(&mut self, seed: &mut Seed, at: u64, out: &mut Refreshed) -> Result<(), StoreError> {
        if !seed.shared_taken {
            // the blocks of definitions are left out of such an index, which holds them
            for item in seed.index.is_tail().then(|| seed.index.held_definitions()).into_iter().flatten() {
                self.definition(&item, false, out);
            }
            let shared = seed.index.shared_before(at);
            ask_indexed((&seed.index, &seed.files), &shared)?;
            let took = self.take_indexed((&seed.index, &seed.files), &shared, Part::Shared, out);
            self.all_or_anew(took)?;
            seed.shared_taken = true;
        }
        let (open, closed): (Vec<_>, Vec<_>) = self.runs.iter().partition(|(_, r)| !r.closed);
        let open: BTreeSet<[u8; 32]> = open.into_iter().map(|(o, _)| o.0).collect();
        self.unread = closed.into_iter().map(|(o, _)| o.0).collect();
        let index = if open.iter().all(|o| seed.index.tells_log_of(OwnerId(*o))) {
            Arc::clone(&seed.index)
        } else {
            seed.index.whole(&seed.files.open(0)?)?
        };
        let (owned, unread) = index.owned_before(&*seed.files.open(0)?, &open, at)?;
        ask_indexed((&index, &seed.files), &owned)?;
        self.passed += unread;
        let took = self.take_indexed((&index, &seed.files), &owned, Part::Data(&open), out);
        self.all_or_anew(took)?;
        // a run closed at the walk's start keeps no definitions: a reopen takes them from the index
        for f in self.runs.values_mut().filter(|f| f.closed) {
            f.forget_described(self.owner);
        }
        self.end = at;
        Ok(())
    }

    /// `took`, some blocks taken in order: where the rest are away, the follow begins anew, as none is taken twice.
    fn all_or_anew(&mut self, took: Result<(), StoreError>) -> Result<(), StoreError> {
        self.anew |= took.as_ref().is_err_and(StoreError::is_away);
        took
    }

    /// Take the blocks of `entries` of the project file's index `index`, read through `files`, (piece, entry) in file
    /// order, as `part` says.
    fn take_indexed(
        &mut self,
        (index, files): (&ProjectIndex, &PieceFiles),
        entries: &[(usize, IndexEntry)],
        part: Part<'_>,
        out: &mut Refreshed,
    ) -> Result<(), StoreError> {
        let src = files.open(0)?;
        let mut buf = Vec::new();
        for (piece, e) in entries {
            let Some(info) = index.infos().get(*piece) else { continue };
            if let Some((h, _)) = info.head_read().and_then(|h| h.head.as_ref()) {
                self.piece = h.ident.seq;
            }
            let offset = info.start + e.offset;
            match e.kind {
                BlockKind::Events => {
                    let Some(run) = self.owners.get(&e.number).and_then(|o| self.runs.get_mut(o)) else {
                        continue;
                    };
                    self.settled += run.settle(&self.common);
                    if run.chunk((&self.home, self.piece), offset, e, &self.verdicts) {
                        out.runs.insert(run.run);
                    }
                }
                BlockKind::Records | BlockKind::KeyedPuts => {
                    buf.resize(e.len as usize, 0);
                    ww_tape::ByteSource::read_at(&*src, offset, &mut buf).map_err(StoreError::read)?;
                    match Block::read(&buf) {
                        Ok(b) => self.records(&b, part, out),
                        Err(_) => self.passed += 1,
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Take run `owner`'s definitions and its blocks before the block taken now from the project file's index, read as
    /// the file is now: it is reopened, and its follow held none of them while it was closed.
    fn take_unread(&mut self, owner: OwnerId, out: &mut Refreshed) {
        if !self.unread.remove(&owner.0) {
            return;
        }
        // the walk goes on in the piece it reads
        let piece = self.piece;
        // the walk can't come back to this block, so it waits for the bytes here, whichever thread it is on
        let taken = ReadView::waiting(|| {
            // the project file before the block taken now; in a folder, each piece file held up to the one read now
            let files: Vec<(PathBuf, u64)> = match &self.home {
                PieceHome::Folder(folder) => folder
                    .listed()?
                    .into_iter()
                    .filter(|f| f.seq <= piece)
                    .map(|f| (f.path, if f.seq == piece { self.block } else { u64::MAX }))
                    .collect(),
                _ => vec![(self.path.clone(), self.block)],
            };
            let mut indexed = Vec::with_capacity(files.len());
            for (path, before) in files {
                let files = PieceFiles::pinned(path, self.project.open_files())?;
                let Some(id) = files.pinned_id(true) else { return Ok(false) };
                let index = project_index::kept(&id, true, || files.open(0))?;
                indexed.push((files, index, before));
            }
            if let Some(f) = self.runs.get_mut(&owner) {
                let mut d = RunFollow::described_new(f.run, self.owner);
                for (_, index, _) in &indexed {
                    index.describe(&mut d);
                    f.numbers.extend(index.stream_numbers(f.run));
                }
                f.stream_defs += 1;
                f.replace_described(d, self.common.len());
                out.runs.insert(f.run);
            }
            let one = BTreeSet::from([owner.0]);
            for (files, index, before) in &indexed {
                let index = &index.for_owner(&files.open(0)?, owner)?;
                let (owned, unread) = index.owned_before(&*files.open(0)?, &one, *before)?;
                self.passed += unread;
                self.take_indexed((index, files), &owned, Part::Data(&one), out)?;
            }
            Ok::<_, StoreError>(true)
        });
        self.piece = piece;
        // a look that fails is made again at the end of the read
        if self.is_replaced().unwrap_or(false) {
            self.anew = true;
            return;
        }
        if let Err(e) = taken.as_ref()
            && let Some(away) = StoreError::of_away(e)
        {
            self.anew = true;
            self.cut_off = Some(away);
        } else if !matches!(taken, Ok(true)) {
            // a read that failed leaves the run as the walk found it, with the definitions every run takes
            self.passed += 1;
        }
    }

    /// Take a block of records, the part `part` names: definitions, entries, a run's live log or state records.
    fn records(&mut self, b: &Block<'_>, part: Part<'_>, out: &mut Refreshed) {
        let state_block = is_state_block(b);
        let mut buf = Vec::new();
        let Ok(block) = b.decode(&mut buf) else {
            self.passed += 1;
            return;
        };
        for r in block.records() {
            let Ok(r) = r else {
                self.passed += 1;
                continue;
            };
            let shared = !matches!(part, Part::Data(_));
            match (r.track, r.at) {
                (RecordTrack::Definitions, _) => {
                    if shared {
                        self.definition(r.item, matches!(part, Part::All), out);
                    }
                }
                (RecordTrack::Data(track), Some(at)) => {
                    let number = track.get();
                    if self.entries.is_entry_track(number) && self.entries.reads(number) {
                        if shared {
                            self.entry(at.ticks, r.item, matches!(part, Part::All), out);
                        }
                    } else if self.slots == Some(number) {
                        if let Some(applied) = crate::project::head_applied(r.item) {
                            self.slots_at = Some(applied);
                        }
                    } else if let Some(owner) = self.owners.get(&number)
                        && match part {
                            Part::All => true,
                            Part::Shared => false,
                            Part::Data(owners) => owners.contains(&owner.0),
                        }
                        && let Some(run) = self.runs.get_mut(owner)
                    {
                        self.settled += run.settle(&self.common);
                        run.record(number, at.ticks, r.item, state_block);
                        out.runs.insert(run.run);
                    }
                }
                (RecordTrack::Data(_), None) => {}
            }
        }
    }

    /// Take one definition or typed item: a track's, a clock's or a run's own to its owner, any other to every run.
    fn definition(&mut self, item: &[u8], walked: bool, out: &mut Refreshed) {
        // decoded once: every follow it goes to takes it decoded
        let Ok(d) = DescribeOwned::from_ww_bytes_owned(item) else {
            self.passed += 1;
            return;
        };
        // the entry tracks' own definitions, the clock they are on, and what every run takes
        let before = self.entries.changes();
        if self.entries.take_decoded(&d).is_err() {
            self.passed += 1;
        }
        if let DescribeOwned::Track(t) = &d {
            let owner = if t.owner == [0; 32] { self.owner } else { OwnerId(t.owner) };
            self.owners.insert(t.number.get(), owner);
            if track_def_id(t) == crate::project::state_id() {
                self.slots = Some(t.number.get());
            }
            if let Some(run) = crate::project::stream_tracks::run_of(owner) {
                // not the run's own: it says the number of a track its stream file defines
                if let Some(f) = self.runs.get_mut(&run) {
                    f.numbers.insert(track_def_id(t), t.number.get());
                    f.stream_defs += 1;
                }
                return;
            }
            self.own_definition(owner, d, walked, out);
            return;
        }
        if let DescribeOwned::Clock(c) = &d
            && c.owner == [0; 32]
        {
            self.clock_owners.remove(&c.number.get());
        }
        let own = match Passed::of_decoded(&d) {
            Some(Passed::Run { run, .. }) => Some(run.to_tape()),
            Some(Passed::Clock { owner, number }) => {
                self.clock_owners.insert(number, OwnerId(owner));
                Some(OwnerId(owner))
            }
            Some(Passed::Map { from, .. }) => self.clock_owners.get(&from).copied(),
            Some(Passed::Track { .. }) | None => None,
        };
        if let Some(owner) = own {
            if self.runs.contains_key(&owner) {
                self.own_definition(owner, d, walked, out);
            } else if RunId::from_tape(&owner).is_some() {
                self.early.entry(owner).or_default().push(d);
            }
            return;
        }
        if self.common_seen.insert(item.to_vec()) || self.entries.changes() != before {
            self.common.push(d);
        }
    }

    /// Keep definition `d` of run `owner` for its follow to take, when one follows it. A run closed in the walk drops
    /// it: a reopen takes the run's definitions from the index.
    fn own_definition(&mut self, owner: OwnerId, d: DescribeOwned, walked: bool, out: &mut Refreshed) {
        let Some(f) = self.runs.get_mut(&owner) else { return };
        if f.closed {
            out.runs.insert(f.run);
        }
        if !(f.closed && walked) {
            f.pending.push((self.common.len(), d));
        }
    }

    /// Refused once a need was met that the host does not know, at this refresh and every later one of the same file.
    fn understood(&self) -> Result<(), StoreError> {
        self.needs_unknown.clone().map_or(Ok(()), |r| Err(StoreError::Needs(r)))
    }

    /// Whether the host knows `needs`; else [Self::understood] refuses from now on.
    fn knows(&mut self, needs: &BTreeSet<String>) -> bool {
        match self.project.options().needs_known.check(self.project.project_id(), needs) {
            Err(StoreError::Needs(refused)) => {
                self.needs_unknown = Some(refused);
                false
            }
            _ => true,
        }
    }

    /// Apply one entry, written at wall time `wall`; a run it names first is followed from here on.
    fn entry(&mut self, wall: i64, item: &[u8], walked: bool, out: &mut Refreshed) {
        if self.needs_unknown.is_some() {
            return;
        }
        // the entry tracks' wire comes before their entries: an entry of one this build doesn't read is not applied
        if let Some(refused) = self.entries.refused() {
            self.refused = Some(refused);
            return;
        }
        let Ok(entry) = EntryOwned::from_ww_bytes_owned(item) else {
            self.passed += 1;
            return;
        };
        // an entry past the model's next place: those before it are lost, or were trimmed before the walk read them.
        // Their state is in the slots; where the slots are lost too the walk goes on without it
        if let Some(place) = entry.place.filter(|p| *p > self.project.followed_place()) {
            self.look = true;
            let before = crate::project::model_before(self.project.through(), &self.path, self.project.project_id(), place);
            if self.is_replaced().unwrap_or(false) {
                self.anew = true;
                return;
            }
            match before {
                Ok(Some(model)) => {
                    self.seed(model, out);
                    if self.needs_unknown.is_some() {
                        return;
                    }
                }
                Ok(None) => {}
                // the look at the end of the refresh reads the state with this entry, and is made until it does
                Err(e) if e.is_away() => return,
                Err(e) => {
                    self.refused = Some(match e {
                        StoreError::Refused(r) => r,
                        _ => Refused::StateNotHeld,
                    });
                    return;
                }
            }
        }
        if let CallOwned::Need(need) = &entry.call
            && !self.knows(&BTreeSet::from([need.name.clone()]))
        {
            return;
        }
        let at = match self.project.apply_followed(Tick(wall), &entry) {
            Ok(Some(at)) => at,
            Ok(None) => return,
            Err(eventfull_core::Refusal::Missing(eventfull_core::Missing::BeforeSnapshot(_))) => {
                (self.look, self.reaches) = (true, true);
                return;
            }
            Err(_) => {
                self.passed += 1;
                return;
            }
        };
        out.project = true;
        // a run's first entry is its began: every track and chunk of it comes after
        let eventfull_core::EntryRef::Fact(fact) = at else { return };
        let owner = fact.run.to_tape();
        if let Some(f) = self.runs.get_mut(&owner) {
            match entry.call {
                // a closed run is read from its files: its stream files are followed again when it is reopened
                CallOwned::Closed(_) => {
                    if !f.pending.is_empty() {
                        out.runs.insert(f.run);
                    }
                    // one that no refresh showed takes none of the definitions all runs share; a track in a stream file
                    // may bring a clock that only its file defines
                    if f.shown {
                        self.settled += f.settle(&self.common);
                        if !f.described.manifest.keys().any(|c| matches!(c, ChainRef::Stream(_))) {
                            out.closed.insert(f.run, RunClocks::of(&f.described));
                        }
                    }
                    f.closed = true;
                    f.streams.clear();
                    f.stream_defs += 1;
                    f.forget();
                    // the walk's start lets go of the definitions of the runs closed there
                    if walked {
                        f.forget_described(self.owner);
                    }
                    self.unread.insert(owner.0);
                }
                CallOwned::Reopened(_) => {
                    out.closed.remove(&f.run);
                    f.closed = false;
                    // a run reopened before the walk's start kept its definitions, and takes its blocks with the runs
                    // open there
                    if walked && self.unread.contains(&owner.0) {
                        self.take_unread(owner, out);
                    } else {
                        self.unread.remove(&owner.0);
                    }
                }
                _ => {}
            }
            return;
        }
        let mut f = RunFollow::new(fact.run, self.owner);
        f.pending = self.early_of(owner);
        self.runs.insert(owner, f);
        out.runs.insert(fact.run);
    }

    /// The own definitions of run `owner` met before its follow starts, for its follow to take after the common ones
    /// so far.
    fn early_of(&mut self, owner: OwnerId) -> Vec<(usize, DescribeOwned)> {
        let common = self.common.len();
        self.early.remove(&owner).unwrap_or_default().into_iter().map(|d| (common, d)).collect()
    }

    /// Start the project's model from `model`, made of slots, and follow each of its runs: a run whose began is not
    /// held is known from them alone. A closed run is read from its files, as one closed in the walk.
    fn seed(&mut self, model: eventfull_core::ProjectModel, out: &mut Refreshed) {
        if !self.knows(&model.state.needs) {
            return;
        }
        let runs: Vec<(RunId, bool)> = model.state.runs.iter().map(|(id, r)| (*id, r.is_closed())).collect();
        self.project.seed_followed(model);
        out.project = true;
        let mut open = Vec::new();
        for (run, closed) in runs {
            let owner = run.to_tape();
            let known = self.runs.contains_key(&owner);
            let early = self.early_of(owner);
            let f = self.runs.entry(owner).or_insert_with(|| RunFollow::new(run, self.owner));
            f.pending.extend(early);
            if closed && !f.closed {
                f.closed = true;
                f.streams.clear();
                f.stream_defs += 1;
                f.forget();
                self.unread.insert(owner.0);
            } else if !closed && (f.closed || !known) {
                f.closed = false;
                self.unread.insert(owner.0);
                open.push(owner);
            }
            out.runs.insert(run);
        }
        // a run whose began or reopen the walk didn't take: its blocks before the one taken now were passed over
        if self.block > 0 {
            for owner in open {
                self.take_unread(owner, out);
            }
        }
    }

    /// Where the walk stopped now: at damage, the rest of the file; at a block being written or the end, nothing.
    fn note_damage(&mut self, out: &mut Refreshed) -> Result<(), StoreError> {
        let damage = stopped_at(&**self.project.through(), &self.chain, &self.home, self.piece, self.end)?;
        if damage != self.damage {
            self.damage = damage;
            out.damage = true;
            out.runs.extend(self.runs.values().map(|r| r.run));
        }
        Ok(())
    }
}

/// The project file `files` pins, with its index as the process holds it or reads it now, and where the walk starts by
/// it; None when the file can't be looked at, which the walk then says.
fn seed_of(files: PieceFiles) -> Result<Option<(Seed, Option<FollowFrom>)>, StoreError> {
    let Some(id) = files.pinned_id(false) else { return Ok(None) };
    let file = files.open(0)?;
    let hold = file.hold();
    let mut start = WalkStart::default();
    let index = project_index::kept_by(
        &id,
        || files.open(0),
        |file| {
            let (index, read) = ProjectIndex::read_to_follow(file)?;
            start = read;
            Ok(index)
        },
    )?;
    // an index the process held read no block now
    file.read_ahead(index.shared_blocks());
    let from = index.follow_from(&file, start)?;
    let at = from.as_ref().map(FollowFrom::offset);
    let seed = Seed { index, files, id, shared_taken: false, at, _hold: hold };
    Ok(Some((seed, from)))
}

/// Ask for the blocks of `entries` of the index `index`, read through `files`, all of them before any is taken: Err when
/// one is away. Nothing for a read that waits, which reads each as it takes it.
fn ask_indexed((index, files): (&ProjectIndex, &PieceFiles), entries: &[(usize, IndexEntry)]) -> Result<(), StoreError> {
    if ReadView::current().is_none() {
        return Ok(());
    }
    let src = files.open(0)?;
    let (mut buf, mut away) = (Vec::new(), None);
    for (piece, e) in entries {
        let Some(info) = index.infos().get(*piece).filter(|_| matches!(e.kind, BlockKind::Records | BlockKind::KeyedPuts)) else {
            continue;
        };
        buf.resize(e.len as usize, 0);
        if let Err(e) = ww_tape::ByteSource::read_at(&*src, info.start + e.offset, &mut buf) {
            // any other failure is the reads' that take it
            away = away.or_else(|| StoreError::of_away(&e));
        }
    }
    away.map_or(Ok(()), Err)
}

/// Where a follower starts that knows what lies before.
enum SeedStart {
    /// Right after a checkpoint or close
    After(Box<FollowFrom>),
    /// At the first block of the newest piece file, this one: it has no checkpoint yet
    Newest(PathBuf),
}

/// Where a follower of the chain at `place` starts and what lies before, from its pieces' indexes: right after the newest
/// checkpoint or close of a file, in a folder after the newest piece's checkpoint or at that piece's first block. None where it
/// isn't there or can't be read, a piece's index doesn't read, no piece lies before, or the scan passed over anything before it. The
/// walk then reads from the first block, and says what it finds.
fn stream_seed(through: &Arc<dyn StoreFiles>, place: &StreamPlace) -> Option<(SeedStart, Vec<Seeded>)> {
    let is_folder = place.is_folder();
    let mut before = place.files(&**through).ok()?;
    let newest = before.pop()?;
    let (start, seed) = match file_seed(through, newest.clone(), (is_folder, false)) {
        Some((Some(from), seed)) => (SeedStart::After(Box::new(from)), seed),
        // its first blocks may be being written: the walk meets them
        _ if is_folder && !before.is_empty() => (SeedStart::Newest(newest), Vec::new()),
        _ => return None,
    };
    let mut seeds = Vec::new();
    for path in before {
        seeds.extend(file_seed(through, path, (is_folder, true))?.1);
    }
    seeds.extend(seed);
    Some((start, seeds))
}

/// What lies in the file at `path` before the place where the walk starts, and that place; all of it for one before the file where
/// the walk starts. None for the place where the file gives none.
fn file_seed(
    through: &Arc<dyn StoreFiles>,
    path: PathBuf,
    (is_folder, is_before): (bool, bool),
) -> Option<(Option<FollowFrom>, Vec<Seeded>)> {
    let files = PieceFiles::pinned(path, open_files_over(through)).ok()?;
    let src = files.open(0).ok()?;
    let mut t = ww_tape::TapeReader::open(&*src).ok()?;
    let seq_of = |t: &ww_tape::TapeReader<_>, i| Some(t.head(i).ok()?.head.as_ref().map(|(h, _)| h.ident.seq).unwrap_or_default());
    let from = if is_before {
        None
    } else {
        // the pieces of one file follow each other in it; a piece just cut has no checkpoint yet, the close of the piece before
        // then bounds the walk
        let seq = if is_folder { seq_of(&t, 0)? } else { 0 };
        let point = |i| match FollowFrom::checkpoint(&t, i, seq) {
            Ok(None) if !is_folder => FollowFrom::after_close(&t, i).transpose(),
            r => r.transpose(),
        };
        (0..t.pieces().len()).rev().find_map(point).transpose().ok()?
    };
    if from.is_none() && !is_before {
        return Some((None, Vec::new()));
    }
    let at = from.as_ref().map_or(u64::MAX, FollowFrom::offset);
    if !project_index::scanned_clean(t.pieces(), at) {
        return None;
    }
    let mut seed = Vec::new();
    let (mut damage, mut stretches) = (Vec::new(), Vec::new());
    let mut known = crate::read::known::KnownDefinitions::default();
    let mut records_at = None;
    let starts: Vec<u64> = t.pieces().iter().map(|p| p.start).take_while(|start| *start < at).collect();
    for (piece, start) in starts.into_iter().enumerate() {
        let mut passed = crate::read::PassedOver { damage: &mut damage, stretches: &mut stretches };
        let found = crate::read::piece_found(&mut t, (piece, 0), false, &crate::read::not_ahead, (&mut known, &mut passed)).ok()??;
        if !stretches.is_empty() {
            return None;
        }
        let head = t.head(piece).ok()?.head.as_ref().map(|(h, _)| h.ident);
        seed.push(Seeded::Piece(head.map_or(0, |i| i.seq), head.map(|i| i.owner)));
        for e in &found.entries {
            let offset = start.saturating_add(e.offset);
            if offset >= at {
                break;
            }
            match e.kind {
                BlockKind::Events => seed.push(Seeded::Chunk(offset, *e)),
                // a block of state records has an entry per record
                BlockKind::Records | BlockKind::KeyedPuts if records_at != Some(offset) => {
                    records_at = Some(offset);
                    let mut bytes = vec![0; usize::try_from(e.len).ok()?];
                    ww_tape::ByteSource::read_at(&*src, offset, &mut bytes).ok()?;
                    seed.push(Seeded::Records(bytes));
                }
                _ => {}
            }
        }
    }
    Some((from, seed))
}

/// A follower's error as the store's.
pub(crate) fn follow_error(e: FollowError) -> StoreError {
    match e {
        FollowError::Io(e) => StoreError::read(e),
        other => StoreError::read(other),
    }
}
