//! The merge rule: segments into glyphs, one pass for normal items and one for errors.

use std::ops::Range;

use eventfull_store::Segment;
use eventfull_time::Tick;

use super::{
    EventRowInput, FlagMasks, GROUP_MIN_PX, Glyph, GroupGlyph, GroupMark, GroupShape, HISTOGRAM_MIN_PX, INSTANT_BELOW_PX,
    INSTANT_ERROR_HALF_PX, INSTANT_HALF_PX, MERGE_GAP_PX, MERGE_NARROW_PX, Mark, Severity, level,
};

/// Segments merged into one glyph.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Merged {
    a0: f64,
    a1: f64,
    start: i64,
    end: i64,
    first: u64,
    past: u64,
    count: u64,
    pub(super) flags: u32,
    /// Whether every segment taken in said its flags: a chunk known from its directory alone does not.
    flags_known: bool,
    /// Chunks of its items no read has checked ([Segment::Group]'s `unread`).
    unread: u32,
    /// The indices of the row's segments it took in, first to last; those of the other pass among them are not its.
    pub(super) leaves: Range<usize>,
    /// The ordinal of an item alone.
    pub(super) single: Option<u64>,
    exact: bool,
    /// Whether its count holds items outside the window: a whole block the store gave zoomed out.
    beyond: bool,
    error: bool,
}

impl Merged {
    fn narrow(&self) -> bool {
        self.single.is_none() || self.a1 - self.a0 < MERGE_NARROW_PX
    }

    fn of(s: &Segment, at: usize, view: &View<'_>, error: bool) -> Merged {
        let (a0, a1) = ((view.along)(s.start()), (view.along)(s.end()));
        let ords = s.ordinals();
        let single = match s {
            Segment::Single { ordinal, .. } => Some(*ordinal),
            Segment::Group { .. } | Segment::Entries { .. } => None,
        };
        Merged {
            a0,
            a1: a1.max(a0),
            start: s.start(),
            end: s.end(),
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
            // items starting past the window, or a group's items starting before it, which do not all reach in
            beyond: single.is_none() && (ords.end > view.ordinals.end || ords.start < view.ordinals.start),
            error,
        }
    }

    /// Takes `n` in when the gap to it is under [MERGE_GAP_PX] and one of the two is narrow.
    fn absorb(&mut self, n: &Merged) -> bool {
        if n.a0 - self.a1 >= MERGE_GAP_PX || !(self.narrow() || n.narrow()) {
            return false;
        }
        self.a1 = self.a1.max(n.a1);
        self.start = self.start.min(n.start);
        self.end = self.end.max(n.end);
        self.first = self.first.min(n.first);
        self.past = self.past.max(n.past);
        self.count += n.count;
        self.flags |= n.flags;
        self.flags_known &= n.flags_known;
        self.unread = self.unread.saturating_add(n.unread);
        self.leaves.end = n.leaves.end;
        self.single = None;
        self.exact &= n.exact;
        self.beyond |= n.beyond;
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

/// Where a row's segments are drawn, and which items start in its window.
pub(super) struct View<'a> {
    /// A tick along the axis, clamped to the row.
    pub along: &'a dyn Fn(i64) -> f64,
    /// The ordinals of the items starting in the range read.
    pub ordinals: Range<u64>,
}

/// The segments of a row merged in two passes, normal items and errors, each in along order; segments from
/// `errors_only` on go to the errors' pass alone.
pub(super) fn passes(leaves: &[Segment], errors_only: usize, view: &View<'_>, masks: FlagMasks) -> (Vec<Merged>, Vec<Merged>) {
    let mut normal: Vec<Merged> = Vec::new();
    let mut errors: Vec<Merged> = Vec::new();
    let push = |pass: &mut Vec<Merged>, m: Merged| {
        if !pass.last_mut().is_some_and(|l| l.absorb(&m)) {
            pass.push(m);
        }
    };
    for (at, s) in leaves.iter().enumerate() {
        if error(s, masks) {
            push(&mut errors, Merged::of(s, at, view, true));
        }
        if at < errors_only && self::normal(s, masks) {
            push(&mut normal, Merged::of(s, at, view, false));
        }
    }
    (normal, errors)
}

/// The groups of `pass` the read's ends cut, `ends` along: one drawn within [MERGE_GAP_PX] of an end, where an item
/// past it could merge in, unless it holds the track's first or last item (`items`). A row reads
/// [READ_MARGIN_PX](super::READ_MARGIN_PX) past its edges, so only a group longer than that is cut. Each counts the
/// whole aligned block of ordinals its cut end lies in, marked beyond the window, so a pan moving items across the
/// end leaves its count until the cut end crosses into the next block. A block is the power of two at or above the
/// group's count, clipped to the track; a group already counted whole (a store block zoomed out) stays.
pub(super) fn whole_at_edges(pass: &mut [Merged], ends: (f64, f64), items: &Range<u64>) {
    let last = pass.len().saturating_sub(1);
    for i in std::iter::once(0).chain((last > 0).then_some(last)) {
        let Some(m) = pass.get_mut(i) else { continue };
        if m.single.is_some() || m.beyond {
            continue;
        }
        let drawn = m.a1.max(m.a0 + GROUP_MIN_PX);
        let left = i == 0 && m.a0 < ends.0 + MERGE_GAP_PX && m.first > items.start;
        let right = i == last && drawn > ends.1 - MERGE_GAP_PX && m.past < items.end;
        if !(left || right) {
            continue;
        }
        let s = (m.past - m.first).max(1).next_power_of_two();
        if left {
            m.first = (m.first / s * s).max(items.start);
        }
        if right {
            m.past = m.past.div_ceil(s).saturating_mul(s).min(items.end);
        }
        m.count = m.past - m.first;
        m.beyond = true;
    }
}

/// `pass` held to a row `len` long: what the read past its edges merged and lies wholly outside the row and the
/// `window` ordinals (the items starting in its ticks, rounded outward) goes; a group reaching past an edge is drawn
/// to it, its count holding items outside the window, marked beyond it. An item alone reaching in is drawn from the
/// edge, as ever.
pub(super) fn clip(pass: &mut Vec<Merged>, len: f64, window: &Range<u64>) {
    pass.retain(|m| (m.a1 >= 0.0 && m.a0 <= len) || (m.first < window.end && m.past > window.start));
    for m in pass.iter_mut() {
        if m.single.is_none() && (m.first < window.start || m.past > window.end) {
            m.beyond = true;
        }
        m.a0 = m.a0.clamp(0.0, len);
        m.a1 = m.a1.clamp(m.a0, len);
    }
}

/// The glyph of `m`.
pub(super) fn mark(m: &Merged, category: Option<u8>, input: &EventRowInput<'_>) -> Mark {
    // a normal glyph holding an error is drawn with the error's own mark on top of it
    let severity = if m.error {
        Severity::Error
    } else {
        input.flags.masks().severity(m.flags & !input.flags.masks().error)
    };
    let (along0, along1, glyph) = if m.single.is_some() {
        if m.a1 - m.a0 < INSTANT_BELOW_PX {
            let half_px = if m.error { INSTANT_ERROR_HALF_PX } else { INSTANT_HALF_PX };
            let mid = (m.a0 + m.a1) / 2.0;
            (mid - half_px, mid + half_px, Glyph::Instant { half_px })
        } else {
            (m.a0, m.a1, Glyph::Span)
        }
    } else {
        let w = (m.a1 - m.a0).max(GROUP_MIN_PX);
        let shape = if w < HISTOGRAM_MIN_PX {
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
            bins: Vec::new(),
            exact: m.exact,
            beyond: m.beyond,
        };
        (m.a0, m.a0 + w, Glyph::Group(g))
    };
    Mark {
        along0,
        along1,
        start: Tick(m.start),
        end: Tick(m.end),
        ordinals: m.first..m.past,
        count: m.count,
        flags: m.flags,
        flags_known: m.flags_known,
        unread: m.unread,
        severity,
        category: if m.single.is_some() { category } else { None },
        glyph,
    }
}

#[cfg(test)]
mod tests {
    use eventfull_store::Segment;

