//! How far a bank of digital signals has come on the receiving side.

use eventfull_feed_api::{Gap, Mark};
use eventfull_time::Tick;
use ww_tape::{ItemNum, TrackNum};

use crate::batch::News;
use crate::error::Wrong;
use crate::levels::{LevelsBatch, LevelsEnd};

/// Puts what comes of a bank of digital signals in order, for whoever reads its blocks or its sealed chunks.
///
/// What happens at the very end of a block is held back, as the next one may hold more of that tick. It comes with the next block
/// or mark. Where a gap or the end of the track comes there instead, it comes before that, in a batch of one tick.
#[derive(Debug, Default)]
pub struct BankPlace {
    /// Every change before it came; None before anything did
    known_to: Option<i64>,
    /// Everything before it was given: a tick after `known_to` where what lay at that one was given before a gap
    given_to: Option<i64>,
    /// Its levels hold up to there: no gap came since the last block
    holds: bool,
    /// A gap was given since the last block
    gap_given: bool,
    /// What happened at `known_to` itself, not given yet, or the levels there alone where nobody was told them
    end: Option<LevelsEnd>,
}

impl BankPlace {
    /// Up to where it is known; None before anything came.
    pub fn known_to(&self) -> Option<Tick> {
        self.known_to.map(Tick)
    }

    /// How many changes came that were not given yet.
    pub fn held(&self) -> u64 {
        self.end.as_ref().map_or(0, |end| wide(end.len()))
    }

    /// Lets go of what was held back: it comes again from [Self::known_to] on. How many changes that is.
    pub(crate) fn resume(&mut self) -> u64 {
        let held = self.held();
        // the block that brings them again says the levels; without a change nothing may come but a mark
        self.end = self.end.take().filter(LevelsEnd::is_empty);
        held
    }

    /// Takes `batch`, what comes next of the bank; the batch to give, if any.
    ///
    /// # Errors
    ///
    /// It goes back in time, or leaves a hole that no gap told of.
    pub fn levels(&mut self, mut batch: LevelsBatch) -> Result<Option<LevelsBatch>, Wrong> {
        if let Some(known_to) = self.known_to {
            if batch.from.0 < known_to {
                return Err(Wrong::Order);
            }
            if self.holds && batch.from.0 > known_to {
                return Err(Wrong::Mismatch("the time up to which its bank is known"));
            }
        }
        if let Some(end) = self.end.take() {
            batch.first_item = before(batch.first_item, &end);
            batch.put_front(end);
        }
        if let Some(given_to) = self.given_to.filter(|given_to| batch.from.0 < *given_to) {
            // the tick before was given when a gap came there
            batch = batch.after(Tick(given_to));
        }
        let to = batch.to;
        self.known_to = Some(to.0);
        self.holds = true;
        self.gap_given = false;
        if batch.from > to {
            // all of it was given: only the levels are left to tell
            self.end = Some(LevelsEnd::levels_of(&batch));
            return Ok(None);
        }
        let end = batch.take_end();
        if batch.from == to {
            self.end = end.or_else(|| Some(LevelsEnd::levels_of(&batch)));
            return Ok(None);
        }
        self.end = end;
        self.given_to = Some(to.0);
        Ok(Some(batch))
    }

    /// Takes `mark`: the levels hold up to there, and nothing more comes before it. `next_item` is the number of the next change
    /// that comes. What it says, if that is anything new.
    pub fn mark(&mut self, mark: Mark, next_item: ItemNum) -> Option<News> {
        let until = mark.until.0;
        let Some(known_to) = self.known_to else {
            self.known_to = Some(until);
            self.given_to = Some(until);
            return Some(News::Mark(mark));
        };
        if until <= known_to {
            return None;
        }
        self.known_to = Some(until);
        let from = self.given_to.map_or(known_to, |given_to| given_to.max(known_to));
        if until <= from {
            return None;
        }
        self.given_to = Some(until);
        let Some(end) = self.end.take() else {
            return Some(News::Mark(mark));
        };
        let first_item = before(next_item, &end);
        Some(News::Levels(end.until((mark.track, first_item), Tick(from), mark.until)))
    }

    /// Takes `gap`: what to give before it, and whether it says anything new.
    pub fn gap(&mut self, gap: &Gap) -> (Option<LevelsBatch>, bool) {
        self.holds = false;
        let held = self.end_here(gap.track, gap.first_item);
        (held, !std::mem::replace(&mut self.gap_given, true))
    }

    /// What is left to give where the track ends, or has a gap, before change `next_item`: what happened at the last tick.
    pub fn end_here(&mut self, track: TrackNum, next_item: ItemNum) -> Option<LevelsBatch> {
        let (end, known_to) = self.end.take().zip(self.known_to)?;
        let after = known_to.checked_add(1)?;
        if end.is_empty() {
            return None;
        }
        self.given_to = Some(after);
        let first_item = before(next_item, &end);
        Some(end.until((track, first_item), Tick(known_to), Tick(after)))
    }
}

/// The number of the first change of `end`, where the one after it is `next`.
fn before(next: ItemNum, end: &LevelsEnd) -> ItemNum {
    ItemNum::new(next.get().saturating_sub(wide(end.len())))
}

fn wide(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}
