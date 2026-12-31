//! The one check of a chunk, of events, a series or a bank, used by every read that takes a chunk's items, samples or levels: the block's
//! CRCs (or a salvage), its head against the chunk's entry, its columns. What it finds moves the chunk's verdict forward
//! ([verdicts](crate::verdicts)), and the verdict decides what the read answers ([Verdict::answer]).
//!
//! A chunk whose verdict answers damage gives it without a fetch. A copy that fails (a cached one, or bytes just read)
//! is let go and the backing fetched once more; then the chunk's second place is tried, where the file holds it twice
//! ([Copy::Other]). Only when all fail is the chunk found bad: failed by a read
//! that doesn't salvage, damaged by a salvaging read that finds nothing to take. A salvaging read of a chunk found bad
//! before takes the salvage of the first copy it fetches: the backing was read again when the chunk was found bad. A
//! fetch that could not be made is the caller's error and records nothing.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::{BlockKind, SeriesGrid};

use crate::error::StoreError;
use crate::read::directory::Entry;
use crate::read::{Damage, ParsedChunk};
use crate::verdicts::{Answer, Verdict, VerdictCell};

/// Which copy of a chunk's bytes a fetch gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Copy {
    /// One kept already when there is one, else the backing's.
    Any,
    /// The backing's own bytes, read now: a kept copy is let go first.
    Fresh,
    /// The backing's own bytes, read now, every kept copy left as it is: what a verify reads.
    Backing,
    /// The chunk as the file holds it a second time (a gather wrote it again, CORE-252), in place of the one that
    /// failed: checked against its entry there by what fetches it, which notes the damage of the failed one when this
    /// one reads. [Fetched::Bad] for a chunk held once.
    Other,
    /// [Self::Other] of a chunk that read, as a verify reads both: the damage of the second one noted when it doesn't
    /// read. What it gives is not used.
    OtherToo,
}

/// Whether a fetch keeps the copy it reads from the backing, for the reads after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keep {
    /// Kept, as a read of items does.
    Yes,
    /// Read for the check only, as a verify does: a pass over a run leaves no copies behind.
    No,
}

/// What a fetch of a chunk's bytes gives.
pub(crate) enum Fetched {
    /// The block's bytes, not checked yet.
    Bytes(Arc<[u8]>),
    /// The block's bytes where they lie in a piece already in memory, not checked yet: parsed there, not copied.
    InPiece(Arc<[u8]>, Range<usize>),
    /// The block, its CRCs checked and parsed already.
    Parsed(Arc<ParsedChunk>),
    /// Bytes that are no block (longer than a block can be, or failing their CRCs).
    Bad,
}

/// A chunk that passed its check.
pub(crate) struct Good {
    pub chunk: Arc<ParsedChunk>,
}

/// Whether parsed chunk `p` is chunk `e` of track `track`: its head says what the entry says and its columns read,
/// an events chunk's times and payloads, a series chunk's samples column and flag runs, a levels chunk's directory, by
/// which its signals are found. A salvage takes the samples
/// alone, and flags in a codec this build doesn't know leave the samples readable. A series chunk's head carries `grid`
/// when given: the grid its track's timeline took it on from the index entries alone, its head unread
/// ([ww_tape::GridFollow]).
pub(crate) fn matches(p: &ParsedChunk, track: TrackId, e: &Entry, grid: Option<SeriesGrid>) -> bool {
    let Some(h) = p.head() else { return false };
    let same = head_matches(&h, track, e) && grid.is_none_or(|g| h.grid == Some(g));
    let readable = || match h.kind {
        BlockKind::Events => {
            p.times().is_some_and(|t| t.as_ref().is_ok_and(|t| t.len() as u64 == e.count)) && p.payloads().is_some_and(|p| p.is_ok())
        }
        BlockKind::Series => {
            let flags = || matches!(p.flag_runs(), Some(Ok(_) | Err(ww_tape::FlagRunsError::Codec(_))));
            p.samples().is_some() && (!p.is_intact() || flags())
        }
        BlockKind::Levels => p.has_levels(),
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
        | BlockKind::Other(_) => false,
    };
    same && readable()
}

/// Whether head `h` says what chunk `e` of track `track` is: its track, first item, count and ticks.
pub(crate) fn head_matches(h: &ww_tape::ChunkHead, track: TrackId, e: &Entry) -> bool {
    h.track_id.get() == track.0
        && h.first_item.get() == e.first_item
        && u64::from(h.count) == e.count
        && h.first_tick == e.first_tick
        && h.last_tick == e.last_tick
        && h.latest_end == e.latest_end
}

