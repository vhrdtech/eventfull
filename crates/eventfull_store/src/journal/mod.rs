//! The store journal of a run root: every session's entries merged into current pointers and run statuses.
//!
//! Each store session appends to its own file, `<runs>/journal/<session>.wwt`, made at its first entry; a session
//! opened again with the same number appends a new run to it. Every run starts with a
//! [JournalKind::Format] entry.
//!
//! The merged state does not depend on the order the files are read in: a track's pointer and a run's status
//! are those of the entry with the largest [JournalStamp] `(lamport, session, place in its file)`. Files are read
//! from where the last read stopped. gc, with the store to itself, compacts: it writes the merged state as
//! [JournalKind::Snapshot] entries to its own file and removes the others.
//!
//! An entry this build doesn't know, a newer format, damage before the end of a file or a file that doesn't open
//! makes the state unsure (`JournalState::unsure`): readers go on with what they know, gc refuses to collect.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

mod entry;

pub use entry::{
    JOURNAL_ENTRY_PATH, JOURNAL_FORMAT, JournalEntry, JournalEntryOwned, JournalKind, JournalKindOwned, JournalStamp, Layer, PointerState,
    PointerStateOwned, RunExtent, RunExtentOwned, RunState, RunStatus, RunTimes, RunTimesOwned,
};

use eventfull_core::{RunId, TrackId};
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, FileBlocks, FileError};

use crate::error::{StoreError, io};

/// Folder of the journal files in the run root.
pub const JOURNAL_DIR: &str = "journal";
/// The record track of journal entries.
pub(crate) const JOURNAL_TRACK: u32 = 1;
/// The clock of journal records: nanoseconds since the Unix epoch, as the entry's `wall`.
pub(crate) const JOURNAL_CLOCK: u32 = 1;
/// Most layers of one pointer; an entry with more is damage.
pub const LAYERS_MAX: usize = 64;
/// Most tracks one pointer entry names; a call with more writes several entries, an entry read with more is damage.
pub const POINTER_TRACKS_MAX: usize = 4096;
/// Most runs one collection entry, and most runs or pointers one snapshot entry, names.
pub const ENTRY_ITEMS_MAX: usize = 4096;
/// Most clocks one extent names when read, whatever the settings of the store that wrote it: an entry with more is
/// damage. A store journals extents of at most [StoreOptions::extent_clocks_max](crate::StoreOptions), up to this.
pub const EXTENT_CLOCKS_MAX: usize = 65_536;
/// Default of [StoreOptions::extent_clocks_max](crate::StoreOptions): a run with more clocks journals no extent.
pub const EXTENT_CLOCKS_DEFAULT: usize = 4096;
/// Most runs one times entry names.
pub const TIMES_RUNS_MAX: usize = 256;
/// Most bytes of the runs of one times entry gc writes: they are split by bytes, at most [TIMES_RUNS_MAX] each.
///
/// One run's times with an extent of [EXTENT_CLOCKS_MAX] clocks take about 2 MiB, so every run fits one entry.
pub const TIMES_ENTRY_BYTES_MAX: usize = 16 << 20;
/// Largest lamport taken from a file: far more entries than any root holds, far from where a counter wraps.
pub const LAMPORT_MAX: u64 = 1 << 62;

/// A journal file's name.
pub(crate) fn journal_name(session: u64) -> String {
    format!("{session:016x}.wwt")
}

/// The session of a journal file's name.
fn session_of(path: &Path) -> Option<u64> {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".wwt"))
        .filter(|s| s.len() == 16)
        .and_then(|s| u64::from_str_radix(s, 16).ok())
}

/// The journal entries of a run root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalRead {
    /// Each session's entries, in the order written.
    pub sessions: BTreeMap<u64, Vec<JournalEntryOwned>>,
    /// Where a session's journal stopped at damage: session, byte offset.
    pub damage: Vec<(u64, u64)>,
}

