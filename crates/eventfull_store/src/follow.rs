//! Following a result another process writes, from its files alone.
//!
//! A [ResultFollower] reads the events chain of one result as it grows. Each [refresh](ResultFollower::refresh) takes
//! the pieces in order by number: a piece found finished is read by its index; the piece being written is walked
//! block by block from where the last refresh stopped. The writer writes each block with one write and no buffer, so
//! a walk sees every block the writer wrote. A walk that meets the end of the file inside a block, or damage, waits
//! there: the next refresh reads from that block again. Once the piece is finished (renamed to its final name, or a
//! later piece is there), what still doesn't read is damage ([ResultFollower::damage]) and the walk moves on.
//!
//! [ResultFollower::snapshot] gives the same [ResultSnapshot] a reader in the writer's process gets, without the open
//! chunk: a follower sees an item once its chunk is sealed. Series chains are read with [ChainReader](crate::ChainReader).
//!
//! A `Watcher` finds such results in a result root and keeps a follower of each until it is finished. A
//! [Store](crate::Store) runs one only when [StoreOptions::follow](crate::StoreOptions::follow) asks for it, and never
//! for a result the store itself registered.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{ResultId, TrackId};
use ww_tape::index::IndexEntry;
use ww_tape::piece::piece_name;
use ww_tape::writer::partial_name;
use ww_tape::{BlockKind, Cut, FileBlocks, FileError, FinishState, TrackKindOwned};

use crate::describe::{Described, track_def_id};
use crate::error::StoreError;
use crate::layout::{ResultDir, piece_files};
use crate::live::{ChunkList, ChunkLoc, OpenChunk, PieceLoc, ResultSnapshot, TrackSnapshot};
use crate::livelog::LogReader;
use crate::read::{Damage, Taken, TrackRecords, find_pieces, index_piece, take_describe, take_records};
use crate::sources::OpenFiles;
use crate::write::EVENTS_CHAIN;

/// One events track as a follower holds it.
#[derive(Debug, Default)]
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

/// The events chain of a result another process writes, see the [module docs](self).
pub struct ResultFollower {
    result: ResultId,
    /// The events chain's folder
    dir: PathBuf,
    files: Arc<OpenFiles>,
    described: Described,
    records: TrackRecords,
    /// Items of the live log not in a chunk
    log: LogReader,
    tracks: BTreeMap<TrackId, Followed>,
    /// The piece read next; None until the folder holds one
    seq: Option<u64>,
    /// Where the next block of piece `seq` starts, while it is walked
    walk: Option<u64>,
    /// How the chain ended, once a piece says it did
    finish: Option<FinishState>,
    damage: Vec<Damage>,
    empty: Arc<OpenChunk>,
}

impl ResultFollower {
    /// A follower of the result in `dir`, its finished pieces opened through `files`; nothing is read before
    /// [Self::refresh].
    pub fn new(dir: &ResultDir, files: Arc<OpenFiles>) -> Self {
        ResultFollower {
            result: dir.id(),
            dir: dir.events(),
            files,
            described: Described::default(),
            records: TrackRecords::new(),
            log: LogReader::default(),
            tracks: BTreeMap::new(),
            seq: None,
            walk: None,
            finish: None,
            damage: Vec::new(),
            empty: Arc::default(),
        }
    }

    pub fn result(&self) -> ResultId {
        self.result
    }

    /// How the chain ended (complete or aborted); None while it may go on.
    pub fn finish(&self) -> Option<FinishState> {
        self.finish
    }

    /// What the describe records read so far say.
    pub fn described(&self) -> &Described {
        &self.described
    }

    /// The records of the track numbered `number` read so far, as (tick, item), in the order found.
    pub fn records(&self, number: u32) -> &[(i64, Vec<u8>)] {
        self.records.get(&number).map_or(&[], Vec::as_slice)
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
        while self.finish.is_none() {
            let Some(seq) = self.seq else { break };
            let done = self.dir.join(piece_name(seq));
            // the final name first: a piece found finished then is read whole
            let finished =
                done.exists() || self.dir.join(piece_name(seq + 1)).exists() || partial_name(&self.dir.join(piece_name(seq + 1))).exists();
            let state = match self.walk {
                None if finished => self.index_finished(seq, &done)?,
                _ => {
                    let from = self.walk.unwrap_or(0);
                    match self.walk_piece(seq, from)? {
                        None => return Ok(self.changed(before)),
                        Some(Walked::End) if finished => finish_of(&done),
                        Some(Walked::Stopped { offset, len }) if finished => {
                            self.damage.push(Damage { source: seq as usize, offset, len });
                            finish_of(&done)
                        }
                        Some(_) => return Ok(self.changed(before)),
                    }
                }
            };
            match state {
                Some(FinishState::Continued) | None => {
                    self.seq = Some(seq + 1);
                    self.walk = None;
                }
                Some(s) => self.finish = Some(s),
            }
        }
        Ok(self.changed(before))
    }

