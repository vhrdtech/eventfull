//! What a track's keep rules let go of, as a reader sees it (CORE-277): the holes of one run's entries, and the item numbers in
//! them, which no read gives back even where their bytes are still there.

use eventfull_core::{Actor, CallOwned, DropWhyOwned, FactRef, HoleOwned, KeepRule, KeepWindow, RunId, SetKeepRule, TrackId};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;

use crate::error::StoreError;
use crate::project::keep_apply::{HeldPastRule, KeepRuleSet};
use crate::store::{Inner, Store};

/// A stretch that a keep rule let go of ([HoleWhy::Dropped](crate::HoleWhy::Dropped)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Item numbers gone of one run's track: ranges in order, apart.
#[derive(Debug, Clone, Default)]
pub(crate) struct Gone(Vec<(u64, u64)>);

impl Gone {
    /// Those of `holes`, in order of item number.
    pub(crate) fn of<'a>(holes: impl Iterator<Item = &'a KeepHole>) -> Self {
        // one without an item, of a bank, has no number
        Self(holes.map(|h| h.items).filter(|(first, end)| first < end).collect())
    }

    pub(crate) fn has(&self, number: u64) -> bool {
        let i = self.0.partition_point(|(_, end)| *end <= number);
        self.0.get(i).is_some_and(|(first, _)| *first <= number)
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
    /// Pieces go from the front of a track only, and no rule covers what was recorded before it. So a rule set on a track that
    /// has data already lets go of nothing yet ([KeepRuleSet::kept_by]): set it before the track's first item. A new rule in
    /// place of another goes on where that one was.
    ///
    /// # Errors
    ///
    /// Refused for a track of a memory store without a chain of its own ([Refused::NoKeepRule](crate::Refused::NoKeepRule)).
    pub fn set_keep_rule(&self, actor: Option<Actor>, (run, track): (RunId, TrackId), rule: KeepRule) -> Result<KeepRuleSet, StoreError> {
        let call = CallOwned::SetKeepRule(SetKeepRule { run, track, rule: Some(rule) });
        let entry = match actor {
            Some(actor) => self.call_as(actor, call),
            None => self.call(call),
        }?;
        let kept_by = self.inner.project.inner().kept_from_rules(run, track);
        Ok(KeepRuleSet { entry, kept_by })
    }

    /// The tracks being written of a memory store that hold more than their keep rules say: how much, and what keeps it. No
    /// setting of a rule bounds that yet, so an app shows it. Empty for a store of a file or a folder, which lets go of nothing.
    pub fn held_past_rule(&self) -> Vec<HeldPastRule> {
        self.inner.project.inner().held_past_rule()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_a_hole_are_gone_and_the_rest_is_left() {
        let gone = Gone(vec![(0, 10), (20, 30)]);
        let has: Vec<u64> = (0..32).filter(|n| gone.has(*n)).collect();
        assert_eq!(has, (0..10).chain(20..30).collect::<Vec<_>>());
        assert_eq!(gone.left_of((0, 40)), [(10, 20), (30, 40)]);
        assert_eq!(gone.left_of((5, 9)), []);
        assert_eq!(gone.left_of((12, 25)), [(12, 20)]);
        assert_eq!(gone.left_of((30, 31)), [(30, 31)]);
        assert_eq!(Gone::default().left_of((3, 5)), [(3, 5)]);
    }
}
