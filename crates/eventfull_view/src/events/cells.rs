//! The lane's cells: the grid a group never crosses, made from the track and the scale alone, never from the window.
//!
//! A cell is an aligned block of the item tree, a power of two ordinals from a multiple of its size: the largest
//! whose items start within [CELL_PX](super::CELL_PX) points of each other, or a leaf block ([LEAF_ITEMS] items)
//! however long it is. The store's segments are aligned blocks of the same tree (or items alone), each no wider than
//! a point, so a segment never crosses a cell line. A lane reads every cell its window meets whole, the cells at its
//! edges too, so a group's items, count and flags are the same whichever window shows it.

use std::ops::Range;

use eventfull_store::{EventReads, LEAF_ITEMS, StoreError};

/// One cell: its ordinals and the first and last of its items' starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Cell {
    pub ordinals: Range<u64>,
    pub first_start: i64,
    pub last_start: i64,
}

/// The cells holding ordinals `want`, in order, into `out`, cleared; `span_t` is the most ticks a cell's starts may
/// span, and `stack` the room for blocks still to look at.
pub(super) fn cells(
    reads: &EventReads<'_>,
    want: &Range<u64>,
    span_t: f64,
    (out, stack): (&mut Vec<Cell>, &mut Vec<Range<u64>>),
) -> Result<(), StoreError> {
    out.clear();
    stack.clear();
    let Some(first) = reads.first_ordinal() else {
        return Ok(());
    };
    let end = reads.end_ordinal();
    let root: Range<u64> = 0..end.next_power_of_two().max(LEAF_ITEMS);
    stack.push(root);
    while let Some(b) = stack.pop() {
        let held = b.start.max(first)..b.end.min(end);
        if held.is_empty() || held.end <= want.start || held.start >= want.end {
            continue;
        }
        let Some(s) = reads.node(held.clone())? else { continue };
        let size = b.end - b.start;
        #[expect(clippy::cast_precision_loss, reason = "a span of ticks against a drawn scale")]
        let narrow = (s.last_start.saturating_sub(s.first_start)) as f64 <= span_t;
        if size <= LEAF_ITEMS || narrow {
            out.push(Cell {
                ordinals: held,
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

/// The start of the first item at or after ordinal `at`; None past the track's end.
pub(super) fn start_at(reads: &EventReads<'_>, at: u64) -> Result<Option<i64>, StoreError> {
    if at >= reads.end_ordinal() {
        return Ok(None);
    }
    Ok(reads.node(at..at + 1)?.map(|s| s.first_start))
}
