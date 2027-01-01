//! Keep rules applied to a memory project's tracks in chains of their own (CORE-277): which calls are refused, how a change of
//! a rule reaches the track's writer, and the entry before pieces go.
//!
//! The model holds the rules; the project's pieces ([super::memory::Ring]) hold a copy beside each such chain, taken with each
//! entry that may change one. The model's lock is taken first, then that of the pieces, never the other way.
//!
//! Late items are in a backfill run, a run of its own: its writer sets the rule in force on the track's own run there too, by
//! the store's own actor, so that no person's undo steps on it.

use std::collections::BTreeMap;

use eventfull_core::{
    CallOwned, DropWhyOwned, DroppedOwned, DroppedSpan, EntryRef, FactRef, KEPT_SPANS_MAX, KEPT_STRETCHES_MAX, KeepRefusal, KeepRuleFrom,
    KeepWindow, KeptNowOwned, KeptSpan, KeptStretchOwned, NotKeptOwned, NotKeptWhy, ProjectModel, Refusal, RunId, SetKeepRule, TrackId,
    UserRefusal,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;

use super::keep_window::Keeping;
use super::own_chains::{Items, OwnKey};
use super::{ProjectInner, Written};
use crate::error::{Refused, StoreError};
use crate::paths::of_writer::STORE_ACTOR;
use crate::sink::RunTapes;
use ww_tape_mux::TapeMux;

/// What a track holds that its keep rule would let go of ([Store::held_past_rule](crate::Store::held_past_rule)).
///
/// Pieces go from the front only. So what stays at the front keeps all that came after it too, for as long as the run is
/// written. [KeepRule::kept_max](eventfull_core::KeepRule::kept_max) does not bound that yet: only the project's
/// [MemoryBound](crate::MemoryBound) does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldPastRule {
    pub run: RunId,
    pub track: TrackId,
    /// Bytes of the pieces past the window of every rule over them.
    pub bytes: u64,
    pub by: KeptBy,
    /// What the rule in force says kept stretches may hold ([KeepRule::kept_max](eventfull_core::KeepRule::kept_max)): not
    /// enforced yet.
    pub kept_max: u64,
}

/// What keeps data at the front of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptBy {
    /// A kept stretch: the entry that keeps it.
    Stretch(FactRef),
    /// No rule covers it: it was recorded before the track's rule, or while the rule was off.
    NoRule,
    /// The project lies in a file, from which no rule takes anything yet.
    File,
}

/// A keep rule set ([Store::set_keep_rule](crate::Store::set_keep_rule)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepRuleSet {
    /// The entry that set it: what undoes it.
    pub entry: EntryRef,
    /// What stays at the front of the track, so that the rule lets go of nothing for now and the track grows on; None for a
    /// rule that takes effect. Say it to the person who set the rule.
    pub kept_by: Option<KeptBy>,
}

/// Pieces that a rule lets go of, marked so that nothing else takes them.
#[derive(Debug)]
pub(super) struct Going {
    pub spans: Vec<DroppedSpan>,
    pub rule: FactRef,
    pub window: KeepWindow,
    pub late_of: Option<RunId>,
}

impl ProjectInner {
    /// Refuse what a caller's `call` asks of keep rules that a memory project cannot do: a rule for a track without a chain of
    /// its own, and a call that only the track's writer makes. A project that lies in a file keeps a rule and applies none yet.
    pub(super) fn check_keep_call(&self, w: &Written, call: &CallOwned) -> Result<(), StoreError> {
        let own = |run: RunId, track: TrackId| self.ring().is_some_and(|r| r.own().get((run, track.0)).is_some());
        match call {
            // a rule turned off is always taken; one of a run or track that is not there is the model's to refuse
            CallOwned::SetKeepRule(s) if s.rule.is_some() && self.lies_in_memory() && !own(s.run, s.track) => {
                let known = w.model.state.runs.get(&s.run).is_some_and(|r| r.tracks.contains(&s.track));
                let is_state = self.ring().is_some_and(|r| r.is_state(s.run, s.track));
                let why = if is_state { NoKeepRule::State } else { NoKeepRule::SharedChain };
                if known {
                    Err(StoreError::Refused(Refused::NoKeepRule { track: s.track, why }))
                } else {
                    Ok(())
                }
            }
            CallOwned::KeepRuleFrom(KeepRuleFrom { run, track, .. }) | CallOwned::Dropped(DroppedOwned { run, track, .. })
                if own(*run, *track) =>
            {
                Err(StoreError::Refused(Refused::OwnApi { what: "the writer of a track with a keep rule" }))
            }
            _ => Ok(()),
        }
    }

