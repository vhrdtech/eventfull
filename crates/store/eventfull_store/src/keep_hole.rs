//! What a track's keep rules let go of, as a reader sees it (CORE-277): the holes of one run's entries, and the item numbers in
//! them, which no read gives back even where their bytes are still there.

use std::sync::Arc;

use eventfull_core::{
    Actor, CallOwned, DropWhyOwned, FactRef, HoleOwned, KeepOnDisk, KeepRule, KeepWindow, NotOnDisk, RunId, SetKeepRule, TrackId,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;

use crate::error::StoreError;
use crate::project::keep_apply::{HeldPastRule, KeepRuleSet};
use crate::store::{Inner, Store};

/// A stretch that a keep rule let go of ([HoleWhy::Dropped](crate::HoleWhy::Dropped)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeepHole {
    /// Where its items started, on the run's clock.
    pub span: TickSpan,
    /// The numbers of its items: from the first to the one past the last. Both that of the next item for a stretch of a bank of
    /// digital signals in which no level changed.
    pub items: (u64, u64),
    pub bytes: Bytes<u64>,
    /// The entry that set the rule.
    pub rule: FactRef,
    pub why: KeepHoleWhy,
    /// The wall times of the first and the last entry of it.
    pub from: Tick,
    pub to: Tick,
}

/// Why a keep rule let go of a stretch: [DropWhy](eventfull_core::DropWhy) without the judges' names, which the run's state has
/// ([KeepState::holes](eventfull_core::KeepState::holes)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeepHoleWhy {
    /// Past the window, given here.
    PastWindow(KeepWindow),
    /// Past the window and what the rule waits for its judges, given here.
    Unjudged(Bytes<u64>),
    /// Kept stretches held all they may, given here.
    KeptFull(Bytes<u64>),
    /// It was kept, and went for newer stretches at what those may hold, given here.
    LetGo(Bytes<u64>),
    /// It was held in memory only and never reached the disk, as given here. After a crash [KeepHole::items] is the most there can
    /// have been, and [KeepHole::bytes] is 0.
    NotOnDisk(NotOnDisk),
    /// For a reason of a newer build.
    Newer,
}

impl KeepHole {
    fn of(h: &HoleOwned) -> Self {
        let why = match &h.why {
            DropWhyOwned::PastWindow(w) => KeepHoleWhy::PastWindow(*w),
            DropWhyOwned::Unjudged(u) => KeepHoleWhy::Unjudged(u.wait_max),
            DropWhyOwned::KeptFull(b) => KeepHoleWhy::KeptFull(*b),
            DropWhyOwned::LetGo(b) => KeepHoleWhy::LetGo(*b),
            DropWhyOwned::NotOnDisk(why) => KeepHoleWhy::NotOnDisk(*why),
            DropWhyOwned::Unknown(_) => KeepHoleWhy::Newer,
        };
        Self {
            span: h.gone.span,
            items: (h.gone.first, h.gone.end),
            bytes: h.gone.bytes,
            rule: h.rule,
            why,
            from: h.from,
            to: h.to,
        }
    }
}

/// Item numbers gone of one run's track: ranges in order, apart. A clone shares them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Gone(Arc<[(u64, u64)]>);

impl FromIterator<(u64, u64)> for Gone {
    /// These ranges, in order and apart; an empty one is left out.
    fn from_iter<I: IntoIterator<Item = (u64, u64)>>(ranges: I) -> Self {
        Self(ranges.into_iter().filter(|(first, end)| first < end).collect())
    }
}

impl Gone {
    /// Those of `holes`, in order of item number.
    pub(crate) fn of<'a>(holes: impl Iterator<Item = &'a KeepHole>) -> Self {
        // one without an item, of a bank, has no number
        holes.map(|h| h.items).collect()
    }

    pub(crate) fn has(&self, number: u64) -> bool {
        let i = self.0.partition_point(|(_, end)| *end <= number);
        self.0.get(i).is_some_and(|(first, _)| *first <= number)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The ranges, in order.
    pub(crate) fn ranges(&self) -> impl ExactSizeIterator<Item = (u64, u64)> + '_ {
        self.0.iter().copied()
    }

    /// These with `more`, in any order.
    pub(crate) fn with(&self, more: impl Iterator<Item = (u64, u64)>) -> Self {
        let mut all: Vec<(u64, u64)> = self.ranges().chain(more).collect();
        all.sort_unstable();
        let mut apart: Vec<(u64, u64)> = Vec::with_capacity(all.len());
        for (first, end) in all {
            match apart.last_mut() {
                Some(last) if first <= last.1 => last.1 = last.1.max(end),
                _ => apart.push((first, end)),
            }
        }
        apart.into_iter().collect()
    }

    /// These from number `from` on.
    pub(crate) fn behind(&self, from: u64) -> Self {
        self.part_of((from, u64::MAX)).collect()
    }

    /// The parts of the numbers `from..to` that are gone, in order.
    pub(crate) fn part_of(&self, (from, to): (u64, u64)) -> impl Iterator<Item = (u64, u64)> + '_ {
        let i = self.0.partition_point(|(_, end)| *end <= from);
        let reaching = self.0.iter().skip(i).take_while(move |(first, _)| *first < to);
        reaching.map(move |(first, end)| ((*first).max(from), (*end).min(to)))
    }

    /// The parts of the numbers `from..to` that are not gone, in order.
    pub(crate) fn left_of(&self, (mut from, to): (u64, u64)) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let i = self.0.partition_point(|(_, end)| *end <= from);
        for &(first, end) in self.0.iter().skip(i).take_while(|(first, _)| *first < to) {
            if from < first {
                out.push((from, first));
            }
            from = end;
        }
        if from < to {
            out.push((from, to));
        }
        out
    }
}

