//! The lane's one read: the store's segments of the window at a point's ticks, within the lane's budget; and the
//! histograms built from them.

use std::ops::Range;

use eventfull_store::{Segment, StoreError};
use eventfull_time::{ClockKey, TickSpan};

use super::bins::{Bin, BinCache};
use super::cells::Cell;
use super::layer_reads::LayerReads;
use super::layers::Part;
use super::merge::{self, Merged};
use super::{BIN_PX, CountScale, ERROR_COLUMNS_MAX, FlagMasks, Glyph, GroupShape, Mark};

/// The segments of `range` at `window`, at most `budget` of them, in order, into `out`, cleared; and the first segment
/// the budget left out.
pub(super) fn lane(
    reads: LayerReads<'_, '_>,
    range: TickSpan,
    window: u64,
    budget: usize,
    out: &mut Vec<Segment>,
) -> Result<Option<Segment>, StoreError> {
    out.clear();
    for s in reads.segments(range, window)? {
        let s = s?;
        if out.len() >= budget {
            return Ok(Some(s));
        }
        out.push(s);
    }
    Ok(None)
}

/// Where a lane reads its bins.
pub(super) struct Cached {
    /// The track's clock.
    pub clock: ClockKey,
    /// The ticks whose bins are read: the window and a reach past each edge.
    pub clip: Range<i64>,
    /// The first ordinal of the cells read.
    pub held: u64,
    /// The ticks of a point, as a window of the store's segments.
    pub window: u64,
    /// The ticks of a point.
    pub tpp: f64,
    /// The bits of an error.
    pub error: u32,
}

/// The segments of `range` from `cache` into `out`, cleared: the store's segments reaching in from before the cells,
/// then the bins of `range` within `at.clip`, joined into columns of a point at most and held to `cells`
/// ([held_to_cells], `spare` its room). Neighbouring columns without errors in one histogram bar and one of `cells`
/// are joined: the merge joins them anyway, and the bars count them alike. False, `out` to be read from the store
/// instead, when the cache's budget ran out before its bins were built.
pub(super) fn cached(
    reads: LayerReads<'_, '_>,
    (cache, cells): (&mut BinCache, &[Cell]),
    range: TickSpan,
    at: &Cached,
    (out, spare): (&mut Vec<Segment>, &mut Vec<Segment>),
) -> Result<bool, StoreError> {
    out.clear();
    if reads.first_ordinal().is_some_and(|f| f < at.held) {
        for s in reads.segments(range, at.window)? {
            let s = s?;
            if s.ordinals().end > at.held {
                break;
            }
            out.push(s);
        }
    }
    let reaching = out.len();
    let ticks = range.start().0.max(at.clip.start)..range.end().0.min(at.clip.end);
    if !reads.columns(cache, at.clock, (ticks, at.tpp), out)? {
        return Ok(false);
    }
    held_to_cells(reads, cells, (out, reaching), spare)?;
    join_in_bars(out, reaching, cells, at);
    Ok(true)
}

/// Holds the bins of `out` from `from` on to `cells`, in order: a bin is cut by ticks, so one may hold items of two
/// cells, or items past the last cell, where the layer shows no further. Such a bin is cut at the cell lines, each part
/// summed from the store, so a group from bins holds the items the store's segments give it. `spare` is the room.
fn held_to_cells(
    reads: LayerReads<'_, '_>,
    cells: &[Cell],
    (out, from): (&mut Vec<Segment>, usize),
    spare: &mut Vec<Segment>,
) -> Result<(), StoreError> {
    spare.clear();
    let mut c = 0;
    for s in out.drain(from..) {
        let o = s.ordinals();
        while cells.get(c).is_some_and(|x| x.ordinals.end <= o.start) {
            c += 1;
        }
        for cell in cells.get(c..).unwrap_or_default() {
            let part = o.start.max(cell.ordinals.start)..o.end.min(cell.ordinals.end);
            if part.is_empty() {
                break;
            }
            if part == o {
                spare.push(s);
            } else if let Some(n) = reads.node(part.clone())? {
                spare.push(Bin::of(part, &n).segment());
            }
        }
    }
    out.append(spare);
    Ok(())
}

/// Joins the segments of `out` from `from` on that lie in one histogram bar and one of `cells`, neither holding an
/// error.
fn join_in_bars(out: &mut Vec<Segment>, from: usize, cells: &[Cell], at: &Cached) {
    let bar_t = BIN_PX * at.tpp;
    let mut c = 0;
    let mut cell_of = |o: u64| {
        while cells.get(c).is_some_and(|x| x.ordinals.end <= o) {
            c += 1;
        }
        c
    };
    let mut kept = from;
    let mut last: Option<(i64, usize)> = None;
    for i in from..out.len() {
        let Some(&s) = out.get(i) else { break };
        let key = (s.flags().unwrap_or(0) & at.error == 0).then(|| (bar_of(s.start(), bar_t), cell_of(s.ordinals().start)));
        let prev = kept.checked_sub(1).filter(|&p| p >= from && key.is_some() && key == last);
        if let Some(p) = prev.and_then(|p| out.get_mut(p)) {
            *p = joined(p, &s);
        } else {
            if let Some(slot) = out.get_mut(kept) {
                *slot = s;
            }
            kept += 1;
        }
        last = key;
    }
    out.truncate(kept);
}

