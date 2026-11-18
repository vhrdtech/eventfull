//! The row's reads: segments of the window with errors drawn apart, and histograms, all within one budget.

use std::ops::Range;

use eventfull_store::{EventReads, Segment, StoreError};
use eventfull_time::{Tick, TickSpan};

use super::{BIN_PX, FlagMasks, Glyph, GroupShape, LEVEL_MIN, Mark, REFINE_FACTOR};

/// Reads segments of one track, counting each against the row's budget.
pub(super) struct Reader<'r, 'a> {
    reads: &'r EventReads<'a>,
    masks: FlagMasks,
    budget: usize,
    read: usize,
}

impl<'r, 'a> Reader<'r, 'a> {
    pub(super) fn new(reads: &'r EventReads<'a>, masks: FlagMasks, budget: usize) -> Reader<'r, 'a> {
        Reader { reads, masks, budget, read: 0 }
    }

    /// Segments read so far.
    pub(super) fn read(&self) -> usize {
        self.read
    }

    /// One more segment within the budget.
    fn take(&mut self) -> bool {
        if self.read >= self.budget {
            return false;
        }
        self.read += 1;
        true
    }

    fn holds_errors(&self, s: &Segment) -> bool {
        matches!(s, Segment::Group { .. }) && s.flags().unwrap_or(0) & self.masks.error != 0
    }

    /// The segments of `range` at `window` with each group holding an error read again until its errors stand
    /// alone, in order; and the start tick of the first segment the budget left out.
    pub(super) fn row(&mut self, range: TickSpan, window: u64) -> Result<(Vec<Segment>, Option<i64>), StoreError> {
        let mut out = Vec::new();
        let mut stopped = None;
        for s in self.reads.segments(range, window)? {
            let s = s?;
            if !self.take() {
                stopped = Some(s.start());
                break;
            }
            out.push(s);
        }
        if !out.iter().any(|s| self.holds_errors(s)) {
            return Ok((out, stopped));
        }
        let mut resolved = Vec::with_capacity(out.len());
        for s in out {
            let at = resolved.len();
            if !self.holds_errors(&s) || !self.resolve(s, s.ordinals(), window / REFINE_FACTOR, &mut resolved)? {
                resolved.truncate(at);
                resolved.push(s);
            }
        }
        Ok((resolved, stopped))
    }

    /// The items of `seg` with ordinals in `keep`, read at `window`, and again finer where a group holds errors or
    /// reaches out of `keep` (same-tick items cut at a chunk's edge), into `out` in order; false when the budget
    /// runs out first.
    fn resolve(&mut self, seg: Segment, keep: Range<u64>, window: u64, out: &mut Vec<Segment>) -> Result<bool, StoreError> {
        let Some(range) = past_end(seg.start(), seg.end()) else {
            return Ok(false);
        };
        let mut subs = Vec::new();
        for s in self.reads.segments(range, window)? {
            let s = s?;
            let o = s.ordinals();
            if o.end <= keep.start || o.start >= keep.end {
                continue;
            }
            if !self.take() {
                return Ok(false);
            }
            subs.push(s);
        }
        for s in subs {
            let o = s.ordinals();
            let inside = o.start >= keep.start && o.end <= keep.end;
            if matches!(s, Segment::Single { .. }) || (inside && !self.holds_errors(&s)) {
                out.push(s);
                continue;
            }
            let keep = o.start.max(keep.start)..o.end.min(keep.end);
            if window == 0 || !self.resolve(s, keep, window / REFINE_FACTOR, out)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Items per [BIN_PX] from `along0` of the normal items with ordinals in `ords` between `start` and `end`, read
    /// at `window`; `None` when the budget runs out first.
    fn bins(&mut self, mark: (&Mark, usize), window: u64, along: &dyn Fn(i64) -> f64) -> Result<Option<Vec<u32>>, StoreError> {
        let (m, n) = mark;
        let Some(range) = past_end(m.start.0, m.end.0) else {
            return Ok(None);
        };
        let mut bins = vec![0u32; n];
        for s in self.reads.segments(range, window)? {
            let s = s?;
            if !m.ordinals.contains(&s.ordinals().start) {
                continue;
            }
            if !self.take() {
                return Ok(None);
            }
            if matches!(s, Segment::Single { .. }) && s.flags().unwrap_or(0) & self.masks.error != 0 {
                continue;
            }
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a bin index, held to the bins")]
            let k = (((along(s.start()) - m.along0) / BIN_PX).max(0.0) as usize).min(n.saturating_sub(1));
            if let Some(b) = bins.get_mut(k) {
                *b = b.saturating_add(u32::try_from(s.count()).unwrap_or(u32::MAX));
            }
        }
        Ok(Some(bins))
    }
}

/// Fills the bars of each histogram group of `marks`, read at `window`, scaled to the row's fullest bin; a group
/// the budget leaves without bars is drawn as a block.
pub(super) fn histograms(r: &mut Reader<'_, '_>, marks: &mut [Mark], along: &dyn Fn(i64) -> f64, window: u64) -> Result<(), StoreError> {
    let mut counts: Vec<(usize, Vec<u32>)> = Vec::new();
    for (i, m) in marks.iter_mut().enumerate() {
        let Glyph::Group(g) = &m.glyph else { continue };
        if g.shape != GroupShape::Histogram {
            continue;
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "bins over a drawn width")]
        let n = ((m.along1 - m.along0) / BIN_PX).ceil().max(1.0) as usize;
        match r.bins((m, n), window, along)? {
            Some(b) => counts.push((i, b)),
            None => {
                if let Glyph::Group(g) = &mut m.glyph {
                    g.shape = GroupShape::Block;
                }
            }
        }
    }
    let full = counts.iter().flat_map(|(_, b)| b.iter().copied()).max().unwrap_or(1).max(1);
    let scale = f64::from(full).ln_1p();
    for (i, b) in counts {
        if let Some(Glyph::Group(g)) = marks.get_mut(i).map(|m| &mut m.glyph) {
            g.bins = b
                .iter()
                .map(|&c| {
                    if c == 0 {
                        0.0
                    } else {
                        (f64::from(c).ln_1p() / scale).clamp(LEVEL_MIN, 1.0)
                    }
                })
                .collect();
        }
    }
    Ok(())
}

/// The ticks from `start` to `end` with `end` in: a group's items start no later than its latest end.
fn past_end(start: i64, end: i64) -> Option<TickSpan> {
    TickSpan::new(Tick(start), Tick(end.checked_add(1)?))
}
