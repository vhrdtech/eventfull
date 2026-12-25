//! The merge rule: segments into glyphs, one pass for normal items and one for errors, never across a cell line.
//!
//! Every rule here is in ticks, against thresholds in points times the ticks of a point, so what merges and how it
//! is drawn depends on the items and the scale alone, not on where the window starts.

use std::ops::Range;

use eventfull_store::Segment;
use eventfull_time::Tick;

use super::{
    EventLaneInput, FlagMasks, GROUP_MIN_PX, Glyph, GroupGlyph, GroupMark, GroupShape, HISTOGRAM_MIN_PX, INSTANT_BELOW_PX,
    INSTANT_ERROR_HALF_PX, INSTANT_HALF_PX, MERGE_GAP_PX, MERGE_NARROW_PX, Mark, Severity, level,
};

/// A cell a segment belongs to that never merges: a segment read in only because it reaches into the cells read.
pub(super) const ALONE: usize = usize::MAX;

/// When two neighbours merge into one glyph.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Rule {
    /// The glyph rule: the gap between them is under [MERGE_GAP_PX] and one of them is narrow.
    Glyphs,
    /// The row rule of packet rows (S8): the next starts less than this many points after the last start taken in,
    /// whatever their lengths.
    Rows(f64),
}

/// Segments merged into one glyph.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Merged {
    pub(super) start: i64,
    pub(super) end: i64,
    /// The latest start taken in: the row rule counts from it.
    last: i64,
    first: u64,
    past: u64,
    count: u64,
    pub(super) flags: u32,
    /// Whether every segment taken in said its flags: a chunk known from its directory alone does not.
    flags_known: bool,
    /// Chunks of its items no read has checked ([Segment::Group]'s `unread`).
    unread: u32,
    /// The indices of the lane's segments it took in, first to last; those of the other pass among them are not its.
    pub(super) leaves: Range<usize>,
    /// The ordinal of an item alone.
    pub(super) single: Option<u64>,
    exact: bool,
    error: bool,
    /// Its cell, [ALONE] for one that never merges.
    pub(super) cell: usize,
}

/// Points as ticks: `px` times the ticks of a point.
fn ticks(px: f64, tpp: f64) -> f64 {
    px * tpp
}

/// A count of ticks, for comparing against [ticks].
#[expect(clippy::cast_precision_loss, reason = "a span of ticks against a drawn scale")]
fn span(a: i64, b: i64) -> f64 {
    b.saturating_sub(a) as f64
}

impl Merged {
    fn narrow(&self, tpp: f64) -> bool {
        self.single.is_none() || span(self.start, self.end) < ticks(MERGE_NARROW_PX, tpp)
    }

    fn of(s: &Segment, at: usize, cell: usize, error: bool) -> Self {
        let ords = s.ordinals();
        let single = match s {
            Segment::Single { ordinal, .. } => Some(*ordinal),
            Segment::Group { .. } | Segment::Entries { .. } => None,
        };
        Self {
            start: s.start(),
            end: s.end().max(s.start()),
            last: s.start(),
            first: ords.start,
            past: ords.end,
            // an error mark counts the errors it knows: none of a store group's, whose items the normal pass counts
            count: if error && single.is_none() { 0 } else { s.count() },
            flags: s.flags().unwrap_or(0),
            flags_known: s.flags().is_some(),
            unread: match s {
                Segment::Single { .. } => 0,
                Segment::Group { unread, .. } | Segment::Entries { unread, .. } => *unread,
            },
            leaves: at..at + 1,
            single,
            // a store group holding an error also holds normal items: its errors are not counted
            exact: !(error && single.is_none()),
            error,
            cell,
        }
    }

    /// Takes `n` in when both lie in one cell and `rule` merges them.
    fn absorb(&mut self, n: &Self, (tpp, rule): (f64, Rule)) -> bool {
        if self.cell == ALONE || n.cell != self.cell {
            return false;
        }
        let apart = match rule {
            Rule::Glyphs => span(self.end, n.start) >= ticks(MERGE_GAP_PX, tpp) || !(self.narrow(tpp) || n.narrow(tpp)),
            Rule::Rows(line_px) => span(self.last, n.start) >= ticks(line_px, tpp),
        };
        if apart {
            return false;
        }
        self.start = self.start.min(n.start);
        self.end = self.end.max(n.end);
        self.last = self.last.max(n.last);
        self.first = self.first.min(n.first);
        self.past = self.past.max(n.past);
        self.count += n.count;
        self.flags |= n.flags;
        self.flags_known &= n.flags_known;
        self.unread = self.unread.saturating_add(n.unread);
        self.leaves.end = n.leaves.end;
        self.single = None;
        self.exact &= n.exact;
        true
    }
}

