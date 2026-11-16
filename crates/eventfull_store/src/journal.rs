//! The store journal of a result root: every session's entries merged into current pointers and deleted results.
//!
//! Each store session appends to its own file, `<results>/journal/<session>.wwt`. The merged state does not depend on
//! the order the files are read in: a track's pointer is the one of the entry with the largest
//! `(lamport, session, place in its file)`, and deletions and collections only add. Files are read again only when
//! their length changed, from where the last read stopped counting entries.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eventfull_core::{JournalEntryOwned, JournalKindOwned, Layer, ResultId, TrackId};
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, FileBlocks};

use crate::error::{StoreError, io};
use crate::read::{TrackRecords, take_records};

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
/// Most results one collection entry names; gc writes several entries for more.
pub const COLLECTED_PER_ENTRY_MAX: usize = 4096;

/// A journal file's name.
pub(crate) fn journal_name(session: u64) -> String {
    format!("{session:016x}.wwt")
}

/// The session of a journal file's name, finished or not.
fn session_of(path: &Path) -> Option<u64> {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".wwt").or_else(|| n.strip_suffix(".wwt.partial")))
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

/// One journal file read: its entries in the order written, and the offset where it stopped at damage.
struct FileRead {
    entries: Vec<JournalEntryOwned>,
    damage: Option<u64>,
}

/// Read one journal file, finished or not. A file being written may end in a cut block: that is damage of a file
/// read later, the end of what is there of one still written.
fn read_file(path: &Path) -> FileRead {
    let mut out = FileRead { entries: Vec::new(), damage: None };
    let Ok(file) = std::fs::File::open(path) else {
        out.damage = Some(0);
        return out;
    };
    let mut blocks = FileBlocks::new(std::io::BufReader::new(file));
    let mut records = TrackRecords::new();
    // no events track: every record is the journal's
    let (described, mut log) = (crate::Described::default(), crate::LogReader::default());
    loop {
        match blocks.next_block() {
            None => break,
            Some(Ok(b)) if b.kind == BlockKind::Records => {
                if take_records(&described, &mut records, &mut log, &b).is_err() {
                    out.damage = Some(blocks.offset());
                    break;
                }
            }
            Some(Ok(_)) => {}
            Some(Err(_)) => {
                out.damage = Some(blocks.offset());
                break;
            }
        }
    }
    for (_, item) in records.remove(&JOURNAL_TRACK).unwrap_or_default() {
        match JournalEntryOwned::from_ww_bytes_owned(&item) {
            Ok(e) if within_limits(&e) => out.entries.push(e),
            _ => {
                out.damage.get_or_insert(blocks.offset());
                break;
            }
        }
    }
    out
}

/// Whether an entry read from a file keeps to the limits a writer keeps to.
fn within_limits(e: &JournalEntryOwned) -> bool {
    match &e.kind {
        JournalKindOwned::SetPointer { tracks, layers } => tracks.len() <= POINTER_TRACKS_MAX && layers.len() <= LAYERS_MAX,
        JournalKindOwned::Collected { results } => results.len() <= COLLECTED_PER_ENTRY_MAX,
        JournalKindOwned::Started { .. }
        | JournalKindOwned::Finished { .. }
        | JournalKindOwned::Deleted { .. }
        | JournalKindOwned::Unknown(_) => true,
    }
}

/// The journal files of a result root.
fn journal_files(dir: &Path) -> Result<Vec<(u64, PathBuf)>, StoreError> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).map_err(io("listing the journal", dir))? {
        let path = e.map_err(io("listing the journal", dir))?.path();
        if let Some(session) = session_of(&path) {
            out.push((session, path));
        }
    }
    out.sort();
    Ok(out)
}

/// Read every journal file in `dir`, finished or not; a journal that doesn't read to its end is damage of its
/// session, the others are read all the same.
pub(crate) fn read_journals(dir: &Path) -> Result<JournalRead, StoreError> {
    let mut out = JournalRead::default();
    for (session, path) in journal_files(dir)? {
        let read = read_file(&path);
        out.sessions.entry(session).or_default().extend(read.entries);
        if let Some(at) = read.damage {
            out.damage.push((session, at));
        }
    }
    Ok(out)
}

/// Which entry set a pointer: the larger wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Stamp {
    pub lamport: u64,
    pub session: u64,
    pub seq: u64,
}

/// A track's current pointer and the entry that set it; a cleared pointer keeps its stamp, so an older entry read
/// later still loses.
#[derive(Debug, Clone)]
struct Pointer {
    stamp: Stamp,
    layers: Vec<Layer>,
}

/// How far a journal file was taken in.
#[derive(Debug, Clone, Copy, Default)]
struct FileSeen {
    len: u64,
    entries: u64,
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
    deleted: BTreeSet<ResultId>,
    collected: BTreeSet<ResultId>,
    /// Counts every change of the pointers, deletions and collections
    version: u64,
}

