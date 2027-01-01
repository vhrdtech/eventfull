//! What goes from a track's folder of piece files while it is followed (CORE-277): pieces that another process deletes, and those
//! an entry names whose files a stop left.

use std::collections::BTreeSet;

use crate::error::StoreError;
use crate::keep_hole::Gone;
use crate::live::{ChunkList, FolderPieces};

/// The folder of a stream being followed, as it was last looked at.
pub(crate) struct FolderWatch {
    folder: FolderPieces,
    /// The piece files there
    there: BTreeSet<u64>,
    /// The items that entries name as let go of
    named: Gone,
    /// The newest piece the walk read, and whether it passed one over since the last look
    newest: Option<u64>,
    has_passed: bool,
}

impl FolderWatch {
    pub(crate) fn new(folder: FolderPieces) -> Self {
        Self {
            folder,
            there: BTreeSet::new(),
            named: Gone::default(),
            newest: None,
            has_passed: true,
        }
    }

    /// The walk reads piece `seq` now.
    pub(crate) fn at_piece(&mut self, seq: u64) {
        self.has_passed |= self.newest.is_some_and(|n| n + 1 != seq);
        self.newest = Some(seq);
    }

    /// Look at the folder after a walk: the chunks of `sealed` whose piece is gone, or whose items entries name as `named`, leave it.
    /// Whether anything changed.
    pub(crate) fn settle(&mut self, sealed: &mut ChunkList, named: Gone) -> Result<bool, StoreError> {
        let there: BTreeSet<u64> = self.folder.listed()?.iter().map(|f| f.seq).collect();
        let same = self.there.is_subset(&there) && self.named == named && !self.has_passed;
        self.there = there;
        if same {
            return Ok(false);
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
        sealed.tell_gaps();
        Ok(true)
    }
}