/// Why the merged state may miss what a journal says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsure {
    /// The file doesn't read on from this offset.
    Damage { offset: u64 },
    /// An entry of a kind this build doesn't know.
    UnknownEntry,
    /// A run of a format newer than [JOURNAL_FORMAT].
    NewerFormat { version: u32 },
    /// The file didn't open at the last look.
    Unopened,
}

/// The journal files of a run root, by session.
fn journal_files(dir: &Path) -> Result<Vec<(u64, PathBuf)>, StoreError> {
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(io("listing the journal", dir)(e)),
    };
    for e in entries {
        let path = e.map_err(io("listing the journal", dir))?.path();
        if let Some(session) = session_of(&path) {
            out.push((session, path));
        }
    }
    out.sort();
    Ok(out)
}

/// Where the read of one journal file got to.
#[derive(Debug, Clone, Copy, Default)]
struct FileSeen {
    /// Offset after the last whole block taken in
    resume: u64,
    /// Entries taken in: the place of the next one
    entries: u64,
}

/// How a read of one file ended.
enum ReadEnd {
    /// At the end of what is there, or at a block cut by the end of the file (one being written)
    End,
    Damage(u64),
}

/// Read `path` from `seen` on, handing each entry and its place to `take`; `seen` moves past every whole block read.
fn read_from(path: &Path, seen: &mut FileSeen, mut take: impl FnMut(u64, JournalEntryOwned)) -> Result<ReadEnd, std::io::Error> {
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(seen.resume))?;
    let mut blocks = FileBlocks::new(std::io::BufReader::new(file)).starting_at(seen.resume);
    let mut buf = Vec::new();
    loop {
        let (len, entries) = match blocks.next_block() {
            None => return Ok(ReadEnd::End),
            Some(Err(FileError::Truncated { .. } | FileError::Cut { why: ww_tape::Cut::Truncated { .. }, .. })) => {
                return Ok(ReadEnd::End);
            }
            Some(Err(_)) => return Ok(ReadEnd::Damage(seen.resume)),
            Some(Ok(b)) => {
                let at = seen.resume;
                let mut entries = Vec::new();
                if b.kind == BlockKind::Records {
                    let Ok(decoded) = b.decode(&mut buf) else {
                        return Ok(ReadEnd::Damage(at));
                    };
                    for r in decoded.records() {
                        let Ok(r) = r else { return Ok(ReadEnd::Damage(at)) };
                        if r.track != ww_tape::RecordTrack::Data(ww_tape::TrackNum::new(JOURNAL_TRACK)) {
                            continue;
                        }
                        match JournalEntryOwned::from_ww_bytes_owned(r.item) {
                            Ok(e) if within_limits(&e) => entries.push(e),
                            _ => return Ok(ReadEnd::Damage(at)),
                        }
                    }
                }
                (b.len() as u64, entries)
            }
        };
        let at = blocks.offset();
        for e in entries {
            take(seen.entries, e);
            seen.entries += 1;
        }
        seen.resume = at.saturating_add(len);
    }
}

