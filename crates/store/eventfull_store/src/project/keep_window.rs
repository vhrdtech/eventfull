//! What a keep rule lets go of a track, piece by piece (CORE-277): the arithmetic of its window and of a batch, without the
//! project's locks or entries.
//!
//! A piece is due when each rule over it lets it go ([Keeping::due]): the items after it fill the window's bytes, or its newest
//! item is older than the window's age, counted back from the track's newest item. So an idle track loses nothing.
//!
//! Due pieces go in batches ([Keeping::batch]): once there are [DROP_BATCH_PIECES] of them, once one more could pass a quarter
//! of the window's bytes, or [DROP_BATCH_TIME] after the first came due. So a track holds at most its window, the piece partly
//! in it, one batch, the piece being written and the open chunk.

use std::collections::{BTreeMap, VecDeque};

use eventfull_core::{DROP_BATCH_PIECES, DROP_BATCH_TIME, FactRef, KeepWindow, RuleSince};
use eventfull_time::{Clock, Tick, TickSpan};
use exact_units::Rounding;

use super::keep_apply::KeptBy;
use super::own_chains::{Items, OwnPiece};

/// Least and most bytes a piece of a track with a rule is cut at, past its definitions: 1/32 of its window between them.
pub(crate) const KEPT_PIECE_BYTES_MIN: u64 = 1 << 20;
pub(crate) const KEPT_PIECE_BYTES_MAX: u64 = 4 << 20;
/// Pieces a window is cut into, within those bytes.
const PIECES_OF_WINDOW: u64 = 32;
/// A batch holds at most this part of a window's bytes, but one piece at least.
const BATCH_OF_WINDOW: u64 = 4;

/// The rules of one track as its writer applies them.
#[derive(Debug, Default)]
pub(crate) struct Keeping {
    clock: Option<Clock>,
    /// As the run's state has them ([KeepState::rules](eventfull_core::KeepState::rules))
    rules: Vec<RuleSince>,
    /// The first piece written under each rule: a number alone does not tell whether one without an item was before it
    from_piece: BTreeMap<FactRef, u64>,
    /// The wall time at which the oldest piece due was seen so
    due_since: Option<Tick>,
    /// A kept stretch holds the oldest piece due: asked again once a stretch or a rule changed
    held_by: Option<FactRef>,
}

/// Pieces to go together: the `count` oldest, by one rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Batch {
    pub count: usize,
    pub rule: FactRef,
    pub window: KeepWindow,
}

/// What a track holds past its rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Past {
    pub bytes: u64,
    pub by: KeptBy,
}

impl Keeping {
    pub(crate) fn new(clock: Option<Clock>) -> Self {
        Self { clock, ..Self::default() }
    }

    /// The track's rules are `rules` from now on, or a stretch kept of it changed; the next piece is `next_piece`. Whether another
    /// rule is in force.
    pub(crate) fn set(&mut self, rules: &[RuleSince], next_piece: u64) -> bool {
        let in_force = |rules: &[RuleSince]| rules.last().map(|r| r.by);
        let changed = in_force(&self.rules) != in_force(rules);
        self.rules = rules.to_vec();
        self.from_piece.retain(|by, _| rules.iter().any(|r| r.by == *by));
        for r in rules.iter().filter(|r| r.next.is_some()) {
            // its writer cut a piece just before it said so
            self.from_piece.entry(r.by).or_insert(next_piece);
        }
        self.held_by = None;
        changed
    }

    /// Kept stretch `by` holds the oldest piece due.
    pub(crate) fn hold(&mut self, by: FactRef) {
        self.held_by = Some(by);
    }

    /// The batch went, or its entry was refused: the next one is timed anew.
    pub(crate) fn batch_done(&mut self) {
        self.due_since = None;
    }

    /// Bytes and ticks a piece is cut at: a part of the window of the rule in force, `piece_bytes` where it has no bytes or
    /// there is no rule.
    pub(crate) fn piece_max(&self, piece_bytes: u64) -> (u64, i64) {
        let Some(rule) = self.rules.last() else {
            return (piece_bytes, i64::MAX);
        };
        let of_window = |b: u64| (b / PIECES_OF_WINDOW).clamp(KEPT_PIECE_BYTES_MIN, KEPT_PIECE_BYTES_MAX);
        let window = rule.rule.window;
        let bytes = window.bytes.map_or(piece_bytes, |b| of_window(b.get()));
        (bytes, self.age_ticks(&window).unwrap_or(i64::MAX))
    }

    /// The age of `window` in the track's ticks, rounded up; None without one, and on a clock that counts no time.
    fn age_ticks(&self, window: &KeepWindow) -> Option<i64> {
        let age = window.age?;
        let seconds = exact_units::Exact::checked_new(i128::from(age.get()), 1_000_000_000)?;
        // an age past the ticks there are lets nothing go
        Some(self.clock.as_ref()?.ticks_in(seconds, Rounding::Ceil)?.0.max(1))
    }

    /// The rules `piece` of `items` is under ([KeepState::rules_over](eventfull_core::KeepState::rules_over)); one without an item
    /// that was written before a rule is not under it, though the rule starts at its number.
    fn over(&self, piece: &OwnPiece, items: Items) -> &[RuleSince] {
        let was_before = |r: &RuleSince, n: u64| {
            n == items.first && items.first == items.end && self.from_piece.get(&r.by).is_some_and(|from| piece.seq < *from)
        };
        let from = self.rules.iter().rposition(|r| r.next.is_some_and(|n| n <= items.first && !was_before(r, n)));
        from.and_then(|i| self.rules.get(i..)).unwrap_or_default()
    }

