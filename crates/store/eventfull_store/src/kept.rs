//! What a lane asks of a track's keep rule and its kept stretches (CORE-277), without a copy of the run's state.

use eventfull_core::{
    Actor, CallOwned, DropWhyOwned, EntryRef, FactRef, HoldKept, KeepRule, KeptNowOwned, KeptSpan, KeptStretchOwned, NamedByOwned, RunId,
    RunState, TrackId,
};
use eventfull_time::{Tick, TickSpan};

use crate::error::StoreError;
use crate::judge::KeepAsk;
use crate::store::Store;

/// Ticks of a track that a kept stretch keeps ([Store::kept_spans]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptSpanOf {
    /// The stretch: what [Store::kept_stretch] and [Store::hold_kept] name it by.
    pub of: FactRef,
    /// On the track's clock.
    pub span: TickSpan,
}

impl Store {
    /// The judges that were behind when item `item` of track `track` of run `run` went unseen, each once; empty for an item that
    /// is there or went for another reason.
    pub fn hole_judges(&self, (run, track): (RunId, TrackId), item: u64) -> Vec<String> {
        let judges = self.inner.with_run_state(run, |r| match &r.keep.holes.get(&track)?.at_item(item)?.why {
            DropWhyOwned::Unjudged(u) => Some(u.judges.clone()),
            _ => None,
        });
        judges.flatten().unwrap_or_default()
    }

    /// The keep rule of track `track` of run `run` in force; none for a track without one.
    pub fn keep_rule(&self, (run, track): (RunId, TrackId)) -> Option<KeepRule> {
        self.inner.with_run_state(run, |r| r.keep.rule(track).map(|since| since.rule.clone())).flatten()
    }

    /// Where the newest stretch ends that a keep rule let go of track `track` of run `run`, on the track's clock; none while
    /// nothing went.
    pub fn rule_gone_to(&self, (run, track): (RunId, TrackId)) -> Option<Tick> {
        self.inner
            .with_run_state(run, |r| Some(r.keep.holes.get(&track)?.last()?.gone.span.end()))
            .flatten()
    }

    /// Whether data of track `track` of run `run` that a stretch kept went, or was never kept, as kept stretches hold all that the
    /// rule in force lets them ([KeepRule::kept_max]).
    pub fn is_kept_full(&self, (run, track): (RunId, TrackId)) -> bool {
        let full = self.inner.with_run_state(run, |r| {
            let max = r.keep.rule(track)?.rule.kept_max;
            let at_max = |why: &DropWhyOwned| matches!(why, DropWhyOwned::KeptFull(at) | DropWhyOwned::LetGo(at) if *at == max);
            Some(r.keep.holes.get(&track)?.iter().any(|h| at_max(&h.why)))
        });
        full.flatten().unwrap_or(false)
    }

    /// The ticks of track `track` of run `run` that kept stretches hold, by their start: those let go are left out.
    pub fn kept_spans(&self, (run, track): (RunId, TrackId)) -> Vec<KeptSpanOf> {
        let held = self.inner.with_run_state(run, |r| {
            let held = r.keep.held_by(track);
            held.map(|(of, span, _)| KeptSpanOf { of, span }).collect::<Vec<_>>()
        });
        let mut held = held.unwrap_or_default();
        held.sort_by_key(|k| (k.span.start(), k.span.end()));
        held
    }

    /// The kept stretch `of`: who asked for it, for which item and why; none where the run has no such stretch.
    pub fn kept_stretch(&self, of: FactRef) -> Option<KeptNowOwned> {
        self.inner.with_run_state(of.run, |r| r.keep.kept.get(&of).cloned()).flatten()
    }

    /// Keep `spans`, each on its track's clock, of tracks of run `run` by hand as one stretch, which one undo lets go: by
    /// `actor` or the store's own for None. None, and nothing kept, where all of them are gone already.
    ///
    /// # Errors
    ///
    /// Those of [Store::keep]; more spans than [KEPT_SPANS_MAX](eventfull_core::KEPT_SPANS_MAX) are refused.
    pub fn keep_by_hand(&self, actor: Option<Actor>, run: RunId, spans: &[KeptSpan]) -> Result<Option<EntryRef>, StoreError> {
        if let Some(store) = self.inner.unsaved_store(run) {
            return store.keep_by_hand(actor, run, spans);
        }
        if let [one] = spans {
            let ask = KeepAsk { span: one.span, by: NamedByOwned::Hand, item: None, why: None };
            return Ok(self.keep(actor, (run, one.track), ask)?.entry);
        }
        let late = |s: &KeptSpan| self.inner.project.inner().holds_late((run, s.track), s.span);
        let gone = |s: &KeptSpan| {
            let covered = |r: &RunState| r.keep.holes.get(&s.track).is_some_and(|h| h.covers(s.span));
            self.inner.with_run_state(run, covered).unwrap_or(false)
        };
        let spans: Vec<KeptSpan> = spans.iter().filter(|s| !gone(s) || late(s)).copied().collect();
        if spans.is_empty() {
            return Ok(None);
        }
        let stretch = KeptStretchOwned {
            run,
            spans,
            by: NamedByOwned::Hand,
            item: None,
            why: None,
            instead_of: None,
        };
        let call = CallOwned::KeptStretch(stretch);
        match actor {
            Some(actor) => self.call_as(actor, call),
            None => self.call(call),
        }
        .map(Some)
    }

    /// Hold the kept stretch `of`, or let it go (`held` false), by `actor` or the store's own for None. Its data then goes as
    /// any other past the window; until then an undo of the entry loses nothing.
    ///
    /// # Errors
    ///
    /// Refused by the model for a stretch the run does not have.
    pub fn hold_kept(&self, actor: Option<Actor>, of: FactRef, held: bool) -> Result<EntryRef, StoreError> {
        if let Some(store) = self.inner.unsaved_store(of.run) {
            return store.hold_kept(actor, of, held);
        }
        let call = CallOwned::HoldKept(HoldKept { of, held });
        match actor {
            Some(actor) => self.call_as(actor, call),
            None => self.call(call),
        }
    }
}
