//! The lane's cells: the grid a group never crosses, made from the track and the scale alone, never from the window.
//!
//! A cell is an aligned block of the item tree, a power of two ordinals from a multiple of its size: the largest
//! whose items start within [CELL_PX](super::CELL_PX) points of each other, or a leaf block ([LEAF_ITEMS] items)
//! however long it is. The store's segments are aligned blocks of the same tree (or items alone), each no wider than
//! a point, so a segment never crosses a cell line. A lane reads every cell its window meets whole, the cells at its
//! edges too, so a group's items, count and flags are the same whichever window shows it.

use std::ops::Range;

use eventfull_store::{LEAF_ITEMS, StoreError};

use super::layers::{EventLayers, Part};

/// One cell: its ordinals and the first and last of its items' starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Cell {
    pub ordinals: Range<u64>,
    pub first_start: i64,
    pub last_start: i64,
}

/// The cells of layer `part` holding the lane's ordinals `want`, in order, added to `out` with the lane's ordinals;
/// `span_t` is the most ticks a cell's starts may span, and `stack` the room for blocks still to look at. A cell is
/// a block of its run's item tree held to the ordinals the layer shows.
pub(super) fn cells(
    part: &Part<'_, '_>,
    want: &Range<u64>,
    span_t: f64,
    (out, stack): (&mut Vec<Cell>, &mut Vec<Range<u64>>),
) -> Result<(), StoreError> {
    stack.clear();
    let (reads, own) = (part.reads, &part.own);
    let want = part.run_range(want);
    if want.is_empty() {
        return Ok(());
    }
    let root: Range<u64> = 0..reads.end_ordinal().next_power_of_two().max(LEAF_ITEMS);
    stack.push(root);
    while let Some(b) = stack.pop() {
        let held = b.start.max(own.start)..b.end.min(own.end);
        if held.is_empty() || held.end <= want.start || held.start >= want.end {
            continue;
        }
        let Some(s) = reads.node(held.clone())? else { continue };
        let size = b.end - b.start;
        #[expect(clippy::cast_precision_loss, reason = "a span of ticks against a drawn scale")]
        let narrow = (s.last_start.saturating_sub(s.first_start)) as f64 <= span_t;
        if size <= LEAF_ITEMS || narrow {
            out.push(Cell {
                ordinals: part.lane(held.start)..part.lane(held.end),
                first_start: s.first_start,
                last_start: s.last_start,
            });
            continue;
        }
        let mid = b.start + size / 2;
        stack.push(mid..b.end);
        stack.push(b.start..mid);
    }
    Ok(())
}

/// The start of the first item at or after the lane's ordinal `at`; None past the track's end.
pub(super) fn start_at(layers: EventLayers<'_, '_>, at: u64) -> Result<Option<i64>, StoreError> {
    for p in layers.parts() {
        if at >= p.ordinals().end {
            continue;
        }
        let o = p.run(at.max(p.base));
        if let Some(s) = p.reads.node(o..o + 1)? {
            return Ok(Some(s.first_start));
        }
    }
    Ok(None)
}
