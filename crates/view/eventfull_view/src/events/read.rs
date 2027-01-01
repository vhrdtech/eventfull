//! The lane's one read: the store's segments of the window at a point's ticks, within the lane's budget; and the
//! histograms built from them.

use std::ops::Range;

use eventfull_store::{Segment, StoreError};
use eventfull_time::{ClockKey, TickSpan};

use super::bins::{Bin, BinCache, bar_shift};
use super::cells::Cell;
use super::layer_reads::LayerReads;
use super::layers::Part;
use super::merge::{self, Merged};
use super::{BIN_PX, CountScale, ERROR_COLUMNS_MAX, FlagMasks, Glyph, GroupShape, MERGE_GAP_PX, Mark};

/// The segments of `range` at `window`, leaf blocks narrower than `leaf_window` whole, at most `budget` of them, in order,
/// into `out`, cleared; and the first segment the budget left out.
pub(super) fn lane(
    reads: LayerReads<'_, '_>,
    range: TickSpan,
    (window, leaf_window): (u64, u64),
    budget: usize,
    out: &mut Vec<Segment>,
) -> Result<Option<Segment>, StoreError> {
    out.clear();
    for s in reads.segments_by_leaf(range, window, leaf_window)? {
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
    if reads.first().is_some_and(|f| f < at.held) {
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
pub(super) fn held_to_cells(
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
/// error, and that stand under [BIN_PX] apart: a wider gap is the merge's to judge.
fn join_in_bars(out: &mut Vec<Segment>, from: usize, cells: &[Cell], at: &Cached) {
    let shift = bar_shift(at.tpp);
    let mut c = 0;
    let mut cell_of = |o: u64| {
        while cells.get(c).is_some_and(|x| x.ordinals.end <= o) {
            c += 1;
        }
        c
    };
    #[expect(clippy::cast_precision_loss, reason = "a gap of ticks against a drawn scale")]
    let near = |a: &Segment, b: &Segment| (b.start().saturating_sub(a.end()) as f64) < BIN_PX * at.tpp;
    let mut kept = from;
    let mut last: Option<(i64, usize)> = None;
    for i in from..out.len() {
        let Some(&s) = out.get(i) else { break };
        let key = (s.flags().unwrap_or(0) & at.error == 0).then(|| (s.start() >> shift, cell_of(s.ordinals().start)));
        let prev = kept.checked_sub(1).filter(|&p| p >= from && key.is_some() && key == last);
        if let Some(p) = prev.and_then(|p| out.get_mut(p)).filter(|p| near(p, &s)) {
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

/// The errors among the items of layer `part` from the lane's ordinal `from` on that start by tick `hi`, the part of
/// the window past the lane's bound: the items in blocks of 2^k ordinals, aligned so a pan keeps them, at most
/// [ERROR_COLUMNS_MAX] and one, each summarised by [JoinedReads::node](eventfull_store::JoinedReads::node) from the stored tree; a block whose flags hold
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

/// Fills the bars of each histogram group of `marks` from the segments of its lane, `normal[i]` for `marks[i]`.
///
/// The bars lie on a [BarGrid] of ticks, so zooming only stretches them. Each item is shared by distance between its
/// bar and the two beside it ([share]), which levels a steady signal. A bar two groups meet in holds the items of
/// both, so a cell line does not show. A bar whole in a pause stays empty
/// ([BarGrid::clear_pauses]). Near a level's end the counts go over to the next level's ([BarGrid::blend]).
/// The height is on the lane's fixed log scale ([level_of](super::level_of)). It depends on the items within three
/// bars and on the scale, so a pan never changes it.
///
/// The segments are a bar wide at most, so the bars need no read of their own. `along` lays a tick out along the axis,
/// past the lane's edges too. The bars go to `bins`, counted in `counts`.
pub(super) fn histograms(
    (marks, normal, leaves): (&mut [Mark], &[Merged], &[Segment]),
    masks: FlagMasks,
    (along, tpp): (&dyn Fn(i64) -> f64, f64),
    scale: CountScale,
    (counts, bins, items): (&mut Vec<f64>, &mut Vec<f64>, &mut Vec<Range<u64>>),
) {
    let grid = BarGrid::new(tpp);
    for (m, merged) in marks.iter_mut().zip(normal) {
        let Glyph::Group(g) = &mut m.glyph else { continue };
        if g.shape != GroupShape::Histogram {
            continue;
        }
        let ours = leaves.get(merged.leaves.clone()).unwrap_or_default();
        let mut own = ours.iter().filter(|s| merge::normal(s, masks));
        let Some(first) = own.next() else { continue };
        let last = own.next_back().unwrap_or(first);
        // a bar more at each end for what its items share there, from an even bar on: a bar of the next level is two
        let k0 = (grid.bar_of(first.start()) - 1) & !1;
        let k1 = grid.bar_of(reaches(last)).saturating_add(1);
        let pairs = usize::try_from(k1.saturating_sub(k0)).map_or(1, |d| d / 2 + 1).min(BINS_MAX / 2);
        // and a bar past both ends, which the next level's bars take from
        let from = k0 - 1;
        counts.clear();
        counts.resize(2 * pairs + 2, 0.0);
        let to = from.saturating_add(i64::try_from(counts.len()).unwrap_or(i64::MAX));
        let (before, rest) = leaves.split_at(merged.leaves.start.min(leaves.len()));
        let near = before.iter().rev().take_while(|s| grid.bar_of(reaches(s)) >= from - 2);
        let on = rest.iter().take_while(|s| grid.bar_of(s.start()) <= to);
        for s in near.chain(on).filter(|s| merge::normal(s, masks)) {
            grid.count(s, from, counts);
        }
        g.bins_from = along(grid.start(k0));
        g.bin_px = grid.width_px;
        let at = bins.len();
        for four in counts.windows(4).step_by(2) {
            let &[a, b, c, d] = four else { continue };
            // a bar of the next level, from its two bars and the one at each side: the quadratic B-spline's two-scale rule
            let next = (a + 3.0 * (b + c) + d) / 8.0;
            bins.extend([b, c].map(|own| own + (next - own) * grid.blend));
        }
        g.bins = at..bins.len();
        items.resize(at, 0..0);
        items.resize(bins.len(), 0..0);
        grid.name_items(ours.iter().filter(|s| merge::normal(s, masks)), (k0, items.get_mut(at..).unwrap_or_default()));
        let bars = bins.get_mut(at..).unwrap_or_default();
        grid.clear_pauses(ours.iter().filter(|s| merge::normal(s, masks)), tpp, (k0, bars));
        for b in bars.iter_mut().filter(|b| **b > 0.0) {
            *b = super::level_of(*b * grid.to_scale, scale);
        }
    }
}

/// The bars of a lane's histograms at one scale: a power of two of ticks each, from tick 0.
#[derive(Debug, Clone, Copy)]
struct BarGrid {
    /// A bar is `2^shift` ticks, the least that is [BIN_PX] points or more.
    shift: u32,
    /// A bar's points: under twice [BIN_PX], more only where one tick is.
    width_px: f64,
    /// How far the bars have gone over to the next level's, twice as long: 0 for the upper half of a level's octave,
    /// then rising to 1 where a bar is [BIN_PX] wide and the next level takes over.
    blend: f64,
    /// A bar's count to the items in [BIN_PX] points of its time, what the height tells at every level.
    to_scale: f64,
}

impl BarGrid {
    #[expect(clippy::cast_precision_loss, reason = "a bar's ticks against a drawn scale")]
    fn new(tpp: f64) -> Self {
        let shift = bar_shift(tpp);
        let width_px = (1u64 << shift) as f64 / tpp;
        let octave = (width_px / BIN_PX).log2();
        Self {
            shift,
            width_px,
            blend: (1.0 - octave / BLEND_OCTAVES).clamp(0.0, 1.0),
            to_scale: (BIN_PX / width_px).max(0.5),
        }
    }

    /// The bar tick `t` lies in.
    fn bar_of(&self, t: i64) -> i64 {
        t >> self.shift
    }

    /// The first tick of bar `k`.
    fn start(&self, k: i64) -> i64 {
        k.saturating_mul(1 << self.shift)
    }

    /// Puts the ordinals of the segments of `own` into the ranges of the bars their items start in, `items` from bar `k0`
    /// on: a bar holds every item that starts in it, and those of its segments that start beside it.
    fn name_items<'s>(&self, own: impl Iterator<Item = &'s Segment>, (k0, items): (i64, &mut [Range<u64>])) {
        let bar = |t: i64| usize::try_from(self.bar_of(t).saturating_sub(k0)).unwrap_or(0);
        for s in own {
            let (from, o) = (bar(s.start()), s.ordinals());
            // an item alone reaches at most a bar on, which its end may pass
            let to = bar(reaches(s)).max(bar(s.end()).clamp(from, from + 1));
            for held in items.iter_mut().take(to + 1).skip(from) {
                *held = if held.is_empty() {
                    o.clone()
                } else {
                    held.start.min(o.start)..held.end.max(o.end)
                };
            }
        }
    }

    /// Empties the bars of `bars`, from bar `k0` on, that lie whole in a pause between the items of `own`: a gap that
    /// parts groups in an event lane ([MERGE_GAP_PX]). A packet lane's groups reach over wider ones, and there a bar
    /// would show the shares of the items beside the pause: those go to the bar at their side of it, so the sum stays.
    #[expect(clippy::cast_precision_loss, reason = "a gap of ticks against a drawn scale")]
    fn clear_pauses<'s>(&self, own: impl Iterator<Item = &'s Segment>, tpp: f64, (k0, bars): (i64, &mut [f64])) {
        let bar = |t: i64| usize::try_from(self.bar_of(t).saturating_sub(k0)).unwrap_or(0);
        let mut end: Option<i64> = None;
        for s in own {
            if let Some(end) = end.filter(|e| s.start().saturating_sub(*e) as f64 >= MERGE_GAP_PX * tpp)
                && let Some([left, empty @ .., right]) = bars.get_mut(bar(end)..=bar(s.start()))
            {
                let n = empty.len();
                for (i, b) in empty.iter_mut().enumerate() {
                    let share = std::mem::take(b);
                    // the middle bar of an odd number goes half to each side
                    let to_right = match (2 * i + 1).cmp(&n) {
                        std::cmp::Ordering::Less => 0.0,
                        std::cmp::Ordering::Equal => 0.5,
                        std::cmp::Ordering::Greater => 1.0,
                    };
                    *left += share * (1.0 - to_right);
                    *right += share * to_right;
                }
            }
            end = Some(end.map_or(s.end(), |e| e.max(s.end())));
        }
    }

    /// Adds the items of `s` to `counts`, the bars from bar `from` on.
    ///
    /// A segment tells its first start, its end and its count: its items are taken as evenly spread over them. One longer
    /// than a bar, a leaf block drawn whole ([AWAY_LEAF_PX](super::AWAY_LEAF_PX)), is counted by parts of a bar at most.
    /// Two points stand for them, placed so that their mean and variance are those of the even items.
    #[expect(clippy::cast_precision_loss, reason = "a drawn height")]
    fn count(&self, s: &Segment, from: i64, counts: &mut [f64]) {
        let (n, k) = (s.count(), self.bar_of(s.start()));
        let bar_t = (1u64 << self.shift) as f64;
        if self.width_px > 2.0 * BIN_PX {
            // a tick is wider than a bar need be: its items are its own
            if let Some(c) = usize::try_from(k - from).ok().and_then(|i| counts.get_mut(i)) {
                *c += n as f64;
            }
            return;
        }
        // in bars from bar `k`, an item at the middle of its tick
        let at = (s.start().saturating_sub(self.start(k)) as f64 + 0.5) / bar_t;
        if n < 2 {
            share(at, k - from, n as f64, counts);
            return;
        }
        let long = s.end().saturating_sub(s.start()) as f64 / bar_t;
        let parts = long.ceil().max(1.0);
        let (each, long) = (n as f64 / parts, long / parts);
        let apart = long / 2.0 * ((each + 1.0) / (3.0 * (each - 1.0).max(1.0))).sqrt();
        // only the bars of `counts` are taken from: the parts before them and past them are passed over
        #[expect(clippy::cast_possible_truncation, reason = "bars of a drawn lane, saturated")]
        let whole = |bars: f64| bars as i64;
        let mut part = (((from - k) as f64 - at) / long.max(f64::MIN_POSITIVE)).floor().clamp(1.0, parts) - 1.0;
        while part < parts {
            let mid = at + (part + 0.5) * long;
            let bar = whole((mid - apart).floor().max(0.0));
            if k - from + bar > i64::try_from(counts.len()).unwrap_or(i64::MAX) {
                break;
            }
            for at in [mid - apart, mid + apart] {
                share(at - bar as f64, k - from + bar, each / 2.0, counts);
            }
            part += 1.0;
        }
    }
}

/// How far along its items' starts `s` may reach: to its end for several, which start at most there.
fn reaches(s: &Segment) -> i64 {
    if s.count() > 1 { s.end().max(s.start()) } else { s.start() }
}

/// Adds `n` items at `at` bars, 0 to 2, past the start of bar `k` to `counts`: to its bar and to the two beside it by
/// the quadratic B-spline, whose weights sum to 1. Bars outside `counts` are left out.
fn share(at: f64, k: i64, n: f64, counts: &mut [f64]) {
    let (k, u) = if at < 1.0 { (k, at) } else { (k + 1, at - 1.0) };
    let (before, after) = ((1.0 - u) * (1.0 - u) / 2.0, u * u / 2.0);
    for (k, w) in [(k - 1, before), (k, 1.0 - before - after), (k + 1, after)] {
        if let Some(c) = usize::try_from(k).ok().and_then(|k| counts.get_mut(k)) {
            *c += n * w;
        }
    }
}

/// The part of a level's octave, at its zoomed-out end, over which its bars go over to the next level's.
const BLEND_OCTAVES: f64 = 0.5;

/// The most bars a group's histogram has: a group is a cell's at most, a few hundred points wide.
const BINS_MAX: usize = 1 << 16;

#[cfg(test)]
mod tests {
    use super::*;

    /// A block of the item tree drawn whole is wider than a bar: its items lie evenly over the bars it reaches, none lost.
    #[test]
    fn a_long_groups_items_are_even_over_its_bars() {
        let grid = BarGrid::new(8.0);
        let bar = 1i64 << grid.shift;
        let long = |from: i64, bars: i64| Segment::Group {
            first: 0,
            past: 2048,
            count: 2048,
            start: from,
            end: from + bars * bar,
            flags: 0,
            unread: 0,
        };
        let mut counts = vec![0.0; 40];
        grid.count(&long(8 * bar, 16), 0, &mut counts);
        assert!((counts.iter().sum::<f64>() - 2048.0).abs() < 1e-6, "every item is counted: {counts:?}");
        for c in counts.get(10..22).expect("bars inside") {
            assert!((c - 128.0).abs() < 1.0, "an even bar: {counts:?}");
        }
        // bars in view of a block that starts long before them hold what they hold when all of it is counted
        let mut part = vec![0.0; 6];
        grid.count(&long(8 * bar, 16), 12, &mut part);
        for (a, b) in part.iter().zip(counts.iter().skip(12)) {
            assert!((a - b).abs() < 1e-6, "{part:?} of {counts:?}");
        }
    }
}