/// Whether an entry read from a file keeps to the limits a writer keeps to.
fn within_limits(e: &JournalEntryOwned) -> bool {
    let stamp_ok = |s: &JournalStamp| s.lamport <= LAMPORT_MAX;
    e.lamport <= LAMPORT_MAX
        && match &e.kind {
            JournalKindOwned::SetPointer { tracks, layers } => tracks.len() <= POINTER_TRACKS_MAX && layers.len() <= LAYERS_MAX,
            JournalKindOwned::Collected { runs } => runs.len() <= ENTRY_ITEMS_MAX,
            JournalKindOwned::Snapshot { pointers, runs } => {
                pointers.len() <= ENTRY_ITEMS_MAX
                    && runs.len() <= ENTRY_ITEMS_MAX
                    && pointers.iter().all(|p| p.layers.len() <= LAYERS_MAX && stamp_ok(&p.stamp))
                    && runs.iter().all(|r| stamp_ok(&r.stamp))
            }
            JournalKindOwned::Extent { spans, .. } => spans.len() <= EXTENT_CLOCKS_MAX,
            JournalKindOwned::Times { runs } => {
                runs.len() <= TIMES_RUNS_MAX
                    && runs.iter().all(|r| {
                        r.started.is_none_or(|s| stamp_ok(&s))
                            && r.finished.is_none_or(|s| stamp_ok(&s))
                            && r.extent.as_ref().is_none_or(|e| stamp_ok(&e.stamp) && e.spans.len() <= EXTENT_CLOCKS_MAX)
                    })
            }
            JournalKindOwned::Format { .. }
            | JournalKindOwned::Started { .. }
            | JournalKindOwned::Finished { .. }
            | JournalKindOwned::Deleted { .. }
            | JournalKindOwned::Unknown(_) => true,
            JournalKindOwned::Forced { by, .. } => by.len() <= ENTRY_ITEMS_MAX,
            JournalKindOwned::Straightened { of, .. } => of.len() <= ENTRY_ITEMS_MAX,
        }
}

/// Read every journal file in `dir`; a journal that doesn't read to its end is damage of its session.
pub(crate) fn read_journals(dir: &Path) -> Result<JournalRead, StoreError> {
    let mut out = JournalRead::default();
    for (session, path) in journal_files(dir)? {
        let entries = out.sessions.entry(session).or_default();
        match read_from(&path, &mut FileSeen::default(), |_, e| entries.push(e)) {
            Ok(ReadEnd::End) => {}
            Ok(ReadEnd::Damage(at)) => out.damage.push((session, at)),
            Err(_) => out.damage.push((session, 0)),
        }
    }
    Ok(out)
}

/// A track's current pointer and the entry that set it; a cleared pointer keeps its stamp, so an older entry read
/// later still loses.
#[derive(Debug, Clone)]
pub(crate) struct Pointer {
    stamp: JournalStamp,
    pub layers: Vec<Layer>,
}

/// Every track's current pointer, shared: a reader keeps the map of one moment, a later change copies it.
pub(crate) type Pointers = std::sync::Arc<BTreeMap<TrackId, Pointer>>;

/// The merged journal of a run root, see the [module docs](self).
#[derive(Debug, Default)]
pub(crate) struct JournalState {
    files: BTreeMap<u64, FileSeen>,
    /// The largest lamport of any entry taken in
    lamport: u64,
    pointers: Pointers,
    /// When each run started and finished and what it took, by the stamps of the entries saying so; kept through
    /// compaction ([JournalKind::Times]), dropped once the run is collected
    times: BTreeMap<RunId, RunTimesOwned>,
    /// The run each run was straightened into ([JournalKind::Straightened]); kept through compaction while that run
    /// is not collected
    straightened: BTreeMap<RunId, RunId>,
    /// The tracks whose pointer names each run
    named: BTreeMap<RunId, BTreeSet<TrackId>>,
    runs: BTreeMap<RunId, (JournalStamp, RunStatus)>,
    unsure: BTreeMap<u64, Unsure>,
    /// Counts every change of the pointers and statuses
    version: u64,
}

