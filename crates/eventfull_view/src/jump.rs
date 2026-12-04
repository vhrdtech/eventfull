//! Where a lane's previous and next data lie outside the window (TL-27): what its jump buttons and keys move the view to.
//!
//! An event lane jumps to the start of the nearest item starting before the window or at or after its end. A series
//! lane jumps between its blocks: stretches of samples with no gap between them. The next block is the first one
//! starting at or after the window's end; the previous block is the last one ending before the window's start, and
//! the jump goes to its last sample. A rescale or a seam between layers that leaves no sample out is no gap.

use eventfull_store::{LayerStretch, StoreError};
use eventfull_time::{Tick, TickSpan};

use crate::events::EventLayers;

/// The ticks a lane's jumps go to from a window, on the lane's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Neighbours {
    /// Where the previous jump goes; None when no data lies before the window.
    pub before: Option<Tick>,
    /// Where the next jump goes; None when no data lies after the window.
    pub after: Option<Tick>,
}

/// The starts of the items of `layers` nearest `window`: the last starting before it and the first starting at or
/// after its end.
///
/// Reads at most the chunks holding those two items and the window's ends.
///
/// # Errors
///
/// The store failed a read.
pub fn event_neighbours(layers: EventLayers<'_, '_>, window: TickSpan) -> Result<Neighbours, StoreError> {
    let Some(first) = layers.first_ordinal() else {
        return Ok(Neighbours::default());
    };
    let end = layers.end_ordinal();
    let lo = layers.lower_bound(window.start().0)?;
    let before = match lo.checked_sub(1).filter(|o| *o >= first) {
        Some(o) => layers.start(o)?.map(Tick),
        None => None,
    };
    let hi = layers.lower_bound(window.end().0)?;
    let after = if hi < end { layers.start(hi)?.map(Tick) } else { None };
    Ok(Neighbours { before, after })
}

/// The places in `stretches` of the stretches that start a block, in order: the first, and each one after a gap.
///
/// A gap lies between two stretches when the second neither joins the first ([LayerStretch::joins]) nor starts within
/// half a period of where the first's next sample would be. A stretch whose ticks do not form starts a block.
pub fn series_blocks(stretches: &[LayerStretch], out: &mut Vec<usize>) {
    out.clear();
    out.extend((0..stretches.len()).filter(|&k| match k.checked_sub(1).and_then(|p| stretches.get(p)) {
        None => true,
        Some(b) => stretches.get(k).is_none_or(|a| gap(b, a)),
    }));
}

/// Whether samples are missing between stretch `b` and stretch `a`, the one after it.
pub(crate) fn gap(b: &LayerStretch, a: &LayerStretch) -> bool {
    if a.joins {
        return false;
    }
    let (Some(last), Some(next), Some(first)) = (b.last_tick(), b.tick(b.samples().end), a.first_tick()) else {
        return true;
    };
    let slack = next.saturating_sub(last) / 2;
    first > next.saturating_add(slack)
}

/// Where the jumps of a series lane go from `window`, `blocks` being [series_blocks] of `stretches`.
///
/// Next is the first sample of the first block starting at or after its end; previous the last sample of the last
/// block ending before its start.
pub fn series_neighbours(stretches: &[LayerStretch], blocks: &[usize], window: TickSpan) -> Neighbours {
    let first_of = |b: &usize| stretches.get(*b).and_then(LayerStretch::first_tick);
    let last_of = |k: usize| {
        let end = blocks.get(k + 1).copied().unwrap_or(stretches.len());
        end.checked_sub(1).and_then(|e| stretches.get(e)).and_then(LayerStretch::last_tick)
    };
    let (lo, hi) = (window.start().0, window.end().0);
    let next = blocks.partition_point(|b| first_of(b).is_none_or(|t| t < hi));
    let after = blocks.get(next).and_then(first_of).map(Tick);
    let prev = partition(blocks.len(), |k| last_of(k).is_none_or(|t| t < lo));
    let before = prev.checked_sub(1).and_then(last_of).map(Tick);
    Neighbours { before, after }
}

/// The first of `0..n` for which `before` is false, `before` true for a prefix of them.
fn partition(n: usize, before: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if before(mid) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}
