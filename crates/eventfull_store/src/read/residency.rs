//! What of a track is where, for a view's thin strip along it (CORE-80): per column of a range, its chunks
//! held in RAM, on disk and checked, on disk and not yet read, pruned, and found bad. A residency read reads nothing: it
//! answers from the chunk directory, the verdict table every read records in, and what a cache, the reads or a
//! memory backing hold, so it agrees with what reads report and moves as they and evictions happen.
//!
//! A view learns of a change by [ResidencyVersion]: a few atomic loads, taken before the columns are counted, so a
//! change while they are moves the next version too. It asks again only when the version differs.

use std::ops::Range;

use super::directory::Tally;
use super::series_dir::ChunkDir;
use crate::verdicts::Verdict;

/// Where a column's data is, from the best to the worst: a column shows the worst of its chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Residency {
    /// No chunk: nothing was recorded there
    NoData,
    /// Held in memory: a chunk cache, the reads' own parsed chunks, pieces in memory, the open items
    Ram,
    /// On disk, a read found its bytes good (its times alone, or whole), not held
    Disk,
    /// On disk, no read checked it yet
    Unread,
    /// Pruned ([Store::prune_track](crate::Store::prune_track)): gone on purpose, its summaries kept; nothing broke
    Pruned,
    /// A read found its bytes bad: failed, salvaged or damaged
    Damaged,
}

/// The chunks of one column by where they are, so a painter can stripe a mix; a chunk over two columns counts in
/// both, the open items as one chunk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResidencyColumn {
    pub ram: u32,
    pub disk: u32,
    pub unread: u32,
    pub pruned: u32,
    pub damaged: u32,
}

impl ResidencyColumn {
    /// The worst state of the column's chunks; [Residency::NoData] for none.
    pub fn state(&self) -> Residency {
        if self.damaged > 0 {
            Residency::Damaged
        } else if self.pruned > 0 {
            Residency::Pruned
        } else if self.unread > 0 {
            Residency::Unread
        } else if self.disk > 0 {
            Residency::Disk
        } else if self.ram > 0 {
            Residency::Ram
        } else {
            Residency::NoData
        }
    }

    /// Chunks in the column.
    pub fn chunks(&self) -> u32 {
        self.ram + self.disk + self.unread + self.pruned + self.damaged
    }
}

/// What a residency read depends on: equal versions, equal columns for the same range.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ResidencyVersion {
    /// Verdicts of the track moved
    pub verdicts: u64,
    /// Changes to what is held in memory: chunks a cache kept or let go, chunks the reads kept
    pub held: u64,
}

/// A residency read: a column each, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResidencyRead {
    pub columns: Vec<ResidencyColumn>,
    /// Taken before the columns were counted
    pub version: ResidencyVersion,
}

/// The `columns` parts of `range`, each at least one wide: column c is `start + w c / n .. start + w (c + 1) / n`.
pub(crate) fn column_spans(range: Range<i128>, columns: usize) -> impl Iterator<Item = Range<i128>> {
    let w = (range.end - range.start).max(0);
    let n = columns.max(1) as i128;
    (0..columns as i128).map(move |c| {
        let from = range.start + w * c / n;
        from..(range.start + w * (c + 1) / n).max(from + 1)
    })
}

/// Column counts of chunks `chunks` of `dir`, all of them held in memory: from the verdicts' counts alone.
pub(crate) fn column_all<D: ChunkDir + ?Sized>(dir: &D, chunks: Range<usize>) -> ResidencyColumn {
    let t = dir.tally(chunks);
    let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
    ResidencyColumn {
        ram: n(t.unverified + t.intact),
        pruned: n(t.pruned),
        damaged: n(t.bad),
        ..ResidencyColumn::default()
    }
}

/// Column counts of chunks `chunks` of `dir`, `held` the indexes of those held in memory, ascending, once each.
pub(crate) fn column<D: ChunkDir + ?Sized>(dir: &D, chunks: Range<usize>, held: impl Iterator<Item = usize>) -> ResidencyColumn {
    if chunks.is_empty() {
        return ResidencyColumn::default();
    }
    let t: Tally = dir.tally(chunks);
    let (mut unverified, mut intact) = (0, 0);
    for i in held {
        match dir.verdict(i) {
            Verdict::Unverified => unverified += 1,
            Verdict::TimesIntact | Verdict::Intact => intact += 1,
            _ => {}
        }
    }
    let n = |x: usize| u32::try_from(x).unwrap_or(u32::MAX);
    ResidencyColumn {
        ram: n(unverified + intact),
        disk: n(t.intact - intact),
        unread: n(t.unverified - unverified),
        pruned: n(t.pruned),
        damaged: n(t.bad),
    }
}
