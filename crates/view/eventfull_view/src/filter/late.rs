//! A filter over the items of a lane that came late (TL-388): they lie among the run's own in order of time, and the
//! result of the backfill run that holds them names them.
//!
//! [LateVerdicts] keeps what the filter says of each by its rank among the late items, so a range of them costs a few
//! steps whatever its length. It is filled a bounded number a call; the items not reached yet are not judged.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::Late;
use eventfull_time::Tick;

use super::{ItemMatches, LaneFilter, LaneParts, Matches, Tally, Verdict};

/// The late items [LateVerdicts::advance] looks at in a frame: about two milliseconds.
pub const LATE_ITEMS_A_FRAME: usize = 1 << 16;

/// Late items a lane shows among those of a run.
#[derive(Clone)]
pub struct LatePart {
    pub(super) late: Arc<Late>,
    /// Their ranks among the run's late items
    pub(super) ranks: Range<u64>,
    /// The layer they are read from
    pub(super) layer: usize,
    /// The places of the part's items in that layer's reads, own and late
    pub(super) places: Range<u64>,
}

impl LatePart {
    pub(crate) fn new(late: &Arc<Late>, ranks: Range<u64>, (layer, places): (usize, Range<u64>)) -> Self {
        Self { late: Arc::clone(late), ranks, layer, places }
    }

    fn key(&self) -> (u64, &Range<u64>, usize, &Range<u64>) {
        (self.late.version(), &self.ranks, self.layer, &self.places)
    }

    /// The late items.
    pub fn len(&self) -> u64 {
        self.ranks.end - self.ranks.start
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.ranks.is_empty()
    }
}

impl core::fmt::Debug for LatePart {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LatePart")
            .field("ranks", &self.ranks)
            .field("places", &self.places)
            .finish_non_exhaustive()
    }
}

impl PartialEq for LatePart {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for LatePart {}

/// Ranks of a [Block].
const BLOCK: u64 = 512;
const WORDS: usize = 8;

/// What a filter says of [BLOCK] late items, a bit each.
#[derive(Debug, Clone, Copy, Default)]
struct Block {
    matches: [u64; WORDS],
    judged: [u64; WORDS],
    unread: [u64; WORDS],
    /// Of the items before it
    before: Tally,
}

impl Block {
    /// Of its first `n` items and those before it.
    fn through(&self, n: u64) -> Tally {
        let ones = |words: &[u64; WORDS]| -> u64 {
            let of = |(w, bits): (u64, &u64)| {
                let held = n.saturating_sub(w * 64).min(64);
                let mask = if held == 64 { u64::MAX } else { (1 << held) - 1 };
                u64::from((bits & mask).count_ones())
            };
            (0u64..).zip(words).map(of).sum()
        };
        let mut all = self.before;
        all.add(Tally {
            matches: ones(&self.matches),
            judged: ones(&self.judged),
            unread: ones(&self.unread),
        });
        all
    }
}

/// The late items of one run, by rank.
#[derive(Debug, Clone, Default)]
struct OfRun {
    /// The state of the late items their ranks are of ([Late::version])
    version: u64,
    blocks: Vec<Block>,
    /// The ranks looked at, the first ones
    done: u64,
}

impl OfRun {
    /// Of the ranks before `r`.
    fn before(&self, r: u64) -> Tally {
        let r = r.min(self.done);
        let at = usize::try_from(r / BLOCK).unwrap_or(usize::MAX);
        match (self.blocks.get(at), self.blocks.last()) {
            (Some(b), _) => b.through(r % BLOCK),
            (None, Some(last)) => last.through(BLOCK),
            (None, None) => Tally::default(),
        }
    }

    fn count(&self, ranks: &Range<u64>) -> Tally {
        let (a, b) = (self.before(ranks.start), self.before(ranks.end));
        Tally {
            matches: b.matches - a.matches,
            judged: b.judged - a.judged,
            unread: b.unread - a.unread,
        }
    }

    /// The rank of match `n`, counted from 0.
    fn nth_match(&self, n: u64) -> Option<u64> {
        let at = self.blocks.partition_point(|b| b.before.matches <= n).checked_sub(1)?;
        let block = self.blocks.get(at)?;
        let mut left = n - block.before.matches;
        for (w, &bits) in (0u64..).zip(&block.matches) {
            let ones = u64::from(bits.count_ones());
            if left < ones {
                let mut bits = bits;
                for _ in 0..left {
                    bits &= bits - 1;
                }
                return Some(at as u64 * BLOCK + w * 64 + u64::from(bits.trailing_zeros()));
            }
            left -= ones;
        }
        None
    }

    /// Forgets the ranks from `r` on.
    fn cut(&mut self, r: u64) {
        let blocks = self.done.min(r) / BLOCK;
        self.blocks.truncate(usize::try_from(blocks).unwrap_or(usize::MAX));
        self.done = self.done.min(blocks * BLOCK);
    }

