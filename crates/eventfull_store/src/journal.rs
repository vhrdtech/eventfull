//! The store journal of a result root: every session's entries merged into current pointers and result statuses.
//!
//! Each store session appends to its own file, `<results>/journal/<session>.wwt`, made at its first entry; a session
//! opened again with the same number appends a new run to it. Every run starts with a [JournalKind::Format] entry.
//!
//! The merged state does not depend on the order the files are read in: a track's pointer and a result's status
//! are those of the entry with the largest [JournalStamp] `(lamport, session, place in its file)`. Files are read
//! from where the last read stopped. gc, with the store to itself, compacts: it writes the merged state as
//! [JournalKind::Snapshot] entries to its own file and removes the others.
//!
//! An entry this build doesn't know, a newer format, damage before the end of a file or a file that doesn't open
//! makes the state [unsure](JournalState::unsure): readers go on with what they know, gc refuses to collect.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

use eventfull_core::{
    JOURNAL_FORMAT, JournalEntryOwned, JournalKindOwned, JournalStamp, Layer, PointerStateOwned, ResultId, ResultState, ResultStatus,
    TrackId,
};
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, FileBlocks, FileError};

use crate::error::{StoreError, io};

/// Folder of the journal files in the result root.
pub const JOURNAL_DIR: &str = "journal";
/// The record track of journal entries.
pub(crate) const JOURNAL_TRACK: u32 = 1;
/// The clock of journal records: nanoseconds since the Unix epoch, as the entry's `wall`.
pub(crate) const JOURNAL_CLOCK: u32 = 1;
/// Most layers of one pointer; an entry with more is damage.
pub const LAYERS_MAX: usize = 64;
/// Most tracks one pointer entry names; a call with more writes several entries, an entry read with more is damage.
pub const POINTER_TRACKS_MAX: usize = 4096;
/// Most results one collection entry, and most results or pointers one snapshot entry, names.
pub const ENTRY_ITEMS_MAX: usize = 4096;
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

/// The journal entries of a result root.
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