    /// The stretch `kept` as its entry is to say it: in a run with [KEPT_STRETCHES_MAX] of them it names the oldest that holds
    /// nothing any more, late items too, which the model can't tell. With none it is refused, and an entry says that it was not
    /// kept.
    pub(super) fn with_a_place(
        &self,
        mux: &TapeMux<RunTapes>,
        w: &mut Written,
        mut kept: KeptStretchOwned,
    ) -> Result<KeptStretchOwned, StoreError> {
        kept.instead_of = None;
        let Some(keep) = w.model.state.runs.get(&kept.run).map(|r| &r.keep) else {
            return Ok(kept);
        };
        // more spans than a stretch names are the model's to refuse
        if keep.kept.len() < KEPT_STRETCHES_MAX || kept.spans.len() > KEPT_SPANS_MAX {
            return Ok(kept);
        }
        let late = self.ring().map_or_else(BTreeMap::new, |r| r.own().late_starts(kept.run));
        let holds_late = |k: &KeptNowOwned| {
            let starts =
                |s: &KeptSpan| late.get(&s.track).into_iter().flatten().any(|(a, b)| *a < s.span.end().0 && *b >= s.span.start().0);
            k.spans.iter().any(starts)
        };
        kept.instead_of = keep.gone_by_ticks().find(|(_, k)| !holds_late(k)).map(|(of, _)| of);
        if kept.instead_of.is_some() {
            return Ok(kept);
        }
        for s in &kept.spans {
            let not = NotKeptOwned {
                run: kept.run,
                track: s.track,
                span: s.span,
                by: kept.by.clone(),
                why: NotKeptWhy::TooMany,
                count: 1,
            };
            self.call_unchecked(mux, w, self.options.actor, CallOwned::NotKept(not))?;
        }
        Err(StoreError::Project(Refusal::User(UserRefusal::Keep(KeepRefusal::TooManyKept))))
    }

    /// Give the chains what `call`, just applied to `model`, may have changed of their rules and kept stretches.
    pub(super) fn keep_call_made(&self, model: &ProjectModel, call: &CallOwned) {
        let changes = matches!(
            call,
            CallOwned::SetKeepRule(_)
                | CallOwned::KeepRuleFrom(_)
                | CallOwned::KeptStretch(_)
                | CallOwned::HoldKept(_)
                | CallOwned::Undo(_)
                | CallOwned::Redo(_)
        );
        if changes && let Some(mut ring) = self.ring() {
            ring.own_mut().take_rules(model, None);
        }
    }

    /// Give the chain of the track `key`, just made or taken up again, the rules it has.
    pub(crate) fn take_rules(&self, key: OwnKey) {
        let w = self.lock();
        if let Some(mut ring) = self.ring() {
            ring.own_mut().take_rules(&w.model, Some(key));
        }
    }

    /// The rule in force of the track `key` covers its items from `next` on, which start a piece: say so, for a track of late
    /// items after its run's own rule was set on it. The change of the rules that the writer has seen now.
    pub(crate) fn rule_from(&self, key: OwnKey, next: u64) -> Result<u64, StoreError> {
        let (run, track) = (key.0, TrackId(key.1));
        let mux = self.mux()?;
        let mut w = self.lock();
        let late_of = self.ring().and_then(|r| r.own().get(key).and_then(|c| c.late_of));
        let in_force = |model: &ProjectModel, run: RunId| model.state.runs.get(&run).and_then(|r| r.keep.rule(track).copied());
        if let Some(of) = late_of {
            let rule = in_force(&w.model, of).map(|r| r.rule);
            if rule != in_force(&w.model, run).map(|r| r.rule) {
                self.call_unchecked(&mux, &mut w, STORE_ACTOR, CallOwned::SetKeepRule(SetKeepRule { run, track, rule }))?;
            }
        }
        if in_force(&w.model, run).is_some_and(|r| r.next.is_none()) {
            let from = CallOwned::KeepRuleFrom(KeepRuleFrom { run, track, next });
            self.call_unchecked(&mux, &mut w, self.options.actor, from)?;
        }
        Ok(self.ring().and_then(|r| r.own().get(key).map(|c| c.told().changes())).unwrap_or(0))
    }

    /// The writer of the track `key` wrote into piece `seq` of its own chain, a chunk of `items` when given: the project's bound
    /// is kept, then the track's rules.
    pub(crate) fn own_wrote(&self, key: OwnKey, seq: u64, items: Option<Items>) -> Result<(), StoreError> {
        if let Some(mut ring) = self.ring() {
            ring.own_wrote(key, seq, items)?;
        }
        self.drop_due(key)?;
        self.write_evicted()?;
        self.shared_bound().map_or(Ok(()), |bound| bound.enforce())
    }

    /// Let go of the pieces of the track `key` that its rules let go of, batch by batch while they make one: several do once a
    /// stretch that held many is let go.
    pub(crate) fn drop_due(&self, key: OwnKey) -> Result<(), StoreError> {
        while self.drop_batch(key)? {}
        Ok(())
    }