/// Whether `s` belongs to the normal pass: all but an error alone. A group holding an error is in both passes: its
/// items count in the normal glyph and the error's mark is drawn on top of it. A chunk whose flags are unknown is
/// normal.
pub(super) fn normal(s: &Segment, masks: FlagMasks) -> bool {
    !matches!(s, Segment::Single { .. }) || !error(s, masks)
}

/// Whether the flags of `s` hold an error; unknown flags hold none.
pub(super) fn error(s: &Segment, masks: FlagMasks) -> bool {
    s.flags().is_some_and(|f| f & masks.error != 0)
}

/// The segments of a lane merged in two passes, normal items and errors, each in along order; `cells[i]` is the cell
/// of `leaves[i]`, and segments from `errors_only` on go to the errors' pass alone. `tpp` is the ticks of a point. The
/// passes go to `normal` and `errors`, cleared; `rule` says when neighbours merge.
pub(super) fn passes(
    leaves: &[Segment],
    cells: &[usize],
    errors_only: usize,
    (tpp, masks, rule): (f64, FlagMasks, Rule),
    (normal, errors): (&mut Vec<Merged>, &mut Vec<Merged>),
) {
    normal.clear();
    errors.clear();
    let push = |pass: &mut Vec<Merged>, m: Merged| {
        if !pass.last_mut().is_some_and(|l| l.absorb(&m, (tpp, rule))) {
            pass.push(m);
        }
    };
    for (at, s) in leaves.iter().enumerate() {
        let cell = cells.get(at).copied().unwrap_or(ALONE);
        if error(s, masks) {
            push(errors, Merged::of(s, at, cell, true));
        }
        if at < errors_only && self::normal(s, masks) {
            push(normal, Merged::of(s, at, cell, false));
        }
    }
}

/// Moves each item alone of `pass` to where `shown_at` says it shows, keeping its length, then puts each cell's
/// glyphs back in order of their starts: labels are placed in that order. Sorted in place, it allocates nothing.
pub(super) fn show_at(pass: &mut [Merged], shown_at: &dyn Fn(u64) -> Option<Tick>) {
    for m in pass.iter_mut() {
        if let Some(t) = m.single.and_then(shown_at) {
            let length = m.end.saturating_sub(m.start);
            m.start = t.0;
            m.last = t.0;
            m.end = t.0.saturating_add(length);
        }
    }
    for cell in pass.chunk_by_mut(|a, b| a.cell == b.cell) {
        cell.sort_unstable_by_key(|m| (m.start, m.first));
    }
}

