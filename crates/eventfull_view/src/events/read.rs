//! The row's one read: the store's segments of the window at a point's ticks, within the row's budget; and the
//! histograms built from them.

use eventfull_store::{EventReads, Segment, StoreError};
use eventfull_time::TickSpan;

use super::merge::{self, Merged};
use super::{BIN_PX, FlagMasks, Glyph, GroupShape, LEVEL_MIN, Mark};

/// The segments of `range` at `window`, at most `budget` of them, in order; and the start tick of the first
/// segment the budget left out.
pub(super) fn row(reads: &EventReads<'_>, range: TickSpan, window: u64, budget: usize) -> Result<(Vec<Segment>, Option<i64>), StoreError> {
    let mut out = Vec::new();
    for s in reads.segments(range, window)? {
        let s = s?;
        if out.len() >= budget {
            return Ok((out, Some(s.start())));
        }
        out.push(s);
    }
    Ok((out, None))
}

/// Fills the bars of each histogram group of `marks` from the segments it merged, `normal[i]` for `marks[i]`, each
/// segment's count in the bar its start falls in, scaled to the row's fullest bar. The segments are a point wide
/// at most, so the bars need no read of their own.
pub(super) fn histograms(marks: &mut [Mark], normal: &[Merged], leaves: &[Segment], masks: FlagMasks, along: &dyn Fn(i64) -> f64) {
    let mut counts: Vec<(usize, Vec<u64>)> = Vec::new();
    for (i, (m, merged)) in marks.iter().zip(normal).enumerate() {
        let Glyph::Group(g) = &m.glyph else { continue };
        if g.shape != GroupShape::Histogram {
            continue;
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "bins over a drawn width")]
        let n = ((m.along1 - m.along0) / BIN_PX).ceil().max(1.0) as usize;
        let mut bins = vec![0u64; n];
        for s in leaves.get(merged.leaves.clone()).unwrap_or_default().iter().filter(|s| merge::normal(s, masks)) {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a bin index, held to the bins")]
            let k = (((along(s.start()) - m.along0) / BIN_PX).max(0.0) as usize).min(n - 1);
            if let Some(b) = bins.get_mut(k) {
                *b += s.count();
            }
        }
        counts.push((i, bins));
    }
    let full = counts.iter().flat_map(|(_, b)| b.iter().copied()).max().unwrap_or(1).max(1);
    #[expect(clippy::cast_precision_loss, reason = "a drawn height")]
    let scale = (full as f64).ln_1p();
    for (i, b) in counts {
        if let Some(Glyph::Group(g)) = marks.get_mut(i).map(|m| &mut m.glyph) {
            #[expect(clippy::cast_precision_loss, reason = "a drawn height")]
            let bar = |c: u64| {
                if c == 0 {
                    0.0
                } else {
                    ((c as f64).ln_1p() / scale).clamp(LEVEL_MIN, 1.0)
                }
            };
            g.bins = b.into_iter().map(bar).collect();
        }
    }
}