/// Segments `a` and `b`, `b` after `a`, as one group.
fn joined(a: &Segment, b: &Segment) -> Segment {
    Segment::Group {
        first: a.ordinals().start,
        past: b.ordinals().end,
        count: a.count() + b.count(),
        start: a.start(),
        end: a.end().max(b.end()),
        flags: a.flags().unwrap_or(0) | b.flags().unwrap_or(0),
        unread: unread(a).saturating_add(unread(b)),
    }
}

/// Chunks of the items of `s` no read has checked.
fn unread(s: &Segment) -> u32 {
    match s {
        Segment::Single { .. } => 0,
        Segment::Group { unread, .. } | Segment::Entries { unread, .. } => *unread,
    }
}

/// The histogram bar of tick `t`, bars `bar_t` ticks wide from tick 0.
#[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "a bar of the tick grid")]
fn bar_of(t: i64, bar_t: f64) -> i64 {
    (t as f64 / bar_t).floor() as i64
}

/// The errors among the items of layer `part` from the lane's ordinal `from` on that start by tick `hi`, the part of
/// the window past the lane's bound: the items in blocks of 2^k ordinals, aligned so a pan keeps them, at most
/// [ERROR_COLUMNS_MAX] and one, each summarised by [EventReads::node] from the stored tree; a block whose flags hold
/// an error is a group of it, its count of errors unknown. Added to `out`, in the lane's ordinals.
pub(super) fn errors_past(part: &Part<'_, '_>, from: u64, hi: i64, masks: FlagMasks, out: &mut Vec<Segment>) -> Result<(), StoreError> {
    let reads = part.reads;
    let from = part.run(from.clamp(part.base, part.ordinals().end));
    let past = part.lower_bound(hi.saturating_add(1))?.clamp(from, part.own.end);
    let n = past.saturating_sub(from);
    let size = n.div_ceil(ERROR_COLUMNS_MAX).max(1).next_power_of_two();
    let mut a = from;
    while a < past {
        let b = ((a / size + 1) * size).min(past);
        if let Some(s) = reads.node(a..b)?.filter(|s| s.flags & masks.error != 0) {
            out.push(Segment::Group {
                first: part.lane(a),
                past: part.lane(b),
                count: b - a,
                start: s.first_start,
                end: s.latest_end,
                flags: s.flags,
                unread: s.unread,
            });
        }
        a = b;
    }
    Ok(())
}

/// Fills the bars of each histogram group of `marks` from the segments it merged, `normal[i]` for `marks[i]`: a bar
/// per [BIN_PX] of time on a grid of ticks from tick 0 (`tpp` ticks a point), each segment's count in the bar its
/// start falls in, on the lane's fixed log scale ([level](super::level)). A bar depends on its own items and the
/// scale only, so a pan never changes it. The segments are a point wide at most, so the bars need no read of their
/// own. `along` lays a tick out along the axis, past the lane's edges too. The bars go to `bins`, counted in `counts`.
pub(super) fn histograms(
    (marks, normal, leaves): (&mut [Mark], &[Merged], &[Segment]),
    masks: FlagMasks,
    (along, tpp): (&dyn Fn(i64) -> f64, f64),
    scale: CountScale,
    (counts, bins): (&mut Vec<u64>, &mut Vec<f64>),
) {
    let bin_t = BIN_PX * tpp;
    let bin_of = |t: i64| bar_of(t, bin_t);
    for (m, merged) in marks.iter_mut().zip(normal) {
        let Glyph::Group(g) = &mut m.glyph else { continue };
        if g.shape != GroupShape::Histogram {
            continue;
        }
        let ours = || leaves.get(merged.leaves.clone()).unwrap_or_default().iter().filter(|s| merge::normal(s, masks));
        let (Some(k0), Some(k1)) = (ours().next().map(|s| bin_of(s.start())), ours().next_back().map(|s| bin_of(s.start()))) else {
            continue;
        };
        let n = usize::try_from(k1.saturating_sub(k0)).map_or(1, |d| d.saturating_add(1)).min(BINS_MAX);
        counts.clear();
        counts.resize(n, 0);
        for s in ours() {
            let k = usize::try_from(bin_of(s.start()).saturating_sub(k0)).unwrap_or(0).min(n - 1);
            if let Some(b) = counts.get_mut(k) {
                *b += s.count();
            }
        }
        #[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "the tick a bin starts at")]
        let from = (k0 as f64 * bin_t).floor() as i64;
        g.bins_from = along(from);
        let bar = |c: u64| if c == 0 { 0.0 } else { super::level(c, scale) };
        let at = bins.len();
        bins.extend(counts.iter().map(|&c| bar(c)));
        g.bins = at..bins.len();
    }
}

/// The most bars a group's histogram has: a group is a cell's at most, a few hundred points wide.
const BINS_MAX: usize = 1 << 16;
