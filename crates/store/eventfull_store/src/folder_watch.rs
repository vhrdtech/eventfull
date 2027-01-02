//! What goes from a track's folder of piece files while it is followed (CORE-277): pieces that another process deletes, and those
//! an entry names whose files a stop left.
//!
//! What is missing counts as let go of only where an entry or a close of the chain names it, and is lost else: a file that a person
//! removed, a chunk that is damaged. An entry is on the disk before a file it names goes, but the project file was read before the
//! folder was looked at. So what misses with its file, and nothing names, is lost once it is missing at the next look too.

use std::collections::BTreeSet;

use crate::error::StoreError;
use crate::keep_hole::Gone;
use crate::live::{ChunkList, FolderPieces, Gap};

/// The folder of a stream being followed, as it was last looked at.
pub(crate) struct FolderWatch {
    folder: FolderPieces,
    /// The piece files there
    there: BTreeSet<u64>,
    /// The pieces that the walk read
    read: BTreeSet<u64>,
    /// The items that entries name as let go of
    named: Gone,
    /// The pieces that closes name as removed
    removed: Gone,
    /// What was missing at the last look with no name for it
    unnamed: Gone,
    /// Some of it was missing for the first time
    is_unsure: bool,
    /// The newest piece the walk read, and whether it passed one over since the last look
    newest: Option<u64>,
    has_passed: bool,
    /// The writer may have what is missing in memory
    in_memory: bool,
}

/// What a look at a folder gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settled {
    Same,
    Changed,
    /// A piece came behind the place where the walk is: the folder is to be walked anew
    CameBetween,
}

impl FolderWatch {
    /// A watch of `folder`, which holds the pieces `there` before the walk begins.
    pub(crate) fn new(folder: FolderPieces, there: BTreeSet<u64>) -> Self {
        Self {
            folder,
            there,
            read: BTreeSet::new(),
            named: Gone::default(),
            removed: Gone::default(),
            unnamed: Gone::default(),
            is_unsure: false,
            newest: None,
            has_passed: true,
            in_memory: false,
        }
    }

    /// The walk reads piece `seq` now.
    pub(crate) fn at_piece(&mut self, seq: u64) {
        self.has_passed |= self.newest.is_some_and(|n| n + 1 != seq);
        self.newest = self.newest.max(Some(seq));
        self.read.insert(seq);
    }

    /// A close names the pieces of `holes` as removed, each from its first to its last.
    pub(crate) fn removed(&mut self, holes: impl Iterator<Item = (u64, u64)>) {
        self.removed = self.removed.with(holes.map(|(first, last)| (first, last.saturating_add(1))));
    }

    /// Look at the folder after a walk: the chunks of `sealed` whose piece is gone, or whose items entries name as `named`, leave it.
    /// With `in_memory` an entry says that the writer has pieces in memory that it may write later, or never: what is missing is not
    /// there, and not lost.
    pub(crate) fn settle(&mut self, sealed: &mut ChunkList, named: Gone, in_memory: bool) -> Result<Settled, StoreError> {
        let there: BTreeSet<u64> = self.folder.listed()?.iter().map(|f| f.seq).collect();
        let came = |seq: &u64| !self.there.contains(seq) && !self.read.contains(seq);
        if self.newest.is_some_and(|newest| there.range(..newest).any(came)) {
            return Ok(Settled::CameBetween);
        }
        self.read.retain(|seq| there.contains(seq));
        self.has_passed |= self.in_memory != in_memory;
        self.in_memory = in_memory;
        let same = self.there.is_subset(&there) && self.named == named && !self.has_passed && !self.is_unsure;
        self.there = there;
        if same {
            return Ok(Settled::Same);
        }
        (self.named, self.has_passed) = (named, false);
        let mut gone = BTreeSet::new();
        let mut held = BTreeSet::new();
        for c in sealed.iter() {
            let named = c.first_item < c.end_item() && self.named.left_of((c.first_item, c.end_item())).is_empty();
            let side = if named || !self.there.contains(&c.piece.seq) {
                &mut gone
            } else {
                &mut held
            };
            side.insert(c.piece.seq);
        }
        gone.retain(|seq| !held.contains(seq));
        for seq in &gone {
            self.folder.forget(*seq);
        }
        let first = held.first().copied().unwrap_or_else(|| gone.last().map_or(0, |seq| seq + 1));
        let told = self.folder.gone();
        told.drop_before(first);
        told.drop_between(gone.range(first..).map(|seq| *seq..*seq + 1));
        sealed.drop_before(first);
        sealed.drop_between(|seq| gone.contains(&seq));
        let said = self.said(&sealed.gaps());
        sealed.tell_gaps(&said);
        Ok(Settled::Changed)
    }

    /// The items in `gaps` that were let go of, as far as it is known now.
    fn said(&mut self, gaps: &[Gap]) -> Gone {
        let (mut said, mut unnamed, mut fresh) = (Vec::new(), Vec::new(), Vec::new());
        for gap in gaps {
            let pieces = (gap.before.map_or(0, |seq| seq + 1), gap.after);
            if gap.before.is_some() && pieces.0 < pieces.1 && self.removed.left_of(pieces).is_empty() {
                said.push(gap.items);
                continue;
            }
            said.extend(self.named.part_of(gap.items));
            let left = self.named.left_of(gap.items);
            let is_file_missing = (pieces.0..pieces.1).any(|seq| !self.there.contains(&seq));
            if is_file_missing && self.in_memory {
                said.extend(left);
                continue;
            }
            if is_file_missing {
                fresh.extend(left.iter().flat_map(|items| self.unnamed.left_of(*items)));
            }
            unnamed.extend(left);
        }
        self.is_unsure = !fresh.is_empty();
        self.unnamed = unnamed.into_iter().collect();
        Gone::default().with(said.into_iter().chain(fresh))
    }
}