/// The glyph of `m`, laid out whole along the axis by `along` (past the lane's edges too), then held to a lane `len`
/// long: the glyph's size and shape come from its ticks and `tpp`, the ticks of a point, before it is held. It is
/// drawn in `band` across, in row `row` (TL-199).
pub(super) fn mark(
    m: &Merged,
    (category, band, row): (Option<u8>, (f64, f64), u16),
    input: &EventLaneInput<'_>,
    (along, len, tpp): (&dyn Fn(i64) -> f64, f64, f64),
) -> Mark {
    // a normal glyph holding an error is drawn with the error's own mark on top of it
    let severity = if m.error {
        Severity::Error
    } else {
        input.flags.masks().severity(m.flags & !input.flags.masks().error)
    };
    let (a0, a1) = (along(m.start), along(m.end));
    let width = span(m.start, m.end);
    let (reach0, reach1, glyph) = if m.single.is_some() {
        if width < ticks(INSTANT_BELOW_PX, tpp) {
            let half_px = if m.error { INSTANT_ERROR_HALF_PX } else { INSTANT_HALF_PX };
            let mid = f64::midpoint(a0, a1);
            (mid - half_px, mid + half_px, Glyph::Instant { half_px })
        } else {
            (a0, a1, Glyph::Span)
        }
    } else {
        let shape = if width < ticks(HISTOGRAM_MIN_PX, tpp) {
            GroupShape::Solid
        } else {
            match input.glyph {
                GroupGlyph::Histogram | GroupGlyph::Unknown(_) => GroupShape::Histogram,
                GroupGlyph::Block => GroupShape::Block,
                GroupGlyph::Hatched => GroupShape::Hatched,
            }
        };
        let g = GroupMark {
            shape,
            level: level(m.count, input.scale),
            over: m.count > input.scale.full_count(),
            bins: 0..0,
            bins_from: a0,
            bin_px: super::BIN_PX,
            exact: m.exact,
        };
        (a0, a1.max(a0 + GROUP_MIN_PX), Glyph::Group(g))
    };
    Mark {
        along0: reach0.clamp(0.0, len),
        along1: reach1.clamp(0.0, len),
        reach: (reach0, reach1),
        start: Tick(m.start),
        end: Tick(m.end),
        ordinals: m.first..m.past,
        count: m.count,
        flags: m.flags,
        flags_known: m.flags_known,
        unread: m.unread,
        unknown: !m.flags_known && input.flags.draws_flags(),
        severity,
        category: if m.single.is_some() { category } else { None },
        glyph,
        band,
        row,
    }
}

#[cfg(test)]
mod tests {
    use eventfull_store::Segment;

    use super::{ALONE, Rule, passes};
    use crate::events::FlagMasks;

    const MASKS: FlagMasks = FlagMasks { error: 1, warning: 2 };

    /// A chunk known from its directory alone has no flags: it merges into the normal pass, never the errors', and
    /// the glyph it joins says its flags are not all known.
    #[test]
    fn a_chunk_without_flags_is_normal_and_unknown() {
        let leaves = [
            Segment::Group {
                first: 0,
                past: 10,
                count: 10,
                start: 0,
                end: 9,
                flags: 1,
                unread: 0,
            },
            Segment::Entries {
                first: 10,
                past: 20,
                count: 10,
                start: 10,
                end: 19,
                flags: None,
                unread: 1,
            },
            Segment::Single { ordinal: 20, start: 100, end: 100, flags: 0 },
        ];
        let (mut normal, mut errors) = (Vec::new(), Vec::new());
        passes(&leaves, &[0, 0, 0], leaves.len(), (1.0, MASKS, Rule::Glyphs), (&mut normal, &mut errors));
        assert_eq!(normal.len(), 2, "{normal:?}");
        let joined = normal.first().expect("the merged groups");
        assert_eq!(joined.leaves, 0..2, "{joined:?}");
        assert!(!joined.flags_known, "{joined:?}");
        assert!(normal.get(1).is_some_and(|m| m.flags_known), "{normal:?}");
        assert_eq!(errors.len(), 1, "the group's error alone: {errors:?}");
        assert!(errors.iter().all(|m| m.leaves == (0..1)), "{errors:?}");
    }

    /// Neighbours that would merge stay apart across a cell line, and a segment that only reaches in never merges.
    #[test]
    fn nothing_merges_across_a_cell_line() {
        let one = |ordinal: u64, start: i64| Segment::Single { ordinal, start, end: start, flags: 0 };
        let leaves = [one(0, 0), one(1, 1), one(2, 2), one(3, 3)];
        let (mut normal, mut errors) = (Vec::new(), Vec::new());
        passes(&leaves, &[0, 0, 1, 1], leaves.len(), (1.0, MASKS, Rule::Glyphs), (&mut normal, &mut errors));
        let parts: Vec<_> = normal.iter().map(|m| m.leaves.clone()).collect();
        assert_eq!(parts, [0..2, 2..4], "{normal:?}");
        passes(&leaves, &[ALONE, 0, 0, 0], leaves.len(), (1.0, MASKS, Rule::Glyphs), (&mut normal, &mut errors));
        let parts: Vec<_> = normal.iter().map(|m| m.leaves.clone()).collect();
        assert_eq!(parts, [0..1, 1..4], "{normal:?}");
    }
}