    use super::{View, passes};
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
            Segment::Entries { first: 10, past: 20, count: 10, start: 10, end: 19, unread: 1 },
            Segment::Single { ordinal: 20, start: 100, end: 100, flags: 0 },
        ];
        #[expect(clippy::cast_precision_loss, reason = "small test ticks")]
        let along = |t: i64| t as f64;
        let view = View { along: &along, ordinals: 0..21 };
        let (normal, errors) = passes(&leaves, leaves.len(), &view, MASKS);
        assert_eq!(normal.len(), 2, "{normal:?}");
        let joined = normal.first().expect("the merged groups");
        assert_eq!(joined.leaves, 0..2, "{joined:?}");
        assert!(!joined.flags_known, "{joined:?}");
        assert!(normal.get(1).is_some_and(|m| m.flags_known), "{normal:?}");
        assert_eq!(errors.len(), 1, "the group's error alone: {errors:?}");
        assert!(errors.iter().all(|m| m.leaves == (0..1)), "{errors:?}");
    }

    /// A group holding items that start outside the window is marked beyond it; an item alone reaching in is not.
    #[test]
    fn a_group_past_the_window_is_marked() {
        let leaves = [
            Segment::Single { ordinal: 3, start: 0, end: 50, flags: 0 },
            Segment::Group {
                first: 4,
                past: 30,
                count: 26,
                start: 40,
                end: 60,
                flags: 0,
                unread: 0,
            },
            Segment::Group {
                first: 100,
                past: 140,
                count: 40,
                start: 200,
                end: 400,
                flags: 0,
                unread: 0,
            },
        ];
        #[expect(clippy::cast_precision_loss, reason = "small test ticks")]
        let along = |t: i64| t as f64;
        let view = View { along: &along, ordinals: 10..120 };
        let (normal, _) = passes(&leaves, leaves.len(), &view, MASKS);
        let beyond: Vec<bool> = normal.iter().map(|m| m.beyond).collect();
        assert_eq!(beyond, [true, true], "{normal:?}");
        let inside = View { along: &along, ordinals: 3..140 };
        let (normal, _) = passes(&leaves, leaves.len(), &inside, MASKS);
        assert!(normal.iter().all(|m| !m.beyond), "{normal:?}");
    }
}
