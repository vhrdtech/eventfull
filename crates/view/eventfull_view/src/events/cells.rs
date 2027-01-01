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
//!
//! Items that came late (TL-388) lie in the block of the run's item before them. Where a block holds more of them than a
//! leaf block does items, or none but its first item is the run's, it is cut on by time instead: at the tick between its
//! first and its last start that the most powers of two divide, which its items alone decide.

use std::ops::Range;

use eventfull_store::{EventSummary, JoinedReads, LEAF_ITEMS, StoreError};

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

/// A block still to look at.
#[derive(Debug, Clone)]
pub(super) struct Block {
    /// The run's ordinals it is a block of in the item tree; None for a part cut by time.
    own: Option<Range<u64>>,
    /// The places the layer shows of it.
    places: Range<u64>,
    /// The extent of its items where its parent read it: no flags.
    known: Option<EventSummary>,
}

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
    let run = reads.run_reads();
    let root = 0..run.own().end_ordinal().next_power_of_two().max(LEAF_ITEMS);
    stack.push(Block { own: Some(root), places: own.clone(), known: None });
    while let Some(b) = stack.pop() {
        if b.places.is_empty() || b.places.end <= want.start || b.places.start >= want.end {
            continue;
        }
        let s = match b.known {
            Some(s) => s,
            None => match reads.extent(b.places.clone())? {
                Some(s) => s,
                None => continue,
            },
        };
        let kind = cut(s, &b, grid.tpp);
        let two = if kind == Cut::Keep { None } else { halves(run, &b, s)? };
        let halves = match (kind, two) {
            (Cut::WhereApart, Some([earlier, later])) => apart(reads, (&earlier.places, &later.places), grid)?
                .map(|(e, l)| [Block { known: e, ..earlier }, Block { known: l, ..later }]),
            (_, two) => two,
        };
        match halves {
            Some([earlier, later]) => stack.extend([later, earlier]),
            None => out.push(Cell {
                ordinals: part.lane(b.places.start)..part.lane(b.places.end),
                first_start: s.first_start,
                last_start: s.last_start,
            }),
        }
    }
    Ok(())
}

/// The two halves of block `b`, whose items `s` sums: of the item tree while the run's items cut it, else by time. None
/// where all its items start at one tick.
fn halves(run: &JoinedReads<'_>, b: &Block, s: EventSummary) -> Result<Option<[Block; 2]>, StoreError> {
    let (at, own) = match b.own.as_ref().filter(|o| !by_time(o, &b.places)) {
        Some(o) => {
            let mid = o.start + (o.end - o.start) / 2;
            (run.own_place(mid)?, Some((o.start..mid, mid..o.end)))
        }
        None if s.last_start <= s.first_start => return Ok(None),
        // `s` is on the track's clock where the layer has a place: its run's own ticks cut it
        None => {
            let ticks = (run.start(b.places.start)?, run.start(b.places.end - 1)?);
            let (Some(first), Some(last)) = ticks else { return Ok(None) };
            if last <= first {
                return Ok(None);
            }
            (run.lower_bound(roundest(first, last))?, None)
        }
    };
    let at = at.clamp(b.places.start, b.places.end);
    let (a, z) = own.unzip();
    Ok(Some([
        Block { own: a, places: b.places.start..at, known: None },
        Block { own: z, places: at..b.places.end, known: None },
    ]))
}

/// Whether the block of the run's ordinals `own`, `places` with its late items, is cut by time from here on.
fn by_time(own: &Range<u64>, places: &Range<u64>) -> bool {
    let (own, all) = (own.end - own.start, places.end - places.start);
    all > own && (own <= 1 || (own <= LEAF_ITEMS && all > LEAF_ITEMS))
}

/// The tick after `first` up to `last` that the most powers of two divide.
fn roundest(first: i64, last: i64) -> i64 {
    debug_assert!(first < last, "ticks apart");
    // the highest bit the two differ in is set in `last` alone: `last` with the bits below it cleared
    let differ = 63 - (first ^ last).leading_zeros().min(63);
    if (first ^ last) < 0 { 0 } else { last >> differ << differ }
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

/// How block `b` whose items `s` sums is cut at `tpp` ticks a point.
#[expect(clippy::cast_precision_loss, reason = "spans of ticks and counts against a drawn scale")]
fn cut(s: EventSummary, b: &Block, tpp: f64) -> Cut {
    // a block of the item tree counts as large as it is, whatever the layer shows of it
    let size = (b.places.end - b.places.start).max(b.own.as_ref().map_or(0, |o| o.end - o.start));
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

/// The summaries of a block's halves, the places its layer shows of each, where they stand apart on `grid`: none where they
/// do not, or where a half does not read (a damaged chunk keeps the block whole). A half holding no item is none.
fn apart(reads: LayerReads<'_, '_>, (earlier, later): (&Range<u64>, &Range<u64>), grid: Grid) -> Result<Option<Halves>, StoreError> {
    let node = |h: &Range<u64>| if h.is_empty() { Ok(None) } else { reads.extent(h.clone()) };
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
        let leaf = if p.reads.may_be_away() {
            p.reads.run_reads().leaf_at(o)?
        } else {
            None
        };
        let first = match leaf {
            Some(leaf) => p.reads.extent(o..leaf.end.min(p.own.end))?,
            None => p.reads.node(o..o + 1)?,
        };
        if let Some(s) = first {
            return Ok(Some(s.first_start));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_roundest_tick_lies_after_the_first_start() {
        for (first, last, at) in [
            (0, 1, 1),
            (5, 9, 8),
            (7, 8, 8),
            (-9, -5, -8),
            (-3, 4, 0),
            (-1, 0, 0),
            (1000, 1023, 1008),
            (i64::MIN, i64::MAX, 0),
        ] {
            assert_eq!(roundest(first, last), at, "{first}..={last}");
        }
    }
}
