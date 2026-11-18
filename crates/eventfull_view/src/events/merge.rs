//! The merge rule: segments into glyphs, one pass for normal items and one for errors.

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
    /// The ordinal of an item alone.
    pub(super) single: Option<u64>,
    exact: bool,
    error: bool,
}

impl Merged {
    fn narrow(&self) -> bool {
        self.single.is_none() || self.a1 - self.a0 < MERGE_NARROW_PX
    }

    fn of(s: &Segment, along: &dyn Fn(i64) -> f64, error: bool) -> Merged {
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
            count: s.count(),
            flags: s.flags().unwrap_or(0),
            single,
            // an error group left whole also holds normal items: its errors are not counted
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
        self.single = None;
        self.exact &= n.exact;
        true
    }
}

/// The segments of a row merged in two passes, normal items and errors, each in along order.
pub(super) fn passes(leaves: &[Segment], along: &dyn Fn(i64) -> f64, masks: FlagMasks) -> (Vec<Merged>, Vec<Merged>) {
    let mut normal: Vec<Merged> = Vec::new();
    let mut errors: Vec<Merged> = Vec::new();
    for s in leaves {
        let error = s.flags().unwrap_or(0) & masks.error != 0;
        let pass = if error { &mut errors } else { &mut normal };
        let m = Merged::of(s, along, error);
        if !pass.last_mut().is_some_and(|l| l.absorb(&m)) {
            pass.push(m);
        }
    }
    (normal, errors)
}

/// The glyph of `m`.
pub(super) fn mark(m: &Merged, category: Option<u8>, input: &EventRowInput<'_>) -> Mark {
    let severity = if m.error { Severity::Error } else { input.masks.severity(m.flags) };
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