/// The journal files of a result root, by session.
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
                        if r.track != JOURNAL_TRACK {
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
            JournalKindOwned::Collected { results } => results.len() <= ENTRY_ITEMS_MAX,
            JournalKindOwned::Snapshot { pointers, results } => {
                pointers.len() <= ENTRY_ITEMS_MAX
                    && results.len() <= ENTRY_ITEMS_MAX
                    && pointers.iter().all(|p| p.layers.len() <= LAYERS_MAX && stamp_ok(&p.stamp))
                    && results.iter().all(|r| stamp_ok(&r.stamp))
            }
            JournalKindOwned::Format { .. }
            | JournalKindOwned::Started { .. }
            | JournalKindOwned::Finished { .. }
            | JournalKindOwned::Deleted { .. }
            | JournalKindOwned::Unknown(_) => true,
            JournalKindOwned::Forced { by, .. } => by.len() <= ENTRY_ITEMS_MAX,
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
struct Pointer {
    stamp: JournalStamp,
    layers: Vec<Layer>,
}

/// The merged journal of a result root, see the [module docs](self).
#[derive(Debug, Default)]
pub(crate) struct JournalState {
    files: BTreeMap<u64, FileSeen>,
    /// The largest lamport of any entry taken in
    lamport: u64,
    pointers: BTreeMap<TrackId, Pointer>,
    /// The tracks whose pointer names each result
    named: BTreeMap<ResultId, BTreeSet<TrackId>>,
    results: BTreeMap<ResultId, (JournalStamp, ResultStatus)>,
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
            JournalKindOwned::Started { result } => self.set_status(result, stamp, ResultStatus::Live),
            JournalKindOwned::Deleted { result } => self.set_status(result, stamp, ResultStatus::Deleted),
            JournalKindOwned::Collected { results } => {
                for r in results {
                    self.set_status(r, stamp, ResultStatus::Collected);
                }
            }
            JournalKindOwned::Snapshot { pointers, results } => {
                for p in pointers {
                    self.lamport = self.lamport.max(p.stamp.lamport);
                    self.set_pointer(p.track, p.stamp, &p.layers);
                }
                for r in results {
                    self.lamport = self.lamport.max(r.stamp.lamport);
                    if matches!(r.status, ResultStatus::Unknown(_)) {
                        self.unsure.entry(session).or_insert(Unsure::UnknownEntry);
                    } else {
                        self.set_status(r.result, r.stamp, r.status);
                    }
                }
            }
            // a record for people: the Collected entry after it changes the status
            JournalKindOwned::Finished { .. } | JournalKindOwned::Forced { .. } => {}
            JournalKindOwned::Unknown(_) => {
                self.unsure.entry(session).or_insert(Unsure::UnknownEntry);
            }
        }
    }

    fn set_pointer(&mut self, track: TrackId, stamp: JournalStamp, layers: &[Layer]) {
        if self.pointers.get(&track).is_some_and(|p| p.stamp >= stamp) {
            return;
        }
        let old = self.pointers.insert(track, Pointer { stamp, layers: layers.to_vec() });
        for l in old.iter().flat_map(|p| &p.layers) {
            if let Some(n) = self.named.get_mut(&l.result) {
                n.remove(&track);
                if n.is_empty() {
                    self.named.remove(&l.result);
                }
            }
        }
        for l in layers {
            self.named.entry(l.result).or_default().insert(track);
        }
        self.version += 1;
    }

    fn set_status(&mut self, result: ResultId, stamp: JournalStamp, status: ResultStatus) {
        if self.results.get(&result).is_some_and(|(s, _)| *s >= stamp) {
            return;
        }
        self.results.insert(result, (stamp, status));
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

    /// A track whose current pointer names `result`, the first by id.
    pub fn named_by(&self, result: ResultId) -> Option<TrackId> {
        self.named.get(&result).and_then(|t| t.first().copied())
    }

    /// The status of `result`; one the journal doesn't name is live.
    pub fn status(&self, result: ResultId) -> ResultStatus {
        self.results.get(&result).map_or(ResultStatus::Live, |(_, s)| *s)
    }

    pub fn is_deleted(&self, result: ResultId) -> bool {
        self.status(result) == ResultStatus::Deleted
    }

    /// Deleted results, not collected.
    pub fn deleted(&self) -> Vec<ResultId> {
        self.results.iter().filter(|(_, (_, s))| *s == ResultStatus::Deleted).map(|(r, _)| *r).collect()
    }

    /// A session whose journal the state may not hold all of, and why.
    pub fn unsure(&self) -> Option<(u64, Unsure)> {
        self.unsure.iter().next().map(|(s, u)| (*s, *u))
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// The merged state as snapshot entries of at most [ENTRY_ITEMS_MAX] items each. Collected results are left out:
    /// their files are gone, and an older entry naming them is in no file kept.
    pub fn snapshot_entries(&self) -> Vec<JournalKindOwned> {
        let pointers: Vec<PointerStateOwned> = self
            .pointers
            .iter()
            .map(|(track, p)| PointerStateOwned { track: *track, stamp: p.stamp, layers: p.layers.clone() })
            .collect();
        let results: Vec<ResultState> = self
            .results
            .iter()
            .filter(|(_, (_, s))| *s != ResultStatus::Collected)
            .map(|(result, (stamp, status))| ResultState { result: *result, stamp: *stamp, status: *status })
            .collect();
        let mut out = Vec::new();
        for part in pointers.chunks(ENTRY_ITEMS_MAX) {
            out.push(JournalKindOwned::Snapshot { pointers: part.to_vec(), results: Vec::new() });
        }
        for part in results.chunks(ENTRY_ITEMS_MAX) {
            out.push(JournalKindOwned::Snapshot { pointers: Vec::new(), results: part.to_vec() });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> ResultId {
        ResultId { record: [n; 16], nonce: 0 }
    }

    fn stamp(lamport: u64, session: u64, seq: u64) -> JournalStamp {
        JournalStamp { lamport, session, seq }
    }

    fn set(track: u64, results: &[u8]) -> JournalKindOwned {
        JournalKindOwned::SetPointer {
            tracks: vec![TrackId(track)],
            layers: results.iter().map(|r| Layer { result: id(*r), range: None }).collect(),
        }
    }

    #[test]
    fn the_largest_stamp_wins_in_any_order() {
        let entries = [
            (stamp(1, 1, 0), set(5, &[1])),
            (stamp(2, 1, 1), set(5, &[2])),
            (stamp(2, 2, 0), set(5, &[3])),
            (stamp(3, 2, 1), set(6, &[3])),
            (stamp(4, 1, 2), JournalKindOwned::Deleted { result: id(1) }),
            (stamp(5, 2, 2), JournalKindOwned::Started { result: id(1) }),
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
            assert_eq!(state.layers(TrackId(5)), [Layer { result: id(3), range: None }]);
            assert_eq!(state.named_by(id(1)), None, "a moved pointer no longer names its old result");
            assert_eq!(state.named_by(id(3)), Some(TrackId(5)));
            assert_eq!(state.status(id(1)), ResultStatus::Live, "a later start makes a deleted result live again");
            assert_eq!(state.next_lamport(), 6);
        }
    }

    #[test]
    fn a_cleared_pointer_names_nothing_and_keeps_its_stamp() {
        let mut s = JournalState::default();
        s.apply(1, stamp(1, 1, 0), set(5, &[1]));
        s.apply(1, stamp(3, 1, 1), set(5, &[]));
        s.apply(2, stamp(2, 2, 0), set(5, &[2]));
        assert!(s.layers(TrackId(5)).is_empty());
        assert_eq!(s.named_by(id(2)), None, "the older entry read later loses");
        assert!(s.pointers().is_empty());
    }

    #[test]
    fn a_snapshot_restores_the_state_it_was_made_of() {
        let mut s = JournalState::default();
        s.apply(1, stamp(1, 1, 0), set(5, &[1]));
        s.apply(1, stamp(2, 1, 1), JournalKindOwned::Deleted { result: id(2) });
        s.apply(1, stamp(3, 1, 2), JournalKindOwned::Collected { results: vec![id(3)] });
        let mut t = JournalState::default();
        for k in s.snapshot_entries() {
            t.apply(9, stamp(9, 9, 0), k);
        }
        assert_eq!(t.pointers(), s.pointers());
        assert!(t.is_deleted(id(2)));
        assert_eq!(t.status(id(3)), ResultStatus::Live, "collected results are left out");
        // an entry older than the snapshot's stamps still loses
        t.apply(2, stamp(1, 0, 0), set(5, &[7]));
        assert_eq!(t.layers(TrackId(5)), [Layer { result: id(1), range: None }]);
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
            !within_limits(&entry(u64::MAX, JournalKindOwned::Deleted { result: id(1) })),
            "a lamport past LAMPORT_MAX"
        );
        assert!(within_limits(&entry(LAMPORT_MAX, JournalKindOwned::Deleted { result: id(1) })));
    }
}
