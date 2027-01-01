//! How far a bank of digital signals has come on the receiving side.

use eventfull_feed_api::{EndOwned, Gap, Mark};
use eventfull_time::Tick;
use ww_tape::{ItemNum, TrackNum};

use crate::batch::News;
use crate::error::Wrong;
use crate::levels::{LevelsBatch, LevelsEnd};

/// Puts what comes of a bank of digital signals in order, for whoever reads its blocks or its sealed chunks.
///
/// What happens at the very end of a block is held back, as the next one may hold more of that tick. It comes with the next block
/// or mark. Where a gap or the end of the track comes there instead, it comes before that, in a batch of one tick.
///
/// What it gives has numbers of its own, without a hole: a source that goes on behind such a gap may send that tick again, which is
/// left out.
#[derive(Debug, Default)]
pub struct BankPlace {
    /// The number of the change after all that came; None before anything did
    next_item: Option<ItemNum>,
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

    /// The number of the change after all that came, of which `next_item` is the number in the feed.
    fn next_item(&self, next_item: ItemNum) -> ItemNum {
        self.next_item.unwrap_or(next_item)
    }

    /// Lets go of what was held back: it comes again from [Self::known_to] on. The number of the change that is to come next,
    /// which was `next_item` in the feed before.
    pub(crate) fn resume(&mut self, next_item: ItemNum) -> ItemNum {
        let held = self.end.as_ref().map_or(0, |end| wide(end.len()));
        // the block that brings them again says the levels; without a change nothing may come but a mark
        self.end = self.end.take().filter(LevelsEnd::is_empty);
        let next = less(self.next_item(next_item), held);
        self.next_item = self.next_item.map(|_| next);
        next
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
        batch.first_item = self.next_item(batch.first_item);
        if let Some(end) = self.end.take() {
            batch.first_item = less(batch.first_item, wide(end.len()));
            batch.put_front(end);
        }
        if let Some(given_to) = self.given_to.filter(|given_to| batch.from.0 < *given_to) {
            // the tick before was given when a gap came there
            batch = LevelsBatch { first_item: batch.first_item, ..batch.after(Tick(given_to)) };
        }
        let overflow = Wrong::Mismatch("the last item number");
        self.next_item = Some(batch.first_item.checked_add(wide(batch.len())).ok_or(overflow)?);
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

    /// Takes `mark`: the levels hold up to there, and nothing more comes before it. What it says, if that is anything new.
    pub fn mark(&mut self, mark: Mark) -> Option<News> {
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
        let first_item = self.first_of(&end);
        Some(News::Levels(end.until((mark.track, first_item), Tick(from), mark.until)))
    }

    /// Takes `gap`: what to give before it, and then the gap where it says anything new.
    pub fn gap(&mut self, gap: Gap) -> (Option<LevelsBatch>, Option<News>) {
        self.holds = false;
        let held = self.end_here(gap.track);
        let first_item = self.next_item(gap.first_item);
        let is_new = !std::mem::replace(&mut self.gap_given, true);
        (held, is_new.then_some(News::Gap(Gap { first_item, ..gap })))
    }

    /// Takes the `end` of the track: what to give before it, and then the end.
    pub fn end(&mut self, end: EndOwned) -> (Option<LevelsBatch>, News) {
        let held = self.end_here(end.track);
        let items = self.next_item(end.items);
        (held, News::End(EndOwned { items, ..end }))
    }

    /// What is left to give where the track ends or has a gap: what happened at the last tick.
    fn end_here(&mut self, track: TrackNum) -> Option<LevelsBatch> {
        let (end, known_to) = self.end.take().zip(self.known_to)?;
        let after = known_to.checked_add(1)?;
        if end.is_empty() {
            return None;
        }
        self.given_to = Some(after);
        let first_item = self.first_of(&end);
        Some(end.until((track, first_item), Tick(known_to), Tick(after)))
    }

    /// The number of the first change of `end`, the last that came.
    fn first_of(&self, end: &LevelsEnd) -> ItemNum {
        less(self.next_item(ItemNum::ZERO), wide(end.len()))
    }
}

/// The number `count` before `item`, which is the one after that many.
fn less(item: ItemNum, count: u64) -> ItemNum {
    ItemNum::new(item.get().saturating_sub(count))
}

fn wide(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}
