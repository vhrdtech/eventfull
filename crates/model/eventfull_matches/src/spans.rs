//! A result that names stretches of time: where a run's track was judged and where in it a filter matches.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use eventfull_time::{Tick, TickSpan};

use crate::{JudgeError, Verdict};

/// The most stretches a result holds, of the judged and of the matching each: a piece past it is refused.
pub const SPANS_MAX: usize = 1 << 20;
/// The stretches of a leaf as it is cut anew: up to twice as many before it is cut, and one under half of it takes in
/// the leaf before it.
const LEAF: usize = 256;

/// Some stretches of a [SpanSet], and their ticks in sum.
#[derive(Debug)]
struct Leaf {
    ticks: u64,
    spans: Box<[(i64, i64)]>,
}

impl Leaf {
    fn of(spans: &[(i64, i64)]) -> Arc<Self> {
        Arc::new(Self {
            ticks: spans.iter().map(|s| s.1.abs_diff(s.0)).sum(),
            spans: spans.into(),
        })
    }
}

impl core::ops::Deref for Leaf {
    type Target = [(i64, i64)];
    fn deref(&self) -> &Self::Target {
        &self.spans
    }
}

/// Stretches of ticks, apart and in order: none touches the next. In leaves that snapshots share.
#[derive(Debug, Clone, Default)]
struct SpanSet {
    leaves: Vec<Arc<Leaf>>,
    len: usize,
}

impl SpanSet {
    /// The first stretch that ends after `t`, and where it lies.
    fn ending_after(&self, t: i64) -> Option<(i64, i64)> {
        let at = self.leaves.partition_point(|l| l.last().is_none_or(|s| s.1 <= t));
        let leaf = self.leaves.get(at)?;
        leaf.get(leaf.partition_point(|s| s.1 <= t)).copied()
    }

    /// The last stretch that starts before `t`.
    fn starting_before(&self, t: i64) -> Option<(i64, i64)> {
        let at = self.leaves.partition_point(|l| l.first().is_some_and(|s| s.0 < t)).checked_sub(1)?;
        let leaf = self.leaves.get(at)?;
        leaf.partition_point(|s| s.0 < t).checked_sub(1).and_then(|i| leaf.get(i)).copied()
    }

    /// How many it would hold with `new`, apart and in order, in place of what it has in `lo..hi`, and the leaves that
    /// changes with their new stretches.
    fn edited(&self, (lo, hi): (i64, i64), new: impl IntoIterator<Item = (i64, i64)>) -> Edit {
        // the leaves with a stretch that meets or touches the span: what is put in joins it
        let from = self.leaves.partition_point(|l| l.last().is_none_or(|s| s.1 < lo));
        let to = self.leaves.partition_point(|l| l.first().is_some_and(|s| s.0 <= hi)).max(from);
        let old = || self.leaves.get(from..to).unwrap_or_default().iter().flat_map(|l| l.iter().copied());
        let mut spans: Vec<(i64, i64)> = Vec::new();
        let mut add = |(a, b): (i64, i64)| {
            if a >= b {
                return;
            }
            match spans.last_mut() {
                Some(l) if a <= l.1 => l.1 = l.1.max(b),
                _ => spans.push((a, b)),
            }
        };
        old().take_while(|s| s.0 < lo).for_each(|(a, b)| add((a, b.min(lo))));
        new.into_iter().for_each(&mut add);
        old().filter(|s| s.1 > hi).for_each(|(a, b)| add((a.max(hi), b)));
        let mut was = old().count();
        let mut from = from;
        // a small leaf goes into the one before it, so pieces in any order never leave a leaf each
        if spans.len() < LEAF / 2
            && let Some(before) = from.checked_sub(1).and_then(|i| self.leaves.get(i))
        {
            spans.splice(0..0, before.iter().copied());
            (from, was) = (from - 1, was + before.len());
        }
        Edit { leaves: from..to, len: self.len - was + spans.len(), spans }
    }

    /// How many meet `lo..hi`, and the ticks they hold of it.
    fn within(&self, (lo, hi): (i64, i64)) -> (u64, u64) {
        let first = self.leaves.partition_point(|l| l.last().is_none_or(|s| s.1 <= lo));
        let mut all = (0, 0);
        for l in self.leaves.get(first..).unwrap_or_default() {
            let (Some(a), Some(b)) = (l.first(), l.last()) else { continue };
            if a.0 >= hi {
                break;
            }
            if a.0 >= lo && b.1 <= hi {
                all = (all.0 + l.len() as u64, all.1 + l.ticks);
                continue;
            }
            for s in l.iter().skip_while(|s| s.1 <= lo).take_while(|s| s.0 < hi) {
                all = (all.0 + 1, all.1 + s.1.min(hi).abs_diff(s.0.max(lo)));
            }
        }
        all
    }

    fn apply(&mut self, e: &Edit) {
        let each = if e.spans.len() <= 2 * LEAF {
            2 * LEAF
        } else {
            e.spans.len().div_ceil(e.spans.len() / LEAF)
        };
        self.leaves.splice(e.leaves.clone(), e.spans.chunks(each).map(Leaf::of));
        self.len = e.len;
    }
}

/// Leaves of a [SpanSet] and the stretches that take their place.
struct Edit {
    leaves: core::ops::Range<usize>,
    len: usize,
    spans: Vec<(i64, i64)>,
}