impl JournalState {
    /// Take in what the files in `dir` gained since the last call.
    pub fn refresh(&mut self, dir: &Path) -> Result<(), StoreError> {
        for (session, path) in journal_files(dir)? {
            let Ok(meta) = std::fs::metadata(&path) else {
                // read again at the next look; until then the state may miss what it says
                self.unsure.entry(session).or_insert(Unsure::Unopened);
                continue;
            };
            let len = meta.len();
            let mut seen = self.files.get(&session).copied().unwrap_or_default();
            if matches!(self.unsure.get(&session), Some(Unsure::Damage { .. })) {
                continue;
            }
            if len == seen.resume {
                if self.unsure.get(&session) == Some(&Unsure::Unopened) {
                    self.unsure.remove(&session);
                }
                continue;
            }
            let mut taken = Vec::new();
            match read_from(&path, &mut seen, |seq, e| taken.push((seq, e))) {
                Ok(end) => {
                    if self.unsure.get(&session) == Some(&Unsure::Unopened) {
                        self.unsure.remove(&session);
                    }
                    if let ReadEnd::Damage(offset) = end {
                        self.unsure.insert(session, Unsure::Damage { offset });
                    }
                }
                // read again at the next look; what was read is kept
                Err(_) => {
                    self.unsure.entry(session).or_insert(Unsure::Unopened);
                }
            }
            for (seq, e) in taken {
                self.apply(session, JournalStamp { lamport: e.lamport, session, seq }, e.kind);
            }
            self.files.insert(session, seen);
        }
        Ok(())
    }

    /// The number of entries of `session`'s file taken in: the place of its next entry.
    pub fn entries_of(&self, session: u64) -> u64 {
        self.files.get(&session).map_or(0, |f| f.entries)
    }

    /// Forget sessions whose files gc removed after compacting them.
    pub fn forget(&mut self, sessions: &BTreeSet<u64>) {
        self.files.retain(|s, _| !sessions.contains(s));
        self.unsure.retain(|s, _| !sessions.contains(s));
    }

    /// The lamport of the next entry this session writes.
    pub fn next_lamport(&self) -> u64 {
        self.lamport.saturating_add(1)
    }

    /// Take in an entry of `session` with `stamp`.
    pub fn apply(&mut self, session: u64, stamp: JournalStamp, kind: JournalKindOwned) {
        self.lamport = self.lamport.max(stamp.lamport);
        match kind {
            JournalKindOwned::Format { version } => {
                if version > JOURNAL_FORMAT {
                    self.unsure.insert(session, Unsure::NewerFormat { version });
                }
            }
            JournalKindOwned::SetPointer { tracks, layers } => {
                for track in tracks {
                    self.set_pointer(track, stamp, &layers);
                }
            }
            JournalKindOwned::Started { run } => {
                let t = self.times_of(run);
                t.started = t.started.max(Some(stamp));
                self.set_status(run, stamp, RunStatus::Live);
            }
            JournalKindOwned::Deleted { run } => self.set_status(run, stamp, RunStatus::Deleted),
            JournalKindOwned::Collected { runs } => {
                for r in runs {
                    self.set_status(r, stamp, RunStatus::Collected);
                }
            }
            JournalKindOwned::Snapshot { pointers, runs } => {
                for p in pointers {
                    self.lamport = self.lamport.max(p.stamp.lamport);
                    self.set_pointer(p.track, p.stamp, &p.layers);
                }
                for r in runs {
                    self.lamport = self.lamport.max(r.stamp.lamport);
                    if matches!(r.status, RunStatus::Unknown(_)) {
                        self.unsure.entry(session).or_insert(Unsure::UnknownEntry);
                    } else {
                        self.set_status(r.run, r.stamp, r.status);
                    }
                }
            }
            JournalKindOwned::Finished { run, .. } => {
                let t = self.times_of(run);
                t.finished = t.finished.max(Some(stamp));
            }
            JournalKindOwned::Extent { run, covers, spans } => {
                if self.status(run) != RunStatus::Collected {
                    self.set_extent(run, RunExtentOwned { stamp, covers, spans });
                }
            }
            JournalKindOwned::Times { runs } => {
                for r in runs {
                    if self.status(r.run) == RunStatus::Collected {
                        continue;
                    }
                    let t = self.times_of(r.run);
                    t.started = t.started.max(r.started);
                    t.finished = t.finished.max(r.finished);
                    if let Some(e) = r.extent {
                        self.lamport = self.lamport.max(e.stamp.lamport);
                        self.set_extent(r.run, e);
                    }
                }
            }
            // a record for people: the Collected entry after it changes the status
            JournalKindOwned::Forced { .. } => {}
            JournalKindOwned::Straightened { into, of } => {
                for run in of {
                    self.straightened.insert(run, into);
                }
            }
            JournalKindOwned::Unknown(_) => {
                self.unsure.entry(session).or_insert(Unsure::UnknownEntry);
            }
        }
    }