    fn changed(&self, before: u64) -> bool {
        self.versions() != before
    }

    /// Piece `seq`, found finished at `path` before any of it was walked, by its index; how it ended.
    fn index_finished(&mut self, seq: u64, path: &Path) -> Result<Option<FinishState>, StoreError> {
        let loc = Arc::new(self.piece_loc(seq));
        let src = self.files.get(path)?;
        let source = seq as usize;
        let (infos, _, found) = find_pieces(&*src, source, true, &mut self.damage)?;
        for (info, found) in infos.iter().zip(&found) {
            let Some(found) = found else { continue };
            let into = Taken {
                described: &mut self.described,
                records: &mut self.records,
                log: &mut self.log,
                damage: &mut self.damage,
            };
            let tracks = &mut self.tracks;
            index_piece(&*src, source, info, found, into, |e| take_chunk(tracks, &loc, info.start + e.offset, e))?;
        }
        Ok(infos.last().and_then(|p| p.finish.as_ref().map(|(f, _)| f.state).or(p.tail.map(|t| t.state))))
    }

    /// Walk piece `seq` from byte `from` to the end of its file now; None when it has no file yet.
    fn walk_piece(&mut self, seq: u64, from: u64) -> Result<Option<Walked>, StoreError> {
        let done = self.dir.join(piece_name(seq));
        let Some(mut file) = open_either(&done)? else { return Ok(None) };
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
                        BlockKind::Describe => {
                            take_describe(&mut self.described, &mut self.records, &b)?;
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
                        take_chunk(&mut self.tracks, &loc, at, &e);
                    }
                    self.walk = Some(at + n);
                }
                Err(FileError::Io(e)) => return Err(StoreError::Read(Box::new(e))),
                Err(FileError::Gap { offset, len }) => self.damage.push(Damage { source: seq as usize, offset, len }),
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
            result: self.result,
            chain: EVENTS_CHAIN,
            dir: self.dir.clone(),
            seq,
        }
    }

    /// Chunks taken and log changes so far.
    fn versions(&self) -> u64 {
        self.tracks.values().map(|t| t.version).sum::<u64>() + self.log.all_changes()
    }

    /// The live log as read: tracks whose log was damaged.
    pub fn log(&self) -> &LogReader {
        &self.log
    }

    /// The result as read so far: every events track's sealed chunks, and its items the live log holds past them.
    pub fn snapshot(&self) -> ResultSnapshot {
        let mut tracks = BTreeMap::new();
        for def in self.described.tracks.values() {
            let TrackKindOwned::Events(kind) = def.kind else { continue };
            let id = track_def_id(def);
            let number = def.number.0;
            let followed = self.tracks.get(&id);
            let open = self.log.open(number, kind).map_or_else(|| Arc::clone(&self.empty), |(_, o)| Arc::new(o));
            let snap = TrackSnapshot {
                id,
                number,
                sealed: followed.map(|t| t.sealed.clone()).unwrap_or_default(),
                open,
                version: followed.map_or(0, |t| t.version) + self.log.changes(number),
            };
            tracks.insert(id, snap);
        }
        // chunks of tracks no describe record read names
        for (id, t) in &self.tracks {
            tracks.entry(*id).or_insert_with(|| TrackSnapshot {
                id: *id,
                number: t.number,
                sealed: t.sealed.clone(),
                open: Arc::clone(&self.empty),
                version: t.version,
            });
        }
        ResultSnapshot { result: self.result, tracks, backfill: None }
    }
}

