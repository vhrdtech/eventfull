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
//! A `Watcher` finds such runs in a run root and keeps a follower of each while a writer holds it; a closed run is
//! followed again once a writer holds its writer lock (a reopen). A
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
use ww_tape_fs::piece_name;

use crate::describe::{Described, track_def_id};
use crate::error::StoreError;
use crate::layout::{RunDir, open_piece, piece_files};
use crate::live::{ChunkList, ChunkLoc, OpenChunk, PieceHome, PieceLoc, RunSnapshot, TrackSnapshot};
use crate::livelog::LogReader;
use crate::parts::Stamp;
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
    /// [Self::described] as last shared, and its count of changes then
    shared: (u64, Arc<Described>),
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
    /// Why the chain closed, while its last piece ends at a close that names no next piece: a writer may reopen
    /// it, and the walk goes on from the close
    closed: Option<CloseReason>,
    /// Where piece `seq`'s last close ends, while [Self::closed]: padding after it is no damage
    closed_end: Option<u64>,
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
            shared: (0, Arc::default()),
            records: TrackRecords::new(),
            log: LogReader::default(),
            tracks: BTreeMap::new(),
            seq: None,
            walk: None,
            closed: None,
            closed_end: None,
            damage: Vec::new(),
            attributed: BTreeSet::new(),
            lost_states: LostStates::default(),
            empty: Arc::default(),
        }
    }

    pub fn run(&self) -> RunId {
        self.run
    }

    /// Why the chain's last close closed it, as read now; None while a writer writes on or the walk has not reached
    /// it. A writer may reopen a closed run: a later refresh walks on from the close.
    pub fn closed(&self) -> Option<CloseReason> {
        self.closed
    }

    /// The run's folder; None for a chain folder outside one.
    fn run_dir(&self) -> Option<RunDir> {
        self.dir.parent().and_then(RunDir::at)
    }

    /// What the describe records read so far say.
    pub fn described(&self) -> &Described {
        &self.described
    }

    /// [Self::described] behind an [Arc], copied only when it changed since the last call.
    pub fn described_shared(&mut self) -> Arc<Described> {
        let now = self.described.changes();
        if now != self.shared.0 {
            self.shared = (now, Arc::new(self.described.clone()));
        }
        Arc::clone(&self.shared.1)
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
        if self.closed.is_some() {
            // a writer that reopens the run writes on after the close, then cuts to a next piece
            let len = std::fs::metadata(self.dir.join(piece_name(seq))).map_or(0, |m| m.len());
            if len <= self.walk.unwrap_or(0) && !self.next_there(seq) {
                return Ok(false);
            }
            self.closed = None;
        }
        while self.closed.is_none() {
            let Some(seq) = self.seq else { break };
            let done = self.dir.join(piece_name(seq));
            // a later piece there: this one is done, and what doesn't read in it is damage
            let next = self.next_there(seq);
            let closed = next || finish_of(&done).is_some();
            let end = match self.walk {
                // a piece found closed before any of it was walked is read by its index
                None if closed => self.index_finished(seq, &done)?,
                _ => {
                    let from = self.walk.unwrap_or(0);
                    match self.walk_piece(seq, from)? {
                        Some(Walked::End) if closed => finish_of(&done),
                        // bytes before the last close never change: a block there that doesn't read is damage, as is
                        // one in a piece a later piece follows; after the close a writer may be appending it
                        Some(Walked::Stopped { offset, len }) => match finish_of(&done) {
                            Some(end) if next || end.2.is_some_and(|e| offset < e) => {
                                self.damage.push(Damage::new(seq as usize, offset, len.min(end.2.map_or(len, |e| e - offset))));
                                Some(end)
                            }
                            _ => return Ok(self.changed(before)),
                        },
                        None | Some(_) => return Ok(self.changed(before)),
                    }
                }
            };
            match end {
                Some((_, Some(_), _)) | None => {
                    self.seq = Some(seq + 1);
                    self.walk = None;
                    self.closed_end = None;
                }
                Some((reason, None, close_end)) => {
                    self.closed = Some(reason);
                    // walked on from the close, or from where the walk is when past it
                    self.walk = self.walk.max(close_end);
                    self.closed_end = self.walk;
                }
            }
        }
        Ok(self.changed(before))
    }

    /// Whether a piece after piece `seq` is there, closed or being written.
    fn next_there(&self, seq: u64) -> bool {
        self.dir.join(piece_name(seq + 1)).exists()
    }

    fn changed(&self, before: u64) -> bool {
        self.versions() != before
    }

    /// Piece `seq`, found finished at `path` before any of it was walked, by its index; how it ended.
    fn index_finished(&mut self, seq: u64, path: &Path) -> Result<Option<PieceEnd>, StoreError> {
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
                entries: &mut Vec::new(),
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
        Ok(infos.last().and_then(|p| piece_end(p).map(|(reason, next)| (reason, next, p.closed_end()))))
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
                            take_records(&self.described, (&mut self.records, &mut Vec::new()), &mut self.log, &b)?;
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
                        self.log.chunk(e.number, e.first_item.get(), e.count);
                        take_chunk(&mut self.tracks, (&self.verdicts, self.run), &loc, at, &e);
                    }
                    self.walk = Some(at + n);
                }
                Err(FileError::Io(e)) => return Err(StoreError::Read(Box::new(e))),
                // a close pads its piece: what a reopened session writes comes after the padding
                Err(FileError::Gap { offset, .. }) if Some(offset) == self.closed_end => {}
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
        let states: u64 = self.described.tracks.values().map(|d| self.state_changes(d.number.get())).sum();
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
            let number = def.number.get();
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
                self.described.clocks.get(&def.clock.get()).map(eventfull_time::Clock::key),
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
    let t = tracks.entry(TrackId(e.track_id.get())).or_insert_with(|| Followed {
        number: e.number,
        sealed: ChunkList::new(verdicts.track(run, TrackId(e.track_id.get()))),
        version: 0,
    });
    if e.first_item.get() < t.sealed.items() && !t.sealed.is_empty() {
        return;
    }
    t.sealed.push(
        ChunkLoc {
            piece: Arc::clone(loc),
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

/// How a piece ended at its last close ([piece_end]), and where that close ends in its file.
type PieceEnd = (CloseReason, Option<PieceId>, Option<u64>);

/// How the piece at `done` ended at its last close; None when that doesn't read.
fn finish_of(done: &Path) -> Option<PieceEnd> {
    let file = ww_tape_fs::FileSource::open(done).ok()?;
    let t = ww_tape::TapeReader::open(&file).ok()?;
    let last = t.pieces().last()?;
    piece_end(last).map(|(reason, next)| (reason, next, last.closed_end()))
}

/// What a [Watcher] saw of a followed run.
#[derive(Debug, Clone)]
pub(crate) enum Seen {
    /// Being written, as read now, with its definitions.
    Followed(Arc<RunSnapshot>, Arc<Described>),
    /// No writer holds it: read it from its files.
    Closed,
    /// Seen closed before, its files changed since: a writer reopened it and closed it again between two looks.
    Grown,
}

/// Followers of the runs other processes write in one run root, see the [module docs](self).
#[derive(Default)]
pub(crate) struct Watcher {
    followers: BTreeMap<RunId, RunFollower>,
    /// Run folders seen closed, with the stamp of their files then: followed again once it changes
    settled: BTreeMap<RunId, Stamp>,
    /// The newest failure of each followed run's refresh
    pub(crate) failed: BTreeMap<RunId, StoreError>,
}

impl Watcher {
    /// Run `id`, closed by this process, as its files are now: a change from `stamp` on is a reopen.
    pub(crate) fn settle(&mut self, id: RunId, stamp: Stamp) {
        self.followers.remove(&id);
        self.settled.insert(id, stamp);
    }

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
        let mut seen = Vec::new();
        for e in listed {
            let Some(dir) = e.ok().and_then(|e| RunDir::at(&e.path())) else {
                continue;
            };
            let id = dir.id();
            if skip.contains(&id) || self.followers.contains_key(&id) {
                continue;
            }
            // a closed run is idle while its files keep their stamp; a writer may reopen it at any time
            let was = self.settled.contains_key(&id);
            if was {
                let now = Stamp::of(&dir)?;
                if self.settled.get(&id) == Some(&now) {
                    continue;
                }
                self.settled.insert(id, now);
            }
            match written(&dir) {
                Some(true) => {
                    self.settled.remove(&id);
                    self.followers.insert(id, RunFollower::new_in(&dir, Arc::clone(files), Arc::clone(verdicts)));
                }
                Some(false) if was => seen.push((id, Seen::Grown)),
                Some(false) => _ = self.settled.insert(id, Stamp::of(&dir)?),
                // a folder made a moment ago, or a piece being cut: the next piece comes next
                None => {}
            }
        }
        let Self { followers, settled, failed } = self;
        followers.retain(|id, f| {
            if skip.contains(id) {
                return false;
            }
            // followed on while a writer writes it: one reopening it writes on after the close
            let settles = |f: &RunFollower| -> Result<Option<Stamp>, StoreError> {
                match f.run_dir() {
                    Some(d) if f.closed().is_some() && written(&d) != Some(true) => Stamp::of(&d).map(Some),
                    _ => Ok(None),
                }
            };
            match f.refresh().and_then(|c| Ok((c, settles(f)?))) {
                Ok((_, Some(stamp))) => {
                    seen.push((*id, Seen::Closed));
                    settled.insert(*id, stamp);
                    return false;
                }
                Ok((c, None)) if c || !shown.contains(id) => {
                    seen.push((*id, Seen::Followed(Arc::new(f.snapshot()), f.described_shared())));
                }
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

/// Whether a piece of the run's events chain is being written: the newest has no close that reads (open, or torn by a
/// writer that died), or the run's writer holds it ([writer_holds](crate::recover::writer_holds): a writer that
/// resumed its closed newest piece in place). None while it can't be told yet: the chain has no piece, or its newest
/// piece is closed and continued by one not there yet.
fn written(dir: &RunDir) -> Option<bool> {
    let files = piece_files(&dir.events()).ok().filter(|f| !f.is_empty())?;
    let newest = files.last().expect("not empty, checked above");
    match finish_of(newest) {
        None => Some(true),
        Some((_, Some(_), _)) => None,
        // a probe that fails can't tell: looked at again on the next refresh
        Some((_, None, _)) => crate::recover::writer_holds(dir).ok(),
    }
}
