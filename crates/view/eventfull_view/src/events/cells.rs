//! The lane's cells: the grid a group never crosses, made from the track and the scale alone, never from the window.
//!
//! A cell is an aligned block of the item tree, a power of two ordinals from a multiple of its size: the largest
//! whose items start within [CELL_PX](super::CELL_PX) points of each other, or else a leaf block ([LEAF_ITEMS] items)
//! however long it is. The store's segments are aligned blocks of the same tree (or items alone), each no wider than
//! a point, so a segment never crosses a cell line. A lane reads every cell its window meets whole, the cells at its
//! edges too, so a group's items, count and flags are the same whichever window shows it.
//!
//! A leaf block, or a finer block, is cut in two where its halves stand apart: the later half's first item starts at
//! least a merge's reach after the earlier half's items (the lane's merge rule, [merge::Rule]), so no group could join
//! across the cut, and both halves read. Zoomed in on a sparse track, such as a keyframe every two seconds, a cell
//! then holds the items of about [CELL_PX](super::CELL_PX) points, and the lane reads about the items it shows, not
//! the 2048 of a leaf block and their chunks. A dense block, of [BINS_FROM_ITEMS_PER_PX] items a point or more, is not
//! cut below a leaf: the lane reads its bins. A burst stays whole: its halves do not stand apart.

use std::ops::Range;

use eventfull_store::{EventSummary, LEAF_ITEMS, StoreError};

use super::layer_reads::LayerReads;
use super::layers::{EventLayers, Part};
use super::{BINS_FROM_ITEMS_PER_PX, CELL_PX, MERGE_GAP_PX, merge};

/// One cell: its ordinals and the first and last of its items' starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Cell {
    pub ordinals: Range<u64>,
    pub first_start: i64,
    pub last_start: i64,
}

/// A block of the item tree still to look at, with the extent of its items where its parent read it: no flags.
pub(super) type Block = (Range<u64>, Option<EventSummary>);

/// The summaries of a block's two halves, earlier first; none for a half holding no item.
type Halves = (Option<EventSummary>, Option<EventSummary>);

/// The scale the cells are cut at and the lane's merge rule.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grid {
    /// The ticks of a point.
    pub tpp: f64,
    /// How the lane merges neighbours.
    pub rule: merge::Rule,
}

/// The cells of layer `part` holding the lane's ordinals `want`, in order, added to `out` with the lane's ordinals,
/// cut on `grid`; `stack` is the room for blocks still to look at. A cell is a block of its run's item tree held to
/// the ordinals the layer shows.
pub(super) fn cells(
    part: &Part<'_, '_>,
    want: &Range<u64>,
    grid: Grid,
    (out, stack): (&mut Vec<Cell>, &mut Vec<Block>),
) -> Result<(), StoreError> {
    stack.clear();
    let (reads, own) = (part.reads, &part.own);
    let want = part.run_range(want);
    if want.is_empty() {
        return Ok(());
    }
    // the ordinals of `b` the layer holds, whatever the window
    let held = |b: &Range<u64>| Some(b.start.max(own.start)..b.end.min(own.end)).filter(|h| !h.is_empty());
    let meets = |h: &Range<u64>| h.end > want.start && h.start < want.end;
    let root: Range<u64> = 0..reads.end_ordinal().next_power_of_two().max(LEAF_ITEMS);
    stack.push((root, None));
    while let Some((b, known)) = stack.pop() {
        let Some(h) = held(&b).filter(|h| meets(h)) else { continue };
        let s = match known {
            Some(s) => s,
            None => match reads.extent(h.clone())? {
                Some(s) => s,
                None => continue,
            },
        };
        let size = b.end - b.start;
        let mid = b.start + size / 2;
        let halves = match cut(s, size, grid.tpp) {
            Cut::Keep => None,
            Cut::Split => Some([(mid..b.end, None), (b.start..mid, None)]),
            Cut::WhereApart => apart(reads, (held(&(b.start..mid)), held(&(mid..b.end))), grid)?
                .map(|(earlier, later)| [(mid..b.end, later), (b.start..mid, earlier)]),
        };
        match halves {
            Some(two) => stack.extend(two),
            None => out.push(Cell {
                ordinals: part.lane(h.start)..part.lane(h.end),
                first_start: s.first_start,
                last_start: s.last_start,
            }),
        }
    }
    Ok(())
}

/// How a block is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cut {
    /// A cell: its starts lie within [CELL_PX] points, it holds one ordinal, or it is a dense leaf block or finer.
    Keep,
    /// Cut in two, above a leaf block.
    Split,
    /// Cut in two where its halves stand apart, at a leaf block or finer.
    WhereApart,
}

/// How a block of `size` ordinals whose items `s` sums is cut at `tpp` ticks a point.
#[expect(clippy::cast_precision_loss, reason = "spans of ticks and counts against a drawn scale")]
fn cut(s: EventSummary, size: u64, tpp: f64) -> Cut {
    let span = s.last_start.saturating_sub(s.first_start) as f64;
    if size <= 1 || span <= CELL_PX * tpp {
        Cut::Keep
    } else if size > LEAF_ITEMS {
        Cut::Split
    } else if size as f64 * tpp >= BINS_FROM_ITEMS_PER_PX * span {
        Cut::Keep
    } else {
        Cut::WhereApart
    }
}

/// The summaries of a block's halves, its layer's ordinals in each, where they stand apart on `grid`: none where they
/// do not, or where a half does not read (a damaged chunk keeps the block whole). A half holding no item is none.
fn apart(
    reads: LayerReads<'_, '_>,
    (earlier, later): (Option<Range<u64>>, Option<Range<u64>>),
    grid: Grid,
) -> Result<Option<Halves>, StoreError> {
    let node = |h: Option<Range<u64>>| h.map_or(Ok(None), |h| reads.extent(h));
    let (e, l) = match (node(earlier), node(later)) {
        (Ok(e), Ok(l)) => (e, l),
        (Err(StoreError::Damaged(_)), _) | (_, Err(StoreError::Damaged(_))) => return Ok(None),
        (Err(err), _) | (_, Err(err)) => return Err(err),
    };
    let (Some(a), Some(b)) = (e, l) else {
        // one half holds no item: nothing to join across
        return Ok(Some((e, l)));
    };
    // the merge's own test of two neighbours, on the latest of the earlier half and the first of the later
    let (from, reach_px) = match grid.rule {
        merge::Rule::Glyphs => (a.latest_end.max(a.last_start), MERGE_GAP_PX),
        merge::Rule::Rows(line_px) => (a.last_start, line_px),
    };
    #[expect(clippy::cast_precision_loss, reason = "a gap of ticks against a drawn scale")]
    let gap = b.first_start.saturating_sub(from) as f64;
    Ok((gap >= reach_px * grid.tpp).then_some((e, l)))
}

/// The start of the first item at or after the lane's ordinal `at`; None past the track's end.
pub(super) fn start_at(layers: EventLayers<'_, '_>, at: u64) -> Result<Option<i64>, StoreError> {
    for p in layers.parts() {
        if at >= p.ordinals().end {
            continue;
        }
        let o = p.run(at.max(p.base));
        // over another PC the first item of a leaf block is the block's first start, no chunk read
        let first = if p.reads.may_be_away() && o.is_multiple_of(LEAF_ITEMS) {
            p.reads.extent(o..(o + LEAF_ITEMS).min(p.own.end))?
        } else {
            p.reads.node(o..o + 1)?
        };
        if let Some(s) = first {
            return Ok(Some(s.first_start));
        }
    }
    Ok(None)
}