    /// Looks at up to `max` more of `late`; how many.
    fn read_on(&mut self, late: &Late, filter: &LaneFilter, max: usize) -> usize {
        let to = late.len().min(self.done.saturating_add(max as u64));
        if self.done >= to {
            return 0;
        }
        let runs: Vec<(RunId, Option<&ItemMatches>)> = late.runs().map(|r| (r, named_by(late, r, filter))).collect();
        let mut last = 0;
        let from = self.done;
        for (rank, (run, ordinal)) in (from..to).zip(late.names(from..to)) {
            if runs.get(last).is_none_or(|(r, _)| *r != run) {
                last = runs.iter().position(|(r, _)| *r == run).unwrap_or(runs.len());
            }
            let tally = runs
                .get(last)
                .and_then(|(_, m)| *m)
                .map_or_else(Tally::default, |m| m.count(&(ordinal..ordinal + 1)));
            if rank % BLOCK == 0 {
                let before = self.blocks.last().map_or_else(Tally::default, |b| b.through(BLOCK));
                self.blocks.push(Block { before, ..Block::default() });
            }
            let Some(block) = self.blocks.last_mut() else { continue };
            let (word, bit) = ((rank % BLOCK / 64) as usize, rank % 64);
            for (words, n) in [
                (&mut block.matches, tally.matches),
                (&mut block.judged, tally.judged),
                (&mut block.unread, tally.unread),
            ] {
                if let Some(w) = words.get_mut(word) {
                    *w |= n.min(1) << bit;
                }
            }
        }
        self.done = to;
        usize::try_from(to - from).unwrap_or(max)
    }
}

/// The result of backfill run `run` as it names the run's items now: without its open ones where they were numbered anew.
fn named_by<'f>(late: &Late, run: RunId, filter: &'f LaneFilter) -> Option<&'f ItemMatches> {
    let Matches::Items(m) = filter.run(run)? else { return None };
    match m.is_numbered_as(|o| late.start_of(run, o).ok().flatten().map(Tick)) {
        Some(false) => m.settled(),
        _ => Some(m),
    }
}

/// What a lane's filter says of its late items, kept from frame to frame and read on ([Self::advance]).
#[derive(Debug, Clone, Default)]
pub struct LateVerdicts {
    filter: LaneFilter,
    /// By the run the late items are of
    runs: Vec<(RunId, OfRun)>,
}

impl LateVerdicts {
    /// Looks at up to `items_max` more late items of `parts` by `filter`; false while some are left, which are not judged
    /// until then. What an item came to is kept while the filter is the same and no late item came before it.
    pub fn advance(&mut self, parts: &LaneParts, filter: &LaneFilter, items_max: usize) -> bool {
        let LaneParts::Items(parts) = parts else {
            self.runs.clear();
            return true;
        };
        let has = |run: RunId| parts.iter().any(|p| p.run == run && p.late.is_some());
        if self.filter != *filter {
            self.runs.clear();
            self.filter = filter.clone();
        }
        self.runs.retain(|(r, _)| has(*r));
        let (mut left, mut is_done) = (items_max, true);
        for (run, late) in parts.iter().filter_map(|p| Some((p.run, &p.late.as_ref()?.late))) {
            let at = self.runs.iter().position(|(r, _)| *r == run).unwrap_or_else(|| {
                let new = OfRun { version: late.version(), ..OfRun::default() };
                self.runs.push((run, new));
                self.runs.len() - 1
            });
            let Some((_, of)) = self.runs.get_mut(at) else { continue };
            if let Some(from) = late.changed_since(of.version) {
                of.cut(late.rank_from(from));
            }
            of.version = late.version();
            left -= of.read_on(late, filter, left);
            is_done &= of.done >= late.len();
        }
        is_done
    }

    fn of(&self, run: RunId, late: &LatePart) -> Option<&OfRun> {
        let (_, of) = self.runs.iter().find(|(r, _)| *r == run)?;
        (of.version == late.late.version()).then_some(of)
    }

    /// Of the late items `ranks` of `part`, a part of run `run`.
    pub(super) fn count(&self, run: RunId, part: &LatePart, ranks: &Range<u64>) -> Tally {
        self.of(run, part).map_or_else(Tally::default, |of| of.count(ranks))
    }

    pub(super) fn verdict(&self, run: RunId, part: &LatePart, ranks: &Range<u64>) -> Verdict {
        let tally = self.count(run, part, ranks);
        if tally.matches > 0 {
            Verdict::Match
        } else if tally.judged == ranks.end - ranks.start {
            Verdict::NoMatch
        } else {
            Verdict::NotJudged
        }
    }

    /// The first of the late items `ranks` that matches.
    pub(super) fn first_match(&self, run: RunId, part: &LatePart, ranks: &Range<u64>) -> Option<u64> {
        let of = self.of(run, part)?;
        of.nth_match(of.before(ranks.start).matches).filter(|r| *r < ranks.end)
    }

    /// The last of the late items `ranks` that matches.
    pub(super) fn last_match(&self, run: RunId, part: &LatePart, ranks: &Range<u64>) -> Option<u64> {
        let of = self.of(run, part)?;
        of.nth_match(of.before(ranks.end).matches.checked_sub(1)?).filter(|r| *r >= ranks.start)
    }
}