    /// The rule a piece goes by, given the bytes held after it and the track's newest start: the one that keeps the most of
    /// those over it, so neighbours go by one rule. None where a rule keeps it.
    fn goes(&self, piece: &OwnPiece, after: u64, newest: i64) -> Option<&RuleSince> {
        let items = piece.items?;
        let lets_go = |r: &RuleSince| {
            let window = &r.rule.window;
            let by_bytes = window.bytes.is_some_and(|b| after >= b.get());
            let by_age = self.age_ticks(window).is_some_and(|age| newest.saturating_sub(items.starts.1) > age);
            by_bytes || by_age
        };
        let over = self.over(piece, items);
        if over.is_empty() || !over.iter().all(lets_go) {
            return None;
        }
        let most = |r: &&RuleSince| {
            let w = r.rule.window;
            (w.bytes.map_or(u64::MAX, exact_units::Bytes::get), w.age.map_or(u64::MAX, exact_units::Nanos::get))
        };
        over.iter().max_by_key(most)
    }

    /// The oldest pieces of `pieces`, which hold `bytes` together, that every rule lets go, each with its rule; the piece being
    /// written is never among them.
    fn due<'a>(&'a self, pieces: &'a VecDeque<OwnPiece>, bytes: u64, newest: i64) -> impl Iterator<Item = (&'a OwnPiece, &'a RuleSince)> {
        let mut after = bytes;
        pieces.iter().take_while(|p| p.finished.is_some()).map_while(move |p| {
            after = after.saturating_sub(p.bytes);
            self.goes(p, after, newest).map(|rule| (p, rule))
        })
    }

    /// The pieces to go now, the wall time being `now`; None before a batch is full or old enough, and while a kept stretch
    /// holds the oldest.
    pub(crate) fn batch(&mut self, pieces: &VecDeque<OwnPiece>, (bytes, newest): (u64, Option<i64>), now: Tick) -> Option<Batch> {
        // most tracks have no rule, and a chunk asks here each time
        if self.rules.is_empty() || self.held_by.is_some() {
            return None;
        }
        let newest = newest?;
        let (due, full) = self.oldest_due(pieces, bytes, newest);
        let Some(batch) = due else {
            self.due_since = None;
            return None;
        };
        // a wall clock set back starts the wait again
        let since = self.due_since.filter(|s| *s <= now).unwrap_or(now);
        self.due_since = Some(since);
        let waited = u64::try_from(now.0.saturating_sub(since.0)).unwrap_or(0);
        (full || waited >= DROP_BATCH_TIME.get()).then_some(batch)
    }

    /// The oldest pieces due, as many as one batch takes, and whether that batch is full.
    fn oldest_due(&self, pieces: &VecDeque<OwnPiece>, bytes: u64, newest: i64) -> (Option<Batch>, bool) {
        let (mut count, mut held, mut largest, mut rule) = (0, 0, 0, None::<&RuleSince>);
        let mut full = false;
        for (p, by) in self.due(pieces, bytes, newest) {
            if rule.is_some_and(|r| r.by != by.by) {
                full = true;
                break;
            }
            let max = by.rule.window.bytes.map_or(u64::MAX, |b| b.get() / BATCH_OF_WINDOW);
            if count > 0 && held + p.bytes > max {
                full = true;
                break;
            }
            count += 1;
            held += p.bytes;
            largest = largest.max(p.bytes);
            rule = Some(by);
            // one more could pass the part of the window
            if count >= DROP_BATCH_PIECES || held + largest > max {
                full = true;
                break;
            }
        }
        (rule.map(|r| Batch { count, rule: r.by, window: r.rule.window }), full)
    }

    /// What of `pieces` is past every rule over it and stays, because of what lies before it; None where nothing does.
    pub(crate) fn past(&self, pieces: &VecDeque<OwnPiece>, bytes: u64, newest: Option<i64>) -> Option<Past> {
        let without_rule = || self.starts_without_rule(pieces)?.then_some(KeptBy::NoRule);
        let by = self.held_by.map(KeptBy::Stretch).or_else(without_rule)?;
        let (mut after, newest) = (bytes, newest?);
        let mut past = 0;
        for p in pieces.iter().take_while(|p| p.finished.is_some()) {
            after = after.saturating_sub(p.bytes);
            past += self.goes(p, after, newest).map_or(0, |_| p.bytes);
        }
        (past > 0).then_some(Past { bytes: past, by })
    }

    /// Whether a rule covers items: its writer said from which on.
    pub(crate) fn covers_any(&self) -> bool {
        self.rules.iter().any(|r| r.next.is_some())
    }

    /// Whether no rule covers the oldest items of `pieces`; None for pieces without an item.
    pub(crate) fn starts_without_rule(&self, pieces: &VecDeque<OwnPiece>) -> Option<bool> {
        let (piece, items) = pieces.iter().find_map(|p| Some((p, p.items?)))?;
        Some(self.over(piece, items).is_empty())
    }

    /// How many of `spans`, the oldest first, no stretch of `held` touches; `held` in order and apart.
    pub(crate) fn free(spans: &[TickSpan], held: &[TickSpan]) -> usize {
        let is_free = |s: &TickSpan| {
            let next = held.get(held.partition_point(|h| h.end() <= s.start() && !h.is_instant()));
            next.is_none_or(|h| !h.overlaps(*s))
        };
        spans.iter().take_while(|s| is_free(s)).count()
    }
}