impl JournalState {
    /// Take in what other sessions' files gained since the last call; `own` (this session's, applied as written) is
    /// left out.
    pub fn refresh(&mut self, dir: &Path, own: u64) -> Result<(), StoreError> {
        for (session, path) in journal_files(dir)? {
            if session == own {
                continue;
            }
            let len = std::fs::metadata(&path).map_or(0, |m| m.len());
            let seen = self.files.get(&session).copied().unwrap_or_default();
            if len == seen.len {
                continue;
            }
            let read = read_file(&path);
            let mut seq = 0u64;
            for e in read.entries {
                if seq >= seen.entries {
                    self.apply(Stamp { lamport: e.lamport, session, seq }, e.kind);
                }
                seq += 1;
            }
            self.files.insert(session, FileSeen { len, entries: seq.max(seen.entries) });
        }
        Ok(())
    }

    /// The lamport of the next entry this session writes.
    pub fn next_lamport(&self) -> u64 {
        self.lamport.saturating_add(1)
    }

    /// Take in an entry with `stamp`.
    pub fn apply(&mut self, stamp: Stamp, kind: JournalKindOwned) {
        self.lamport = self.lamport.max(stamp.lamport);
        match kind {
            JournalKindOwned::SetPointer { tracks, layers } => {
                for track in tracks {
                    if self.pointers.get(&track).is_some_and(|p| p.stamp >= stamp) {
                        continue;
                    }
                    let old = self.pointers.insert(track, Pointer { stamp, layers: layers.clone() });
                    for l in old.iter().flat_map(|p| &p.layers) {
                        if let Some(n) = self.named.get_mut(&l.result) {
                            n.remove(&track);
                            if n.is_empty() {
                                self.named.remove(&l.result);
                            }
                        }
                    }
                    for l in &layers {
                        self.named.entry(l.result).or_default().insert(track);
                    }
                    self.version += 1;
                }
            }
            JournalKindOwned::Deleted { result } => {
                self.version += u64::from(self.deleted.insert(result));
            }
            JournalKindOwned::Collected { results } => {
                for r in results {
                    self.version += u64::from(self.collected.insert(r));
                }
            }
            // an entry of a later kind says nothing this reader acts on
            JournalKindOwned::Started { .. } | JournalKindOwned::Finished { .. } | JournalKindOwned::Unknown(_) => {}
        }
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

    pub fn is_deleted(&self, result: ResultId) -> bool {
        self.deleted.contains(&result)
    }

    pub fn is_collected(&self, result: ResultId) -> bool {
        self.collected.contains(&result)
    }

    /// Deleted results not collected yet.
    pub fn to_collect(&self) -> Vec<ResultId> {
        self.deleted.difference(&self.collected).copied().collect()
    }

    pub fn version(&self) -> u64 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> ResultId {
        ResultId { record: [n; 16], nonce: 0 }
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
            (Stamp { lamport: 1, session: 1, seq: 0 }, set(5, &[1])),
            (Stamp { lamport: 2, session: 1, seq: 1 }, set(5, &[2])),
            (Stamp { lamport: 2, session: 2, seq: 0 }, set(5, &[3])),
            (Stamp { lamport: 3, session: 2, seq: 1 }, set(6, &[3])),
        ];
        let mut forward = JournalState::default();
        let mut backward = JournalState::default();
        for (s, k) in entries.iter().cloned() {
            forward.apply(s, k);
        }
        for (s, k) in entries.iter().rev().cloned() {
            backward.apply(s, k);
        }
        for state in [&forward, &backward] {
            assert_eq!(state.layers(TrackId(5)), [Layer { result: id(3), range: None }]);
            assert_eq!(state.named_by(id(1)), None, "a moved pointer no longer names its old result");
            assert_eq!(state.named_by(id(2)), None);
            assert_eq!(state.named_by(id(3)), Some(TrackId(5)));
            assert_eq!(state.next_lamport(), 4);
        }
    }

    #[test]
    fn a_cleared_pointer_names_nothing_and_keeps_its_stamp() {
        let mut s = JournalState::default();
        s.apply(Stamp { lamport: 1, session: 1, seq: 0 }, set(5, &[1]));
        s.apply(Stamp { lamport: 3, session: 1, seq: 1 }, set(5, &[]));
        s.apply(Stamp { lamport: 2, session: 2, seq: 0 }, set(5, &[2]));
        assert!(s.layers(TrackId(5)).is_empty());
        assert_eq!(s.named_by(id(1)), None);
        assert_eq!(s.named_by(id(2)), None, "the older entry read later loses");
        assert!(s.pointers().is_empty());
    }

    #[test]
    fn entries_past_the_limits_are_damage() {
        let many = JournalEntryOwned {
            wall: eventfull_time::Tick(0),
            lamport: 1,
            kind: JournalKindOwned::SetPointer {
                tracks: (0..=POINTER_TRACKS_MAX as u64).map(TrackId).collect(),
                layers: vec![],
            },
        };
        assert!(!within_limits(&many));
    }
}
