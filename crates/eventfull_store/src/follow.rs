//! Following a run another process writes, from its files alone.
//!
//! A [RunFollower] reads the events chain of one run as it grows. Each [refresh](RunFollower::refresh) takes
//! the pieces in order by number: a piece found finished is read by its index; the piece being written is walked
//! block by block from where the last refresh stopped. The writer writes each block with one write and no buffer, so
//! a walk sees every block the writer wrote. A walk that meets the end of the file inside a block, or damage, waits
//! there: the next refresh reads from that block again. Once the piece is finished (renamed to its final name, or a
//! later piece is there), what still doesn't read is damage ([RunFollower::damage]) and the walk moves on.
//!
//! [RunFollower::snapshot] gives the same [RunSnapshot] a reader in the writer's process gets, without the open
//! chunk: a follower sees an item once its chunk is sealed. Series chains are read with [ChainReader](crate::ChainReader).
//!
//! A `Watcher` finds such runs in a run root and keeps a follower of each until it is finished. A
//! [Store](crate::Store) runs one only when [StoreOptions::follow](crate::StoreOptions::follow) asks for it, and never
//! for a run the store itself registered.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use ww_tape::index::IndexEntry;
use ww_tape::{BlockKind, CloseReason, Cut, FileBlocks, FileError, PieceId, TrackKindOwned};
use ww_tape_fs::partial_name;
use ww_tape_fs::piece_name;

use crate::describe::{Described, track_def_id};
use crate::error::StoreError;
use crate::layout::{RunDir, open_piece, piece_files};
use crate::live::{ChunkList, ChunkLoc, OpenChunk, PieceHome, PieceLoc, RunSnapshot, TrackSnapshot};
use crate::livelog::LogReader;
use crate::read::{
    Damage, LostStates, Taken, TrackRecords, find_pieces, index_piece, is_state_block, piece_end, state_items, state_part, take_records,
    take_state, unowned_after,
};
use crate::relations::StoredValues;
use crate::sources::OpenFiles;
use crate::verdicts::VerdictTable;
use crate::write::EVENTS_CHAIN;

/// One events track as a follower holds it.
#[derive(Debug)]
struct Followed {
    number: u32,
    sealed: ChunkList,
    /// Chunks taken
    version: u64,
}

/// How a walk of a piece ended.
enum Walked {
    /// Every byte there is read.
    End,
    /// A block that doesn't read whole at `offset`, `len` bytes from there to the end of the file.
    Stopped { offset: u64, len: u64 },
}

/// The events chain of a run another process writes, see the [module docs](self).
pub struct RunFollower {
    run: RunId,
    /// The events chain's folder
    dir: PathBuf,
    files: Arc<OpenFiles>,
    described: Described,
    records: TrackRecords,
    /// Items of the live log not in a chunk
    log: LogReader,
    tracks: BTreeMap<TrackId, Followed>,
    /// Where its chunks' verdicts are kept
    verdicts: Arc<VerdictTable>,
    /// The piece read next; None until the folder holds one
    seq: Option<u64>,
    /// Where the next block of piece `seq` starts, while it is walked
    walk: Option<u64>,
    /// Why the chain closed, once a piece closes it without naming a next one
    closed: Option<CloseReason>,
    damage: Vec<Damage>,
    /// Places of [Self::damage] an index names as a block: the rest no block is known to own
    attributed: BTreeSet<(usize, u64)>,
    /// State records of the run that didn't read
    lost_states: LostStates,
    empty: Arc<OpenChunk>,
}

impl RunFollower {
    /// A follower of the run in `dir`, its finished pieces opened through `files`, its chunks' verdicts in the table
    /// of the run root holding `dir`, as a store's are; nothing is read before [Self::refresh].
    pub fn new(dir: &RunDir, files: Arc<OpenFiles>) -> Self {
        Self::new_in(dir, files, VerdictTable::of_run(dir))
    }

    /// [Self::new], its chunks' verdicts kept in `verdicts`.
    pub(crate) fn new_in(dir: &RunDir, files: Arc<OpenFiles>, verdicts: Arc<VerdictTable>) -> Self {
        Self {
            run: dir.id(),
            verdicts,
            dir: dir.events(),
            files,
            described: Described::default(),
            records: TrackRecords::new(),
            log: LogReader::default(),
            tracks: BTreeMap::new(),
            seq: None,
            walk: None,
            closed: None,
            damage: Vec::new(),
            attributed: BTreeSet::new(),
            lost_states: LostStates::default(),
            empty: Arc::default(),
        }
    }

    pub fn run(&self) -> RunId {
        self.run
    }

