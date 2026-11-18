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
    /// The indices of the row's segments it took in, first to last; those of the other pass among them are not its.
    pub(super) leaves: Range<usize>,
    /// The ordinal of an item alone.
    pub(super) single: Option<u64>,
    exact: bool,
    error: bool,
}

impl Merged {
    fn narrow(&self) -> bool {
        self.single.is_none() || self.a1 - self.a0 < MERGE_NARROW_PX
    }

    fn of(s: &Segment, at: usize, along: &dyn Fn(i64) -> f64, error: bool) -> Merged {
        let (a0, a1) = (along(s.start()), along(s.end()));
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
            leaves: at..at + 1,
            single,
            // a store group holding an error also holds normal items: its errors are not counted
            exact: !(error && single.is_none()),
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
        self.leaves.end = n.leaves.end;
        self.single = None;
        self.exact &= n.exact;
        true
    }
}

/// Whether `s` belongs to the normal pass: all but an error alone. A group holding an error is in both passes: its
/// items count in the normal glyph and the error's mark is drawn on top of it.
pub(super) fn normal(s: &Segment, masks: FlagMasks) -> bool {
    matches!(s, Segment::Group { .. }) || s.flags().unwrap_or(0) & masks.error == 0
}

/// The segments of a row merged in two passes, normal items and errors, each in along order; segments from
/// `errors_only` on go to the errors' pass alone.
pub(super) fn passes(leaves: &[Segment], errors_only: usize, along: &dyn Fn(i64) -> f64, masks: FlagMasks) -> (Vec<Merged>, Vec<Merged>) {
    let mut normal: Vec<Merged> = Vec::new();
    let mut errors: Vec<Merged> = Vec::new();
    let push = |pass: &mut Vec<Merged>, m: Merged| {
        if !pass.last_mut().is_some_and(|l| l.absorb(&m)) {
            pass.push(m);
        }
    };
    for (at, s) in leaves.iter().enumerate() {
        if s.flags().unwrap_or(0) & masks.error != 0 {
            push(&mut errors, Merged::of(s, at, along, true));
        }
        if at < errors_only && self::normal(s, masks) {
            push(&mut normal, Merged::of(s, at, along, false));
        }
    }
    (normal, errors)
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
                GroupGlyph::Histogram => GroupShape::Histogram,
                GroupGlyph::Block => GroupShape::Block,
                GroupGlyph::Hatched => GroupShape::Hatched,
            }
        };
        let g = GroupMark { shape, level: level(m.count), bins: Vec::new(), exact: m.exact };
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
        severity,
        category: if m.single.is_some() { category } else { None },
        glyph,
    }
}
