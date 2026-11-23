//! The lane's one read: the store's segments of the window at a point's ticks, within the lane's budget; and the
//! histograms built from them.

use eventfull_store::{EventReads, Segment, StoreError};
use eventfull_time::TickSpan;

use super::merge::{self, Merged};
use super::{BIN_PX, CountScale, ERROR_COLUMNS_MAX, FlagMasks, Glyph, GroupShape, Mark};

/// The segments of `range` at `window`, at most `budget` of them, in order; and the first segment the budget left
/// out.
pub(super) fn lane(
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

/// The errors among items `from` on that start by tick `hi`, the part of the window past the lane's bound: the items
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

/// Fills the bars of each histogram group of `marks` from the segments it merged, `normal[i]` for `marks[i]`: a bar
/// per [BIN_PX] of time on a grid of ticks from tick 0 (`tpp` ticks a point), each segment's count in the bar its
/// start falls in, on the lane's fixed log scale ([level](super::level)). A bar depends on its own items and the
/// scale only, so a pan never changes it. The segments are a point wide at most, so the bars need no read of their
/// own. `along` lays a tick out along the axis, past the lane's edges too.
pub(super) fn histograms(
    marks: &mut [Mark],
    normal: &[Merged],
    leaves: &[Segment],
    masks: FlagMasks,
    (along, tpp): (&dyn Fn(i64) -> f64, f64),
    scale: CountScale,
) {
    let bin_t = BIN_PX * tpp;
    #[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "a bin of the tick grid")]
    let bin_of = |t: i64| (t as f64 / bin_t).floor() as i64;
    for (m, merged) in marks.iter_mut().zip(normal) {
        let Glyph::Group(g) = &mut m.glyph else { continue };
        if g.shape != GroupShape::Histogram {
            continue;
        }
        let ours: Vec<&Segment> = leaves
            .get(merged.leaves.clone())
            .unwrap_or_default()
            .iter()
            .filter(|s| merge::normal(s, masks))
            .collect();
        let (Some(k0), Some(k1)) = (ours.first().map(|s| bin_of(s.start())), ours.last().map(|s| bin_of(s.start()))) else {
            continue;
        };
        let n = usize::try_from(k1.saturating_sub(k0)).map_or(1, |d| d.saturating_add(1)).min(BINS_MAX);
        let mut bins = vec![0u64; n];
        for s in ours {
            let k = usize::try_from(bin_of(s.start()).saturating_sub(k0)).unwrap_or(0).min(n - 1);
            if let Some(b) = bins.get_mut(k) {
                *b += s.count();
            }
        }
        #[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "the tick a bin starts at")]
        let from = (k0 as f64 * bin_t).floor() as i64;
        g.bins_from = along(from);
        let bar = |c: u64| if c == 0 { 0.0 } else { super::level(c, scale) };
        g.bins = bins.into_iter().map(bar).collect();
    }
}

/// The most bars a group's histogram has: a group is a cell's at most, a few hundred points wide.
const BINS_MAX: usize = 1 << 16;
