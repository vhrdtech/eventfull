//! The row's one read: the store's segments of the window at a point's ticks, within the row's budget; and the
//! histograms built from them.

use eventfull_store::{EventReads, Segment, StoreError};
use eventfull_time::TickSpan;

use super::merge::{self, Merged};
use super::{BIN_PX, CountScale, ERROR_COLUMNS_MAX, FlagMasks, Glyph, GroupShape, Mark};

/// The segments of `range` at `window`, at most `budget` of them, in order; and the first segment the budget left
/// out.
pub(super) fn row(
    reads: &EventReads<'_>,
    range: TickSpan,
    window: u64,
    budget: usize,
) -> Result<(Vec<Segment>, Option<Segment>), StoreError> {
    let mut out = Vec::new();
    for s in reads.segments(range, window)? {
        let s = s?;
        if out.len() >= budget {
            return Ok((out, Some(s)));
        }
        out.push(s);
    }
    Ok((out, None))
}

/// The errors among items `from` on that start by tick `hi`, the part of the window past the row's bound: the items
/// in blocks of 2^k ordinals, aligned so a pan keeps them, at most [ERROR_COLUMNS_MAX] and one, each summarised
/// by [EventReads::node] from the stored tree; a block whose flags hold an error is a group of it, its count of
/// errors unknown.
pub(super) fn errors_past(reads: &EventReads<'_>, from: u64, hi: i64, masks: FlagMasks) -> Result<Vec<Segment>, StoreError> {
    let past = reads.lower_bound(hi.saturating_add(1))?;
    let n = past.saturating_sub(from);
    let size = n.div_ceil(ERROR_COLUMNS_MAX).max(1).next_power_of_two();
    let mut out = Vec::new();
    let mut a = from;
    while a < past {
        let b = ((a / size + 1) * size).min(past);
        if let Some(s) = reads.node(a..b)?.filter(|s| s.flags & masks.error != 0) {
            out.push(Segment::Group {
                first: a,
                past: b,
                count: b - a,
                start: s.first_start,
                end: s.latest_end,
                flags: s.flags,
                unread: s.unread,
            });
        }
        a = b;
    }
    Ok(out)
}

/// Fills the bars of each histogram group of `marks` from the segments it merged, `normal[i]` for `marks[i]`, each
/// segment's count in the bar its start falls in, on the groups' fixed log scale ([level](super::level)): a bar
/// depends on its own items only, so a pan never changes it. The segments are a point wide at most, so the bars need
/// no read of their own. `along` runs on past the row's edges, `len` long: segments of the read past them are no bar's.
pub(super) fn histograms(
    marks: &mut [Mark],
    normal: &[Merged],
    leaves: &[Segment],
    masks: FlagMasks,
    (along, len): (&dyn Fn(i64) -> f64, f64),
    scale: CountScale,
) {
    let mut counts: Vec<(usize, Vec<u64>)> = Vec::new();
    for (i, (m, merged)) in marks.iter().zip(normal).enumerate() {
        let Glyph::Group(g) = &m.glyph else { continue };
        if g.shape != GroupShape::Histogram {
            continue;
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "bins over a drawn width")]
        let n = ((m.along1 - m.along0) / BIN_PX).ceil().max(1.0) as usize;
        let mut bins = vec![0u64; n];
        let in_row = |s: &&Segment| merge::normal(s, masks) && along(s.end()) >= 0.0 && along(s.start()) <= len;
        for s in leaves.get(merged.leaves.clone()).unwrap_or_default().iter().filter(in_row) {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a bin index, held to the bins")]
            let k = (((along(s.start()) - m.along0) / BIN_PX).max(0.0) as usize).min(n - 1);
            if let Some(b) = bins.get_mut(k) {
                *b += s.count();
            }
        }
        counts.push((i, bins));
    }
    for (i, b) in counts {
        if let Some(Glyph::Group(g)) = marks.get_mut(i).map(|m| &mut m.glyph) {
            let bar = |c: u64| if c == 0 { 0.0 } else { super::level(c, scale) };
            g.bins = b.into_iter().map(bar).collect();
        }
    }
}