    fn set_pointer(&mut self, track: TrackId, stamp: JournalStamp, layers: &[Layer]) {
        if self.pointers.get(&track).is_some_and(|p| p.stamp >= stamp) {
            return;
        }
        let old = std::sync::Arc::make_mut(&mut self.pointers).insert(track, Pointer { stamp, layers: layers.to_vec() });
        for l in old.iter().flat_map(|p| &p.layers) {
            if let Some(n) = self.named.get_mut(&l.run) {
                n.remove(&track);
                if n.is_empty() {
                    self.named.remove(&l.run);
                }
            }
        }
        for l in layers {
            self.named.entry(l.run).or_default().insert(track);
        }
        self.version += 1;
    }

    fn set_status(&mut self, run: RunId, stamp: JournalStamp, status: RunStatus) {
        if self.runs.get(&run).is_some_and(|(s, _)| *s >= stamp) {
            return;
        }
        self.runs.insert(run, (stamp, status));
        if status == RunStatus::Collected {
            self.times.remove(&run);
        }
        self.version += 1;
    }

    /// The layers of `track`'s current pointer, oldest first; empty when it has none.
    pub fn layers(&self, track: TrackId) -> &[Layer] {
        self.pointers.get(&track).map_or(&[], |p| &p.layers)
    }

    /// Every track with a current pointer and its layers.
    pub fn pointers(&self) -> BTreeMap<TrackId, Vec<Layer>> {
        self.pointers
            .iter()
            .filter(|(_, p)| !p.layers.is_empty())
            .map(|(t, p)| (*t, p.layers.clone()))
            .collect()
    }

    /// Every track's pointer at this moment, shared: O(1).
    pub fn pointers_shared(&self) -> Pointers {
        std::sync::Arc::clone(&self.pointers)
    }

    /// Whether the journal names `run`: started, deleted or collected.
    pub fn knows(&self, run: RunId) -> bool {
        self.runs.contains_key(&run)
    }

    /// Whether run `input` was finished before run `reader` started, as the journal shows it: then what `reader`
    /// read of it is what it holds now. False when the journal doesn't say: an entry not read, a journal of a build
    /// that kept no times.
    ///
    /// The order is of lamports, and what it proves is this: a store refreshes the journal before it journals a run's
    /// start, so a finish written to disk before that refresh has a smaller lamport than the start. A finish written
    /// after it, by another session, comes from a session that had not read the start, and its lamport may still be
    /// the smaller: then the input was finishing while the reader began, and this says "before" though the reader
    /// may have read it unfinished. Within one session the order is exact.
    pub fn finished_before(&self, input: RunId, reader: RunId) -> bool {
        let finished = self.times.get(&input).and_then(|t| t.finished);
        let started = self.times.get(&reader).and_then(|t| t.started);
        match (finished, started) {
            (Some(f), Some(s)) if f.session == s.session => f.seq < s.seq,
            (Some(f), Some(s)) => f.lamport < s.lamport,
            _ => false,
        }
    }

    /// What finished run `run` covers and the span its items take on each clock, as journaled; None when the
    /// journal holds no extent of it.
    pub fn extent(&self, run: RunId) -> Option<&RunExtentOwned> {
        self.times.get(&run).and_then(|t| t.extent.as_ref())
    }

    fn times_of(&mut self, run: RunId) -> &mut RunTimesOwned {
        self.times
            .entry(run)
            .or_insert_with(|| RunTimesOwned { run, started: None, finished: None, extent: None })
    }