    /// Why the chain closed (finished or aborted); None while it may go on.
    pub fn closed(&self) -> Option<CloseReason> {
        self.closed
    }

    /// What the describe records read so far say.
    pub fn described(&self) -> &Described {
        &self.described
    }

    /// The records of the track numbered `number` read so far, as (tick, item), in the order found.
    pub fn records(&self, number: u32) -> &[(i64, Vec<u8>)] {
        self.records.get(&number).map_or(&[], Vec::as_slice)
    }

    /// The sealed chunks of events track `track` read so far; None while none was read.
    pub(crate) fn sealed(&self, track: TrackId) -> Option<&ChunkList> {
        self.tracks.get(&track).map(|t| &t.sealed)
    }

    /// Blocks of finished pieces that didn't read; `source` is the piece's number.
    pub fn damage(&self) -> &[Damage] {
        &self.damage
    }

    /// Read what the writer added since the last refresh; true when a track got a chunk.
    pub fn refresh(&mut self) -> Result<bool, StoreError> {
        let before = self.versions();
        let seq = match self.seq {
            Some(s) => s,
            None => match first_piece(&self.dir)? {
                Some(s) => s,
                None => return Ok(false),
            },
        };
        self.seq = Some(seq);
        while self.closed.is_none() {
            let Some(seq) = self.seq else { break };
            let done = self.dir.join(piece_name(seq));
            // the final name first: a piece found finished then is read whole
            let finished =
                done.exists() || self.dir.join(piece_name(seq + 1)).exists() || partial_name(&self.dir.join(piece_name(seq + 1))).exists();
            let end = match self.walk {
                None if finished => self.index_finished(seq, &done)?,
                _ => {
                    let from = self.walk.unwrap_or(0);
                    match self.walk_piece(seq, from)? {
                        Some(Walked::End) if finished => finish_of(&done),
                        Some(Walked::Stopped { offset, len }) if finished => {
                            self.damage.push(Damage::new(seq as usize, offset, len));
                            finish_of(&done)
                        }
                        None | Some(_) => return Ok(self.changed(before)),
                    }
                }
            };
            match end {
                Some((_, Some(_))) | None => {
                    self.seq = Some(seq + 1);
                    self.walk = None;
                }
                Some((reason, None)) => self.closed = Some(reason),
            }
        }
        Ok(self.changed(before))
    }

    fn changed(&self, before: u64) -> bool {
        self.versions() != before
    }

    /// Piece `seq`, found finished at `path` before any of it was walked, by its index; how it ended.
    fn index_finished(&mut self, seq: u64, path: &Path) -> Result<Option<(CloseReason, Option<PieceId>)>, StoreError> {
        let loc = Arc::new(self.piece_loc(seq));
        let src = self.files.get(path)?;
        let source = seq as usize;
        let (infos, _, found) = find_pieces(&*src, source, true, &mut self.damage)?;
        // damage from here on is of blocks the index names
        let named = self.damage.len();
        for (info, found) in infos.iter().zip(&found) {
            let Some(found) = found else { continue };
            let into = Taken {
                described: &mut self.described,
                records: &mut self.records,
                log: &mut self.log,
                damage: &mut self.damage,
                lost_states: &mut self.lost_states,
                known: &[],
            };
            let tracks = &mut self.tracks;
            let (verdicts, run) = (&self.verdicts, self.run);
            index_piece(&*src, source, info, found, into, |e| {
                take_chunk(tracks, (verdicts, run), &loc, info.start + e.offset, e);
            })?;
        }
        self.attributed.extend(self.damage.iter().skip(named).map(|d| (d.source, d.offset)));
        Ok(infos.last().and_then(piece_end))
    }