#[derive(Debug, Clone, Default)]
struct Sets {
    judged: SpanSet,
    matches: SpanSet,
}

/// Where in time a run's track matches, as a filter judged it so far, in ticks of the run's own clock of the track: for
/// sampled series, heat maps and media.
///
/// It never changes: a clone shares it, and a newer one comes from the [builder](SpanMatchesBuilder::snapshot). Two are
/// equal when they are the same snapshot.
#[derive(Debug, Clone, Default)]
pub struct SpanMatches {
    sets: Arc<Sets>,
}

impl PartialEq for SpanMatches {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.sets, &other.sets)
    }
}

impl SpanMatches {
    /// Whether any tick of `span` matches; else whether some are not judged yet; else none matches. An instant asks for
    /// its own tick.
    pub fn verdict(&self, span: TickSpan) -> Verdict {
        let (a, b) = ticks(span);
        if self.sets.matches.ending_after(a).is_some_and(|s| s.0 < b) {
            Verdict::Match
        } else if self.judged_whole((a, b)) {
            Verdict::NoMatch
        } else {
            Verdict::NotJudged
        }
    }

    fn judged_whole(&self, (a, b): (i64, i64)) -> bool {
        self.sets.judged.ending_after(a).is_some_and(|s| s.0 <= a && s.1 >= b)
    }

    /// The first matching stretch that ends after `t`, whole: one judged in adjoining pieces is one.
    pub fn match_from(&self, t: Tick) -> Option<TickSpan> {
        self.sets.matches.ending_after(t.0).and_then(span_of)
    }

    /// The last matching stretch that starts before `t`, whole.
    pub fn match_before(&self, t: Tick) -> Option<TickSpan> {
        self.sets.matches.starting_before(t.0).and_then(span_of)
    }

    /// The first stretch not judged that ends after `t`, within `span`.
    pub fn not_judged_from(&self, t: Tick, span: TickSpan) -> Option<TickSpan> {
        let (lo, hi) = (t.0.max(span.start().0), span.end().0);
        let start = match self.sets.judged.ending_after(lo) {
            Some((a, b)) if a <= lo => b,
            _ => lo,
        };
        let end = self.sets.judged.ending_after(start).map_or(hi, |s| s.0.min(hi));
        (start < end).then_some((start, end)).and_then(span_of)
    }

    /// The matching stretches that meet `span`, and the ticks of it that are judged.
    ///
    /// The cost goes by the leaves of 256 stretches or more in `span`: for a count kept, not for each frame.
    pub fn count(&self, span: TickSpan) -> (u64, u64) {
        let range = (span.start().0, span.end().0);
        (self.sets.matches.within(range).0, self.sets.judged.within(range).1)
    }

    /// The matching stretches it holds.
    pub fn stretches(&self) -> usize {
        self.sets.matches.len
    }
}

/// `span` as ticks from and to, an instant its own tick.
fn ticks(span: TickSpan) -> (i64, i64) {
    let (a, b) = (span.start().0, span.end().0);
    (a, b.max(a.saturating_add(1)))
}

fn span_of((a, b): (i64, i64)) -> Option<TickSpan> {
    TickSpan::new(Tick(a), Tick(b))
}

/// Builds a [SpanMatches] piece by piece, on a worker's thread.
#[derive(Debug, Default)]
pub struct SpanMatchesBuilder {
    sets: Sets,
    /// The last snapshot, handed out again while nothing was judged after it.
    last: Option<SpanMatches>,
}

impl SpanMatchesBuilder {
    /// A result with nothing judged.
    pub fn new() -> Self {
        Self::default()
    }

    /// The ticks of `judged` are judged: those of `matches`, in any order, match, the rest do not. Pieces come in any
    /// order; one judged again replaces what was said of its ticks. An instant is its own tick. Stretches that touch
    /// are one, also over the line between two pieces.
    ///
    /// # Errors
    ///
    /// A match reaching out of `judged`, or a result past [SPANS_MAX]; nothing of the piece is taken in.
    pub fn judge(&mut self, judged: TickSpan, matches: impl IntoIterator<Item = TickSpan>) -> Result<(), JudgeError> {
        let whole = ticks(judged);
        let mut found = Vec::new();
        for m in matches {
            let (a, b) = ticks(m);
            if a < whole.0 || b > whole.1 {
                return Err(JudgeError::Outside);
            }
            if found.len() == SPANS_MAX {
                return Err(JudgeError::TooManySpans);
            }
            found.push((a, b));
        }
        if !found.is_sorted() {
            found.sort_unstable();
        }
        let judged = self.sets.judged.edited(whole, [whole]);
        let matches = self.sets.matches.edited(whole, found);
        if judged.len > SPANS_MAX || matches.len > SPANS_MAX {
            return Err(JudgeError::TooManySpans);
        }
        self.last = None;
        self.sets.judged.apply(&judged);
        self.sets.matches.apply(&matches);
        Ok(())
    }

    /// The result so far, for the thread that draws: it shares every stretch and copies their leaves' list, a few
    /// thousand pointers at [SPANS_MAX].
    pub fn snapshot(&mut self) -> SpanMatches {
        self.last.get_or_insert_with(|| SpanMatches { sets: Arc::new(self.sets.clone()) }).clone()
    }
}