    fn set_extent(&mut self, run: RunId, e: RunExtentOwned) {
        let t = self.times_of(run);
        if t.extent.as_ref().is_none_or(|old| old.stamp < e.stamp) {
            t.extent = Some(e);
        }
    }

    /// A track whose current pointer names `run`, the first by id.
    pub fn named_by(&self, run: RunId) -> Option<TrackId> {
        self.named.get(&run).and_then(|t| t.first().copied())
    }

    /// The status of run `run` and the entry that set it; None for a run the journal never named.
    pub fn status_of(&self, run: RunId) -> Option<(RunStatus, JournalStamp)> {
        self.runs.get(&run).map(|(stamp, status)| (*status, *stamp))
    }

    /// Every run the journal names as started and not collected.
    pub fn started(&self) -> impl Iterator<Item = RunId> + '_ {
        self.times.keys().copied()
    }

    /// The status of `run`; one the journal doesn't name is live.
    pub fn status(&self, run: RunId) -> RunStatus {
        self.runs.get(&run).map_or(RunStatus::Live, |(_, s)| *s)
    }

    /// The run a straighten wrote from run `run` ([JournalKind::Straightened]), whatever its status; None when no
    /// straighten of it completed.
    pub fn straightened_into(&self, run: RunId) -> Option<RunId> {
        self.straightened.get(&run).copied()
    }

    pub fn is_deleted(&self, run: RunId) -> bool {
        self.status(run) == RunStatus::Deleted
    }

    /// Deleted runs, not collected.
    pub fn deleted(&self) -> Vec<RunId> {
        self.runs.iter().filter(|(_, (_, s))| *s == RunStatus::Deleted).map(|(r, _)| *r).collect()
    }

    /// A session whose journal the state may not hold all of, and why.
    pub fn unsure(&self) -> Option<(u64, Unsure)> {
        self.unsure.iter().next().map(|(s, u)| (*s, *u))
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// The merged state as snapshot entries of at most [ENTRY_ITEMS_MAX] items each. Collected runs are left out:
    /// their files are gone, and an older entry naming them is in no file kept.
    pub fn snapshot_entries(&self) -> Vec<JournalKindOwned> {
        let pointers: Vec<PointerStateOwned> = self
            .pointers
            .iter()
            .map(|(track, p)| PointerStateOwned { track: *track, stamp: p.stamp, layers: p.layers.clone() })
            .collect();
        let runs: Vec<RunState> = self
            .runs
            .iter()
            .filter(|(_, (_, s))| *s != RunStatus::Collected)
            .map(|(run, (stamp, status))| RunState { run: *run, stamp: *stamp, status: *status })
            .collect();
        let mut out = Vec::new();
        for part in pointers.chunks(ENTRY_ITEMS_MAX) {
            out.push(JournalKindOwned::Snapshot { pointers: part.to_vec(), runs: Vec::new() });
        }
        for part in runs.chunks(ENTRY_ITEMS_MAX) {
            out.push(JournalKindOwned::Snapshot { pointers: Vec::new(), runs: part.to_vec() });
        }
        let mut part: Vec<RunTimesOwned> = Vec::new();
        let mut bytes = 0;
        for t in self.times.values() {
            // an entry that doesn't encode fails the journal write that follows, with its cause
            let len = t.to_ww_bytes_owned().map_or(0, |b| b.len());
            if !part.is_empty() && (part.len() == TIMES_RUNS_MAX || bytes + len > TIMES_ENTRY_BYTES_MAX) {
                out.push(JournalKindOwned::Times { runs: std::mem::take(&mut part) });
                bytes = 0;
            }
            bytes += len;
            part.push(t.clone());
        }
        if !part.is_empty() {
            out.push(JournalKindOwned::Times { runs: part });
        }
        let mut into: BTreeMap<RunId, Vec<RunId>> = BTreeMap::new();
        for (of, to) in &self.straightened {
            if self.status(*to) != RunStatus::Collected {
                into.entry(*to).or_default().push(*of);
            }
        }
        for (to, of) in into {
            for part in of.chunks(ENTRY_ITEMS_MAX) {
                out.push(JournalKindOwned::Straightened { into: to, of: part.to_vec() });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: 0 }
    }

    fn stamp(lamport: u64, session: u64, seq: u64) -> JournalStamp {
        JournalStamp { lamport, session, seq }
    }

    fn set(track: u64, runs: &[u8]) -> JournalKindOwned {
        JournalKindOwned::SetPointer {
            tracks: vec![TrackId(track)],
            layers: runs.iter().map(|r| Layer { run: id(*r), range: None }).collect(),
        }
    }

    #[test]
    fn times_are_split_by_bytes_and_read_back_whole() {
        let span = |i: u64| eventfull_time::ClockSpan {
            clock: eventfull_time::ClockKey(i),
            span: eventfull_time::TickSpan::new(
                eventfull_time::Tick(-i.cast_signed() << 36),
                eventfull_time::Tick((i.cast_signed() + 1) << 36),
            )
            .expect("ordered"),
        };
        let mut s = JournalState::default();
        // fewer runs than an entry holds by count: a split comes from the bytes
        for r in 0..250u64 {
            let run = RunId { record: [(r % 256) as u8; 16], nonce: r };
            let spans: Vec<_> = (0..EXTENT_CLOCKS_DEFAULT as u64).map(|i| span(i * 7919 + r)).collect();
            s.apply(1, stamp(r + 1, 1, r), JournalKindOwned::Extent { run, covers: None, spans });
        }
        let entries = s.snapshot_entries();
        let times: Vec<&JournalKindOwned> = entries.iter().filter(|e| matches!(e, JournalKindOwned::Times { .. })).collect();
        assert!(times.len() > 1, "{} entries", times.len());
        let mut back = JournalState::default();
        for (i, e) in entries.iter().enumerate() {
            let JournalKindOwned::Times { runs } = e else { continue };
            assert!(runs.len() <= TIMES_RUNS_MAX);
            let bytes: usize = runs.iter().map(|t| t.to_ww_bytes_owned().expect("encodes").len()).sum();
            assert!(bytes <= TIMES_ENTRY_BYTES_MAX, "{bytes} bytes");
            let entry = JournalEntryOwned { wall: eventfull_time::Tick(0), lamport: 1000, kind: e.clone() };
            assert!(within_limits(&entry), "a reader takes it");
            back.apply(2, stamp(1000, 2, i as u64), e.clone());
        }
        assert_eq!(back.times, s.times, "every run's extent, whole");
    }

    #[test]
    fn a_straighten_stays_through_compaction_while_its_run_is_not_collected() {
        let mut s = JournalState::default();
        s.apply(1, stamp(1, 1, 0), JournalKindOwned::Straightened { into: id(9), of: vec![id(1), id(2)] });
        s.apply(1, stamp(2, 1, 1), JournalKindOwned::Straightened { into: id(8), of: vec![id(3)] });
        s.apply(1, stamp(3, 1, 2), JournalKindOwned::Collected { runs: vec![id(1), id(2), id(8)] });
        let mut back = JournalState::default();
        for (i, e) in s.snapshot_entries().into_iter().enumerate() {
            back.apply(2, stamp(10, 2, i as u64), e);
        }
        assert_eq!(back.straightened_into(id(1)), Some(id(9)), "kept after its sources are collected");
        assert_eq!(back.straightened_into(id(2)), Some(id(9)));
        assert_eq!(back.straightened_into(id(3)), None, "dropped once the run it went into is collected");
    }

    #[test]
    fn the_largest_stamp_wins_in_any_order() {
        let entries = [
            (stamp(1, 1, 0), set(5, &[1])),
            (stamp(2, 1, 1), set(5, &[2])),
            (stamp(2, 2, 0), set(5, &[3])),
            (stamp(3, 2, 1), set(6, &[3])),
            (stamp(4, 1, 2), JournalKindOwned::Deleted { run: id(1) }),
            (stamp(5, 2, 2), JournalKindOwned::Started { run: id(1) }),
        ];
        let mut forward = JournalState::default();
        let mut backward = JournalState::default();
        for (s, k) in entries.iter().cloned() {
            forward.apply(s.session, s, k);
        }
        for (s, k) in entries.iter().rev().cloned() {
            backward.apply(s.session, s, k);
        }
        for state in [&forward, &backward] {
            assert_eq!(state.layers(TrackId(5)), [Layer { run: id(3), range: None }]);
            assert_eq!(state.named_by(id(1)), None, "a moved pointer no longer names its old run");
            assert_eq!(state.named_by(id(3)), Some(TrackId(5)));
            assert_eq!(state.status(id(1)), RunStatus::Live, "a later start makes a deleted run live again");
            assert_eq!(state.next_lamport(), 6);
        }
    }

    #[test]
    fn a_cleared_pointer_names_nothing_and_keeps_its_stamp() {
        let mut s = JournalState::default();
        s.apply(1, stamp(1, 1, 0), set(5, &[1]));
        s.apply(1, stamp(3, 1, 1), set(5, &[]));
        s.apply(2, stamp(2, 2, 0), set(5, &[2]));
        assert_eq!(s.layers(TrackId(5)), []);
        assert_eq!(s.named_by(id(2)), None, "the older entry read later loses");
        assert!(s.pointers().is_empty());
    }

    #[test]
    fn a_snapshot_restores_the_state_it_was_made_of() {
        let mut s = JournalState::default();
        s.apply(1, stamp(1, 1, 0), set(5, &[1]));
        s.apply(1, stamp(2, 1, 1), JournalKindOwned::Deleted { run: id(2) });
        s.apply(1, stamp(3, 1, 2), JournalKindOwned::Collected { runs: vec![id(3)] });
        let mut t = JournalState::default();
        for k in s.snapshot_entries() {
            t.apply(9, stamp(9, 9, 0), k);
        }
        assert_eq!(t.pointers(), s.pointers());
        assert!(t.is_deleted(id(2)));
        assert_eq!(t.status(id(3)), RunStatus::Live, "collected runs are left out");
        // an entry older than the snapshot's stamps still loses
        t.apply(2, stamp(1, 0, 0), set(5, &[7]));
        assert_eq!(t.layers(TrackId(5)), [Layer { run: id(1), range: None }]);
    }

    #[test]
    fn unknown_entries_and_newer_formats_make_the_state_unsure() {
        let mut s = JournalState::default();
        s.apply(4, stamp(1, 4, 0), JournalKindOwned::Format { version: JOURNAL_FORMAT });
        assert_eq!(s.unsure(), None);
        s.apply(4, stamp(2, 4, 1), JournalKindOwned::Format { version: JOURNAL_FORMAT + 1 });
        assert_eq!(s.unsure(), Some((4, Unsure::NewerFormat { version: JOURNAL_FORMAT + 1 })));
    }

    #[test]
    fn entries_past_the_limits_are_damage() {
        let entry = |lamport, kind| JournalEntryOwned { wall: eventfull_time::Tick(0), lamport, kind };
        let many = JournalKindOwned::SetPointer {
            tracks: (0..=POINTER_TRACKS_MAX as u64).map(TrackId).collect(),
            layers: vec![],
        };
        assert!(!within_limits(&entry(1, many)));
        assert!(
            !within_limits(&entry(u64::MAX, JournalKindOwned::Deleted { run: id(1) })),
            "a lamport past LAMPORT_MAX"
        );
        assert!(within_limits(&entry(LAMPORT_MAX, JournalKindOwned::Deleted { run: id(1) })));
    }
}