    /// Walk piece `seq` from byte `from` to the end of its file now; None when it has no file yet.
    fn walk_piece(&mut self, seq: u64, from: u64) -> Result<Option<Walked>, StoreError> {
        let done = self.dir.join(piece_name(seq));
        let Some(mut file) = open_piece(&done, |p| File::open(p)).map_err(crate::error::io("opening", &done))? else {
            return Ok(None);
        };
        let len = file.metadata().map_err(crate::error::io("reading the length of", &done))?.len();
        self.walk = Some(from);
        if len <= from {
            return Ok(Some(Walked::End));
        }
        file.seek(SeekFrom::Start(from)).map_err(crate::error::io("seeking in", &done))?;
        let loc = Arc::new(self.piece_loc(seq));
        let mut blocks = FileBlocks::new(file.take(len - from)).starting_at(from);
        loop {
            let step = match blocks.next_block() {
                None => return Ok(Some(Walked::End)),
                Some(Ok(b)) => {
                    let n = b.len() as u64;
                    let entry = match b.kind {
                        BlockKind::Events => IndexEntry::of_block(0, &b),
                        BlockKind::Records if is_state_block(&b) => {
                            take_state(&mut self.described, &mut self.records, &b, true)?;
                            None
                        }
                        BlockKind::Records => {
                            take_records(&self.described, &mut self.records, &mut self.log, &b)?;
                            None
                        }
                        _ => None,
                    };
                    Ok((n, entry))
                }
                Some(Err(e)) => Err(e),
            };
            let at = blocks.offset();
            match step {
                Ok((n, entry)) => {
                    if let Some(e) = entry {
                        self.log.chunk(e.track_number, e.first_item, e.count);
                        take_chunk(&mut self.tracks, (&self.verdicts, self.run), &loc, at, &e);
                    }
                    self.walk = Some(at + n);
                }
                Err(FileError::Io(e)) => return Err(StoreError::Read(Box::new(e))),
                Err(FileError::Gap { offset, len }) => self.damage.push(Damage::new(seq as usize, offset, len)),
                Err(FileError::Cut { offset, why: Cut::Truncated { len } } | FileError::Truncated { offset, len }) => {
                    self.walk = Some(offset);
                    return Ok(Some(Walked::Stopped { offset, len }));
                }
                Err(_) => {
                    // a block that doesn't read, or one that goes back on one read before: the walk waits before it
                    let offset = self.walk.unwrap_or(from);
                    return Ok(Some(Walked::Stopped { offset, len: len.saturating_sub(offset) }));
                }
            }
        }
    }

    fn piece_loc(&self, seq: u64) -> PieceLoc {
        PieceLoc {
            run: self.run,
            chain: EVENTS_CHAIN,
            home: PieceHome::Dir(self.dir.clone()),
            seq,
        }
    }

    /// Chunks taken, log changes and state records so far.
    fn versions(&self) -> u64 {
        let states: u64 = self.described.tracks.values().map(|d| self.state_changes(d.number.0)).sum();
        self.tracks.values().map(|t| t.version).sum::<u64>() + self.log.all_changes() + states
    }

    /// Records of track `number` read so far when it is a state track, else 0.
    fn state_changes(&self, number: u32) -> u64 {
        let state = self.described.tracks.get(&number).is_some_and(|d| d.repeat.state().is_some());
        if state { self.records(number).len() as u64 } else { 0 }
    }

    /// The live log as read: tracks whose log was damaged.
    pub fn log(&self) -> &LogReader {
        &self.log
    }

    /// The run as read so far: every events track's sealed chunks, and its items the live log holds past them.
    pub fn snapshot(&self) -> RunSnapshot {
        let mut tracks = BTreeMap::new();
        for def in self.described.tracks.values() {
            let TrackKindOwned::Events(kind) = def.kind else { continue };
            let id = track_def_id(def);
            let number = def.number.0;
            let followed = self.tracks.get(&id);
            // a state track's items are puts, in no chunk: they show as open, read by tick and never stable; a logged
            // item's ordinal is provisional, as the follower knows no window
            let open = match state_items(&self.described, &self.records, &self.lost_states, id) {
                Some(items) => Arc::new(state_part(items).0),
                None => self
                    .log
                    .open(number, kind, StoredValues::of(def).len())
                    .map_or_else(|| Arc::clone(&self.empty), |(_, o)| Arc::new(o)),
            };
            let sealed = followed.map_or_else(|| ChunkList::new(self.verdicts.track(self.run, id)), |t| t.sealed.clone());
            let tail = unowned_after(&self.damage, &self.attributed, TrackSnapshot::last_place(&sealed));
            let snap = TrackSnapshot::followed(
                id,
                number,
                self.described.clocks.get(&def.clock.0).map(eventfull_time::Clock::key),
                sealed,
                open,
                followed.map_or(0, |t| t.version) + self.log.changes(number) + self.state_changes(number),
                tail,
            );
            tracks.insert(id, snap);
        }
        // chunks of tracks no describe record read names
        for (id, t) in &self.tracks {
            tracks.entry(*id).or_insert_with(|| {
                let tail = unowned_after(&self.damage, &self.attributed, TrackSnapshot::last_place(&t.sealed));
                TrackSnapshot::followed(*id, t.number, None, t.sealed.clone(), Arc::clone(&self.empty), t.version, tail)
            });
        }
        RunSnapshot { run: self.run, tracks, backfill: None }
    }
}