/// Chunk `e` of track `track`, fetched by `fetch`, checked ([matches] with `grid`), a salvage taken in a `salvage`
/// read; its damage when it doesn't read or its verdict answers damage. What was found moves `verdict` forward.
pub(crate) fn read_checked(
    track: TrackId,
    (e, grid): (&Entry, Option<SeriesGrid>),
    salvage: bool,
    verdict: &dyn VerdictCell,
    fetch: &dyn Fn(Copy) -> Result<Fetched, StoreError>,
) -> Result<Result<Good, Damage>, StoreError> {
    let before = verdict.get();
    if before.answer(salvage) == Answer::Damage {
        return Ok(Err(e.damage()));
    }
    let mut salvaged = None;
    for copy in [Copy::Any, Copy::Fresh] {
        let p = match fetch(copy)? {
            Fetched::Bytes(bytes) => ParsedChunk::parse(bytes, (salvage, verdict.marks())).map(Arc::new),
            Fetched::InPiece(piece, at) => ParsedChunk::parse_in(piece, at, (salvage, verdict.marks())).map(Arc::new),
            Fetched::Parsed(p) => Some(p),
            Fetched::Bad => None,
        };
        match p.filter(|p| matches(p, track, e, grid)) {
            Some(p) if p.is_intact() => return Ok(found(verdict, Verdict::Intact, salvage, e, Good { chunk: p })),
            // a read that doesn't salvage takes no salvaged copy, whoever salvaged it
            Some(p) if salvage => salvaged = Some(p),
            _ => {}
        }
        if salvaged.is_some() && before.is_bad() {
            break;
        }
    }
    // written twice: the chunk is bad only when both fail, and one found bad before had both tried
    if !before.is_bad()
        && let Fetched::Parsed(p) = fetch(Copy::Other)?
        && p.is_intact()
        && matches(&p, track, e, grid)
    {
        return Ok(found(verdict, Verdict::Intact, salvage, e, Good { chunk: p }));
    }
    Ok(if let Some(p) = salvaged {
        found(verdict, Verdict::Salvaged, salvage, e, Good { chunk: p })
    } else {
        verdict.advance(if salvage { Verdict::Damaged } else { Verdict::Failed });
        Err(e.damage())
    })
}

/// `good`, read as `v`, after `verdict` moved forward to `v`: the chunk's damage instead when the verdict another read
/// moved it to answers damage.
fn found(verdict: &dyn VerdictCell, v: Verdict, salvage: bool, e: &Entry, good: Good) -> Result<Good, Damage> {
    verdict.advance(v);
    match verdict.get().answer(salvage) {
        Answer::Read => Ok(good),
        Answer::Damage => Err(e.damage()),
    }
}

#[cfg(test)]
mod tests {
    use ww_tape::{BlockId, ChunkHead, Codec, ColumnKind, ColumnSpec, EndMode, Magnitude, SeriesGrid, SessionTag};

    use super::*;

    /// A series chunk of 4 samples of track 7 whose one column is of `kind`, parsed.
    fn series_chunk(kind: ColumnKind) -> ParsedChunk {
        let head = ChunkHead {
            kind: BlockKind::Series,
            track_id: ww_tape::TrackId::new(7),
            track_number: ww_tape::TrackNum::MIN,
            first_item: ww_tape::ItemNum::ZERO,
            count: 4,
            first_tick: 0,
            last_tick: 3,
            latest_end: 3,
            time_mode: 0,
            end_mode: EndMode::Absent,
            grid: Some(SeriesGrid { grid_index: 0, grid_tick: 0, scale: Magnitude::ONE }),
            tile: ww_tape::TileCoords::NONE,
            level: 0,
        };
        let column = [1u8, 0, 2, 0, 3, 0, 4, 0];
        let spec = ColumnSpec { kind, codec: Codec::RAW, param: 0, len: column.len() };
        let mut buf = vec![0; 4096];
        let id = BlockId::new(SessionTag::writable(1), 0);
        let len = ww_tape::chunk::write_chunk(&mut buf, id, &head, &[(spec, &column[..])], 0).expect("a chunk");
        buf.truncate(len);
        ParsedChunk::parse(Arc::from(buf), (false, crate::marks::Marks::On)).expect("it parses")
    }

    /// A series chunk is the entry's only with a samples column: a block whose head says all the entry says but whose
    /// column is another is no chunk of the series to read samples from.
    #[test]
    fn a_series_chunk_without_samples_is_not_the_entry() {
        let e = Entry {
            at: crate::read::directory::Place { source: 0, offset: 0, len: 0 },
            first_item: 0,
            count: 4,
            first_tick: 0,
            last_tick: 3,
            latest_end: 3,
        };
        assert!(matches(&series_chunk(ColumnKind::Samples), TrackId(7), &e, None));
        assert!(!matches(&series_chunk(ColumnKind::Other(200)), TrackId(7), &e, None));
    }
}