    /// Let go of a batch of the track `key`, if one is due: an entry names its pieces, then readers are told, then their bytes are
    /// freed. What a kept stretch holds stays, with all after it. Whether the batch went whole, so that another may be due.
    fn drop_batch(&self, key: OwnKey) -> Result<bool, StoreError> {
        let now = self.options.wall_now();
        // asked at each chunk, so without the model's lock first
        if self.ring().is_none_or(|mut r| r.own_mut().batch(key, now).is_none()) {
            return Ok(false);
        }
        let mux = self.mux()?;
        let mut w = self.lock();
        let Some(mut going) = self.ring().and_then(|mut r| r.own_mut().mark(key, now)) else {
            return Ok(false);
        };
        let (run, track, due) = (key.0, TrackId(key.1), going.spans.len());
        // a stretch kept of the track's own run holds its late items too
        let mut by = None;
        for run in [Some(run), going.late_of].into_iter().flatten() {
            let Some(keep) = w.model.state.runs.get(&run).map(|r| &r.keep) else {
                continue;
            };
            if let Some(holder) = keep.holder(track, &going.spans) {
                let spans: Vec<TickSpan> = going.spans.iter().map(|s| s.span).collect();
                going.spans.truncate(Keeping::free(&spans, &keep.held(track)));
                by = Some(holder);
            }
        }
        let count = going.spans.len();
        if let Some(mut ring) = self.ring() {
            ring.own_mut().unmark(key, count, by);
        }
        if count == 0 {
            return Ok(false);
        }
        let entry = DroppedOwned {
            run,
            track,
            rule: going.rule,
            spans: going.spans,
            why: DropWhyOwned::PastWindow(going.window),
        };
        let written = self.call_unchecked(&mux, &mut w, self.options.actor, CallOwned::Dropped(entry));
        let Some(mut ring) = self.ring() else {
            return written.map(|_| false);
        };
        if let Err(e) = written {
            ring.own_mut().unmark(key, 0, None);
            return Err(e);
        }
        ring.own_mut().let_go(key, count)?;
        ring.went()?;
        Ok(count == due)
    }

    /// [Self::drop_due] of each track of run `run`: what waited for its batch long enough goes.
    pub(crate) fn drop_due_of(&self, run: RunId) -> Result<(), StoreError> {
        let tracks: Vec<TrackId> = self.ring().map_or_else(Vec::new, |r| r.own().of_run(run).map(|(t, _)| t).collect());
        tracks.into_iter().try_for_each(|t| self.drop_due((run, t.0)))
    }

    /// Whether the project is one kept in memory that did not move to a file.
    fn lies_in_memory(&self) -> bool {
        self.ring().is_some_and(|r| r.tapes.file().is_none())
    }

    /// What keeps the oldest items of track `track` of run `run` whatever a rule set now says; None where a rule can let go.
    pub(crate) fn kept_from_rules(&self, run: RunId, track: TrackId) -> Option<KeptBy> {
        if !self.lies_in_memory() {
            return Some(KeptBy::File);
        }
        self.ring().and_then(|r| r.own().kept_from_rules((run, track.0)))
    }

    /// The tracks that hold more than their rules say.
    pub(crate) fn held_past_rule(&self) -> Vec<HeldPastRule> {
        let w = self.lock();
        let held = self.ring().map_or_else(Vec::new, |r| r.own().held_past_rule());
        let kept_max = |run: &RunId, track| w.model.state.runs.get(run)?.keep.rule(track).map(|r| r.rule.kept_max.get());
        let held = held.into_iter().map(|((run, track), past)| HeldPastRule {
            run,
            track: TrackId(track),
            bytes: past.bytes,
            by: past.by,
            kept_max: kept_max(&run, TrackId(track)).unwrap_or(0),
        });
        held.collect()
    }
}

/// Why a track takes no keep rule ([Refused::NoKeepRule](crate::Refused::NoKeepRule)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoKeepRule {
    /// Its chunks lie among those of other tracks, so they can't go alone: add it with
    /// [SeriesChain::Pieces](crate::SeriesChain::Pieces), [EventsChain::Pieces](crate::EventsChain::Pieces) or
    /// [BankChain::Pieces](crate::BankChain::Pieces). A grid has no such chain yet.
    SharedChain,
    /// A state track, keyed or not: its value in force goes with every piece, and no rule covers that yet.
    State,
}

impl core::fmt::Display for NoKeepRule {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::SharedChain => "its data lies in pieces shared with other tracks",
            Self::State => "a state track keeps all its data",
        })
    }
}

/// The span an entry names for a piece of `items` and `bytes`, the next item held after it starting at `next`: the ticks where its
/// items started, up to that one. Of a bank's chunks without a change a span without an item.
pub(super) fn dropped_span(items: Items, bytes: u64, next: Option<i64>) -> Option<DroppedSpan> {
    // items may share the last tick with the next one's first: it is told gone too
    let past = items.starts.1.saturating_add(1);
    let end = next.map_or(past, |n| n.max(past));
    Some(DroppedSpan {
        span: TickSpan::new(Tick(items.starts.0), Tick(end))?,
        first: items.first,
        end: items.end,
        bytes: Bytes::new(bytes),
    })
}