/// Take the chunk block of index entry `e` at byte `offset` of piece `loc`, unless its track has its items already.
fn take_chunk(
    tracks: &mut BTreeMap<TrackId, Followed>,
    (verdicts, run): (&Arc<VerdictTable>, RunId),
    loc: &Arc<PieceLoc>,
    offset: u64,
    e: &IndexEntry,
) {
    if e.kind != BlockKind::Events {
        return;
    }
    let t = tracks.entry(TrackId(e.track_id)).or_insert_with(|| Followed {
        number: e.track_number,
        sealed: ChunkList::new(verdicts.track(run, TrackId(e.track_id))),
        version: 0,
    });
    if e.first_item < t.sealed.items() && !t.sealed.is_empty() {
        return;
    }
    t.sealed.push(
        ChunkLoc {
            piece: Arc::clone(loc),
            offset,
            unit: e.unit,
            len: e.len,
            first_item: e.first_item,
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
}

/// The number of the first piece in chain folder `dir`; None while there is none.
fn first_piece(dir: &Path) -> Result<Option<u64>, StoreError> {
    let files = match piece_files(dir) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(crate::error::io("listing", dir)(e)),
    };
    Ok(files.iter().filter_map(|p| piece_seq(p)).min())
}

/// The number in a piece file's name.
fn piece_seq(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    name.get(..8)?.parse().ok()
}

/// How the finished piece at `done` ended ([piece_end]); None when that doesn't read.
fn finish_of(done: &Path) -> Option<(CloseReason, Option<PieceId>)> {
    let file = ww_tape_fs::FileSource::open(done).ok()?;
    let t = ww_tape::TapeReader::open(&file).ok()?;
    t.pieces().last().and_then(piece_end)
}

/// What a [Watcher] saw of a followed run.
#[derive(Debug, Clone)]
pub(crate) enum Seen {
    /// Being written, as read now.
    Followed(Arc<RunSnapshot>),
    /// No writer holds it: read it from its files.
    Closed,
}

/// Followers of the runs other processes write in one run root, see the [module docs](self).
#[derive(Default)]
pub(crate) struct Watcher {
    followers: BTreeMap<RunId, RunFollower>,
    /// Run folders seen finished, or not written by anyone: not looked at again
    settled: BTreeSet<RunId>,
    /// The newest failure of each followed run's refresh
    pub(crate) failed: BTreeMap<RunId, StoreError>,
}

impl Watcher {
    /// Look for new runs in `root` and read what the followed ones added. `skip` are runs not to follow (the
    /// store's own), `shown` those the store shows as followed already. Returns what changed.
    pub(crate) fn poll(
        &mut self,
        root: &Path,
        files: &Arc<OpenFiles>,
        verdicts: &Arc<VerdictTable>,
        skip: &BTreeSet<RunId>,
        shown: &BTreeSet<RunId>,
    ) -> Result<Vec<(RunId, Seen)>, StoreError> {
        let listed = std::fs::read_dir(root).map_err(crate::error::io("listing the run root", root))?;
        for e in listed {
            let Some(dir) = e.ok().and_then(|e| RunDir::at(&e.path())) else {
                continue;
            };
            let id = dir.id();
            if skip.contains(&id) || self.followers.contains_key(&id) || self.settled.contains(&id) {
                continue;
            }
            match written(&dir) {
                Some(true) => {
                    self.followers.insert(id, RunFollower::new_in(&dir, Arc::clone(files), Arc::clone(verdicts)));
                }
                Some(false) => {
                    self.settled.insert(id);
                }
                // a folder made a moment ago, or a piece being cut: the next piece comes next
                None => {}
            }
        }
        let mut seen = Vec::new();
        let Self { followers, settled, failed } = self;
        followers.retain(|id, f| {
            if skip.contains(id) {
                return false;
            }
            match f.refresh() {
                Ok(_) if f.closed().is_some() => {
                    seen.push((*id, Seen::Closed));
                    settled.insert(*id);
                    return false;
                }
                Ok(c) if c || !shown.contains(id) => seen.push((*id, Seen::Followed(Arc::new(f.snapshot())))),
                Ok(_) => {}
                Err(e) => {
                    failed.insert(*id, e);
                }
            }
            true
        });
        Ok(seen)
    }
}

/// Whether a piece of the run's events chain is being written; None while it can't be told yet: the chain has no
/// piece, or its newest piece is finished and continued by one not there yet.
fn written(dir: &RunDir) -> Option<bool> {
    let files = piece_files(&dir.events()).ok().filter(|f| !f.is_empty())?;
    if files.iter().any(|p| p.extension().is_some_and(|e| e == "partial")) {
        return Some(true);
    }
    let newest = files.last().expect("not empty, checked above");
    match finish_of(newest) {
        Some((_, Some(_))) => None,
        _ => Some(false),
    }
}