/// Take the chunk block of index entry `e` at byte `offset` of piece `loc`, unless its track has its items already.
fn take_chunk(tracks: &mut BTreeMap<TrackId, Followed>, loc: &Arc<PieceLoc>, offset: u64, e: &IndexEntry) {
    if e.kind != BlockKind::Events {
        return;
    }
    let t = tracks
        .entry(TrackId(e.track_id))
        .or_insert_with(|| Followed { number: e.track_number, ..Followed::default() });
    if e.first_item < t.sealed.items() && !t.sealed.is_empty() {
        return;
    }
    t.sealed.push(ChunkLoc {
        piece: Arc::clone(loc),
        offset,
        len: e.len,
        first_item: e.first_item,
        count: e.count,
        first_tick: e.first_tick,
        last_tick: e.last_tick,
        latest_end: e.latest_end,
    });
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

/// The piece at `done` (its final name) or its partial file, whichever opens; None when neither is there.
fn open_either(done: &Path) -> Result<Option<File>, StoreError> {
    let partial = partial_name(done);
    // renamed between the two opens: the final name is tried again
    for path in [done, partial.as_path(), done] {
        match File::open(path) {
            Ok(f) => return Ok(Some(f)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(crate::error::io("opening", path)(e)),
        }
    }
    Ok(None)
}

/// How the finished piece at `done` ended, by its tail; None when that doesn't read.
fn finish_of(done: &Path) -> Option<FinishState> {
    let file = File::open(done).ok()?;
    let t = ww_tape::TapeReader::open(&file).ok()?;
    t.pieces().last().and_then(|p| p.finish.as_ref().map(|(f, _)| f.state).or(p.tail.map(|t| t.state)))
}

/// What a [Watcher] saw of a followed result.
#[derive(Debug, Clone)]
pub(crate) enum Seen {
    /// Being written, as read now.
    Followed(Arc<ResultSnapshot>),
    /// Finished: read it from its files.
    Finished,
}

/// Followers of the results other processes write in one result root, see the [module docs](self).
#[derive(Default)]
pub(crate) struct Watcher {
    followers: BTreeMap<ResultId, ResultFollower>,
    /// Result folders seen finished, or not written by anyone: not looked at again
    settled: BTreeSet<ResultId>,
    /// The newest failure of each followed result's refresh
    pub(crate) failed: BTreeMap<ResultId, StoreError>,
}

impl Watcher {
    /// Look for new results in `root` and read what the followed ones added. `skip` are results not to follow (the
    /// store's own), `shown` those the store shows as followed already. Returns what changed.
    pub(crate) fn poll(
        &mut self,
        root: &Path,
        files: &Arc<OpenFiles>,
        skip: &BTreeSet<ResultId>,
        shown: &BTreeSet<ResultId>,
    ) -> Result<Vec<(ResultId, Seen)>, StoreError> {
        let listed = std::fs::read_dir(root).map_err(crate::error::io("listing the result root", root))?;
        for e in listed {
            let Some(dir) = e.ok().and_then(|e| ResultDir::at(&e.path())) else {
                continue;
            };
            let id = dir.id();
            if skip.contains(&id) || self.followers.contains_key(&id) || self.settled.contains(&id) {
                continue;
            }
            match written(&dir) {
                Some(true) => {
                    self.followers.insert(id, ResultFollower::new(&dir, Arc::clone(files)));
                }
                Some(false) => {
                    self.settled.insert(id);
                }
                // a folder made a moment ago, or a piece being cut: the next piece comes next
                None => {}
            }
        }
        let mut seen = Vec::new();
        let Watcher { followers, settled, failed } = self;
        followers.retain(|id, f| {
            if skip.contains(id) {
                return false;
            }
            match f.refresh() {
                Ok(_) if f.finish().is_some() => {
                    seen.push((*id, Seen::Finished));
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

/// Whether a piece of the result's events chain is being written; None while it can't be told yet: the chain has no
/// piece, or its newest piece is finished and continued by one not there yet.
fn written(dir: &ResultDir) -> Option<bool> {
    let files = piece_files(&dir.events()).ok().filter(|f| !f.is_empty())?;
    if files.iter().any(|p| p.extension().is_some_and(|e| e == "partial")) {
        return Some(true);
    }
    let newest = files.last().expect("not empty, checked above");
    match finish_of(newest) {
        Some(FinishState::Continued) => None,
        _ => Some(false),
    }
}
