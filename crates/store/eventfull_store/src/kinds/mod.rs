//! What each kind of block holds, every kind named: one that ww_tape adds does not compile here until it is placed.

use ww_tape::BlockKind;

/// What a chunk of a track's data has beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chunk {
    /// The project's writer keeps a summary tree over the track's chunks
    Summarized,
    /// It keeps none: a chunk of a bank of digital signals has a directory of its signals
    Alone,
}

/// The chunk a block of `kind` is; None for a block of anything else.
const fn chunk_of(kind: BlockKind) -> Option<Chunk> {
    match kind {
        BlockKind::Events | BlockKind::Series => Some(Chunk::Summarized),
        BlockKind::Levels => Some(Chunk::Alone),
        BlockKind::Records
        | BlockKind::Summary
        | BlockKind::Parity
        | BlockKind::Index
        | BlockKind::Close
        | BlockKind::Tail
        | BlockKind::PieceHead
        | BlockKind::AppendHead
        | BlockKind::CloseSummary
        | BlockKind::CodedRecords
        | BlockKind::KeyedPuts
        | BlockKind::TileSummary
        | BlockKind::Other(_) => None,
    }
}

/// Whether a block of `kind` is a chunk of a track's data: of events, of samples or of the levels of a bank of digital
/// signals. What lists, copies, counts, drops or checks a track's chunks asks this, so that no kind is left out.
pub(crate) const fn is_chunk(kind: BlockKind) -> bool {
    chunk_of(kind).is_some()
}

/// Whether the project's writer keeps a summary tree over chunks of `kind`, whose last blocks a piece without its end
/// lacks.
pub(crate) const fn has_tree(kind: BlockKind) -> bool {
    matches!(chunk_of(kind), Some(Chunk::Summarized))
}

/// The last tick a chunk of `kind` says something of: the start of its last item, or the last tick a bank's chunk holds
/// the levels at, whether a signal changes there or not. What a memory bound says it dropped of a track goes up to it.
pub(crate) fn last_said(kind: BlockKind, last_tick: i64, latest_end: i64) -> i64 {
    if kind == BlockKind::Levels {
        last_tick.max(latest_end.saturating_sub(1))
    } else {
        last_tick
    }
}

#[cfg(test)]
mod tests;