impl Inner {
    /// What keep rules let go of track `track` of run `run`, in order of item number.
    pub(crate) fn dropped_by_rules(&self, run: RunId, track: TrackId) -> Vec<KeepHole> {
        if let Some(store) = self.unsaved_store(run) {
            return store.inner.dropped_by_rules(run, track);
        }
        let holes = self.with_run_state(run, |r| r.keep.holes.get(&track).map(|h| h.iter().map(KeepHole::of).collect()));
        holes.flatten().unwrap_or_default()
    }
}

impl Store {
    /// The stretches of track `track` of run `run` that its keep rules let go of, in order of item number, as the project's
    /// entries say. Late items are in the backfill run, which has its own. What a memory bound dropped is told apart
    /// ([Store::evicted]).
    pub fn dropped_by_rules(&self, run: RunId, track: TrackId) -> Vec<KeepHole> {
        self.inner.dropped_by_rules(run, track)
    }

    /// Set keep rule `rule` on track `track` of run `run`, by `actor` or the store's own for None: its data goes from then on once
    /// past the window, without a further question. The same as [Store::call] of a [SetKeepRule], and it says whether the rule
    /// takes effect.
    ///
    /// No rule covers what was recorded before it: that stays, and is told ([KeepRuleSet::kept_by]), while all recorded from then
    /// on goes as the rule says. A new rule in place of another goes on where that one was.
    ///
    /// # Errors
    ///
    /// [Refused::NoKeepRule](crate::Refused::NoKeepRule) with why: for a track of a memory store without a chain of its own, and in
    /// a store of a file for a rule that wants nothing on the disk.
    pub fn set_keep_rule(&self, actor: Option<Actor>, (run, track): (RunId, TrackId), rule: KeepRule) -> Result<KeepRuleSet, StoreError> {
        let disk = rule.disk;
        let call = CallOwned::SetKeepRule(SetKeepRule { run, track, rule: Some(rule) });
        let entry = match actor {
            Some(actor) => self.call_as(actor, call),
            None => self.call(call),
        }?;
        let project = self.inner.project.inner();
        let kept_by = project.kept_from_rules(run, track);
        let writes_window = disk == KeepOnDisk::Window && !project.lies_in_memory();
        Ok(KeepRuleSet { entry, kept_by, writes_window })
    }

    /// The tracks being written that hold more than their keep rules say: how much, and what keeps it.
    /// Kept stretches hold at most what the rule says and one batch of pieces on their way out; data from before the rule has no
    /// such bound, so an app shows it. Only tracks in pieces of their own are told: a stream file lets go of nothing.
    pub fn held_past_rule(&self) -> Vec<HeldPastRule> {
        self.inner.project.inner().held_past_rule()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_a_hole_are_gone_and_the_rest_is_left() {
        let gone: Gone = [(0, 10), (12, 12), (20, 30)].into_iter().collect();
        let has: Vec<u64> = (0..32).filter(|n| gone.has(*n)).collect();
        assert_eq!(has, (0..10).chain(20..30).collect::<Vec<_>>());
        assert_eq!(gone.left_of((0, 40)), [(10, 20), (30, 40)]);
        assert_eq!(gone.left_of((5, 9)), []);
        assert_eq!(gone.left_of((12, 25)), [(12, 20)]);
        assert_eq!(gone.left_of((30, 31)), [(30, 31)]);
        assert_eq!(Gone::default().left_of((3, 5)), [(3, 5)]);
        assert_eq!(gone.part_of((5, 25)).collect::<Vec<_>>(), [(5, 10), (20, 25)]);
        assert_eq!(gone.part_of((10, 20)).count(), 0);
    }
}
