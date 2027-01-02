//! Keep rules applied to a project's tracks in chains of their own (CORE-277): which calls are refused, how a change of
//! a rule reaches the track's writer, and the entry before pieces go.
//!
//! The model holds the rules; the chains ([super::own_files::OwnGuard]) hold a copy beside each such chain, taken with each
//! entry that may change one. The model's lock is taken first, then that of the pieces, never the other way.
//!
//! Late items are in a backfill run, a run of its own: its writer sets the rule in force on the track's own run there too, by
//! the store's own actor, so that no person's undo steps on it.

use std::sync::Arc;

use eventfull_core::{
    CallOwned, DROPPED_SPANS_MAX, DropWhyOwned, DroppedOwned, DroppedSpan, EntryRef, FactRef, HeldInMemory, InMemory, JudgeMarksOwned,
    KEPT_SPANS_MAX, KEPT_STRETCHES_MAX, KeepOnDisk, KeepRefusal, KeepRule, KeepRuleFrom, KeepWindow, KeptNowOwned, KeptSpan,
    KeptStretchOwned, NamedByOwned, NotKeptOwned, NotKeptWhy, NotOnDisk, ProjectModel, Refusal, RuleSince, RunId, SetKeepRule, TrackId,
    UnjudgedOwned, UserRefusal,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;

use super::judge_marks::Output;
use super::keep_window::Why;
use super::overview_make::Small;
use super::own_chains::{Items, OwnChain, OwnKey, ToWrite};
use super::own_files::OwnGuard;
use super::piece_deleter::Job;
use super::{ProjectInner, Written};
use crate::error::{Refused, StoreError};
use crate::judge::{JudgeNotice, JudgeNoticeWhat, KeepNow};
use crate::keep_around::AroundNow;
use crate::paths::of_writer::STORE_ACTOR;
use crate::sink::RunTapes;
use ww_tape_mux::TapeMux;

/// What a track holds that its keep rule would let go of ([Store::held_past_rule](crate::Store::held_past_rule)).
///
/// What kept stretches hold is at most [Self::kept_max], and what waits for a judge at most [Self::wait_max], but for a batch of
/// pieces on their way out. What no rule covers has no bound but the project's ([MemoryBound](crate::MemoryBound)); it does not
/// grow once the rule is in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldPastRule {
    pub run: RunId,
    pub track: TrackId,
    /// Bytes of its pieces past the window that [Self::by] keeps.
    pub bytes: u64,
    pub by: KeptBy,
    /// What the rule in force says kept stretches may hold ([KeepRule::kept_max](eventfull_core::KeepRule::kept_max)).
    pub kept_max: u64,
    /// What it says may wait for a judge ([KeepRule::wait_max](eventfull_core::KeepRule::wait_max)).
    pub wait_max: u64,
}

/// What keeps data past the window of a track's rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptBy {
    /// Kept stretches: the entry of the first that holds some of it, none when they were let go less than a window ago.
    Stretch(Option<FactRef>),
    /// A judge has not passed it ([Store::keep_now](crate::Store::keep_now) names them).
    Judge,
    /// No rule covers it: it was recorded before the track's rule, or while the rule was off.
    NoRule,
    /// The track lies in a file whose data can't go alone: a stream file, the project file, or a closed run.
    File,
}

/// A keep rule set ([Store::set_keep_rule](crate::Store::set_keep_rule)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepRuleSet {
    /// The entry that set it: what undoes it.
    pub entry: EntryRef,
    /// What the track holds that the rule never lets go of: [KeptBy::NoRule] for what was recorded before it, while all
    /// recorded from now on goes as the rule says; [KeptBy::File] where the rule takes no effect yet. None for a rule that
    /// covers the whole track. Say it to the person who set the rule.
    pub kept_by: Option<KeptBy>,
    /// The disk holds the whole window, as the rule asks for ([KeepOnDisk::Window](eventfull_core::KeepOnDisk::Window)) and the
    /// project lies in a file: all that the track records is written. Else the window is in memory, and a stop loses it.
    pub writes_window: bool,
}

/// Pieces that go by one rule for one reason, marked so that nothing else takes them.
#[derive(Debug)]
pub(super) struct Going {
    pub spans: Vec<DroppedSpan>,
    /// The pieces, by seq.
    pub seqs: Vec<u64>,
    pub rule: RuleSince,
    pub why: Why,
    /// The judges that had not passed them, of pieces that go unjudged
    pub behind: Vec<String>,
}

/// Names that one batch counts stretches not kept under; those of more are counted together.
const NOT_KEPT_NAMES_MAX: usize = 4;

impl ProjectInner {
    /// Refuse what a caller's `call` asks of keep rules that the project cannot do: in memory a rule for a track without a chain of
    /// its own, in a file one that wants nothing on the disk, and a call that only the track's writer makes. A track in a stream
    /// file or the project file keeps a rule and applies none.
    pub(super) fn check_keep_call(&self, w: &Written, call: &CallOwned) -> Result<(), StoreError> {
        let own = |run: RunId, track: TrackId| self.own_chains().get((run, track.0)).is_some();
        match call {
            CallOwned::SetKeepRule(s) if s.rule.as_ref().is_some_and(|r| r.disk == KeepOnDisk::Nothing) && !self.lies_in_memory() => {
                Err(StoreError::Refused(Refused::NoKeepRule { track: s.track, why: NoKeepRule::NothingOnDisk }))
            }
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
            CallOwned::KeepRuleFrom(KeepRuleFrom { run, track, .. })
            | CallOwned::Dropped(DroppedOwned { run, track, .. })
            | CallOwned::JudgeMarks(JudgeMarksOwned { run, track, .. })
            | CallOwned::HeldInMemory(HeldInMemory { run, track, .. })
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
        let late = self.own_chains().late_starts(kept.run);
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
            CallOwned::SetKeepRule(_) | CallOwned::KeepRuleFrom(_) | CallOwned::HoldKept(_) | CallOwned::Undo(_) | CallOwned::Redo(_)
        );
        let kept = if let CallOwned::KeptStretch(k) = call { Some(k) } else { None };
        if changes || kept.is_some() {
            let mut own = self.own_chains();
            if !kept.is_some_and(|k| own.keep(k)) {
                own.take_rules(model, None);
            }
            let keys = if own.in_files() { own.keys() } else { Vec::new() };
            drop(own);
            for key in keys {
                // one that can't be asked for here is with the next piece, or at the close
                _ = self.write_kept(key);
            }
        }
    }

    /// Have the pieces in memory of the track `key` that are to be on the disk moved to its folder, on a thread of its own.
    fn write_kept(&self, key: OwnKey) -> Result<(), StoreError> {
        let Some(to) = self.own_chains().take_to_write(key)? else {
            return Ok(());
        };
        self.deleter.give(Job::moving((to.dir, to.held), to.seqs, Arc::downgrade(&to.told)))
    }

    /// The pieces in memory of each of run `run`'s tracks with a folder; none for a project in memory.
    pub(crate) fn held_pieces(&self, run: RunId) -> std::collections::BTreeMap<TrackId, crate::held_pieces::HeldPieces> {
        let own = self.own_chains();
        let folders = own.of_run(run).filter_map(|(track, c)| Some((track, c.folder()?.held)));
        folders.collect()
    }

    /// Say that no item of the track `key` from number `before` on is in memory before the next word of it, the track being
    /// written up to `tick` and the first item that goes there now starting at `from`, or for None that none is in memory only; synced, as a stop must find it. False, and nothing said,
    /// where no rule holds the track's items there.
    pub(crate) fn hold_in_memory(&self, key: OwnKey, held: Option<(u64, Tick, Tick)>) -> Result<bool, StoreError> {
        let (run, track) = (key.0, TrackId(key.1));
        let mux = self.mux()?;
        {
            let mut w = self.lock();
            let keep = w.model.state.runs.get(&run).map(|r| &r.keep);
            let said = keep.and_then(|k| k.in_memory.get(&track));
            let held = match held {
                Some((before, from, tick)) => {
                    let rule = keep.and_then(|k| k.rule(track)).map(|r| r.by);
                    let Some(rule) = rule.or(said.map(|h| h.rule)) else {
                        return Ok(false);
                    };
                    let from = said.map_or(from, |h| h.from);
                    Some(InMemory { rule, before, from, tick })
                }
                None if said.is_none() => return Ok(true),
                None => None,
            };
            self.call_unchecked(&mux, &mut w, self.options.actor, CallOwned::HeldInMemory(HeldInMemory { run, track, held }))?;
        }
        mux.sync().map_err(StoreError::Mux)?;
        Ok(true)
    }

    /// Move all of the track `key` that is in memory to its folder, its chain being closed: piece by piece, each let go of here
    /// once it is on the disk. The track reads as before meanwhile, as no lock is held.
    ///
    /// # Errors
    ///
    /// The disk refused: what is on it stays, and the rest is gone, as an entry says.
    pub(crate) fn write_window(&self, key: OwnKey) -> Result<(), StoreError> {
        let Some(to) = self.own_chains().get(key).and_then(OwnChain::folder) else {
            return Ok(());
        };
        let moved = self.deleter.move_all((&to.dir, &to.held), Arc::downgrade(&to.told));
        if moved.is_err() {
            self.drop_unwritten(key)?;
        }
        self.hold_in_memory(key, None)?;
        if moved.is_ok() {
            self.give_rest(&to)?;
        }
        moved
    }

    /// Delete the file that stayed last in the folder of a closed chain while the window was in memory.
    fn give_rest(&self, to: &ToWrite) -> Result<(), StoreError> {
        let rest = to.told.take_let_go();
        if rest.is_empty() {
            return Ok(());
        }
        self.deleter.give(Job::of_closed(to.dir.clone(), rest, Arc::downgrade(&to.told)))
    }

    /// Let go of what the track `key` has in memory only, as the disk refused it.
    fn drop_unwritten(&self, key: OwnKey) -> Result<(), StoreError> {
        let (run, track) = (key.0, TrackId(key.1));
        let said = self.with_run(run, |r| {
            let by = r.keep.in_memory.get(&track)?.rule;
            let rules = r.keep.rules.get(&track).map_or(&[][..], Vec::as_slice);
            Some((by, rules.iter().find(|r| r.by == by).map(|r| r.rule.clone())))
        });
        let (by, rule) = said.flatten().unzip();
        // one turned off since asks for no overview
        let rule = rule.flatten().unwrap_or_else(|| KeepRule {
            overview: false,
            ..KeepRule::new(KeepWindow { age: None, bytes: None }, Bytes::new(0), Bytes::new(0))
        });
        let (seqs, left) = self.own_chains().get(key).map_or(Ok(Default::default()), |c| c.in_memory_only(&rule))?;
        let mut overviews = self.make_overviews(key, &left);
        let mux = self.mux()?;
        {
            let mut w = self.lock();
            for pieces in left.chunks(DROPPED_SPANS_MAX) {
                let by = by.ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
                let made = pieces.iter().filter_map(|p| overviews.remove(&p.seq).flatten()).collect();
                // the disk that refused the data may refuse a long overview too: the hole is told all the same
                let overview = self.write_overview(&mux, &w.model, key, (made, Small::default())).ok().flatten();
                let entry = DroppedOwned {
                    run,
                    track,
                    rule: by,
                    spans: pieces.iter().map(|p| p.gone).collect(),
                    why: DropWhyOwned::NotOnDisk(NotOnDisk::DiskRefused),
                    overview,
                };
                self.call_unchecked(&mux, &mut w, self.options.actor, CallOwned::Dropped(entry))?;
            }
        }
        mux.sync().map_err(StoreError::Mux)?;
        self.own_chains().let_go(key, &seqs)
    }

    /// Give the chain of the track `key`, just made or taken up again, the rules it has.
    pub(crate) fn take_rules(&self, key: OwnKey) {
        let w = self.lock();
        self.own_chains().take_rules(&w.model, Some(key));
    }

    /// [Self::take_rules] for a chain in files taken up again ([OwnChains::take_rules_again]).
    ///
    /// [OwnChains::take_rules_again]: super::own_chains::OwnChains::take_rules_again
    pub(super) fn take_rules_again(&self, key: OwnKey) {
        let w = self.lock();
        self.own_chains().take_rules_again(&w.model, key);
    }

    /// The rule in force of the track `key` covers its items from `next` on, which start a piece: say so, for a track of late
    /// items after its run's own rule was set on it. The change of the rules that the writer has seen now.
    ///
    /// Nothing is said, and `seen` given back, where the rules changed since the writer looked at change `seen`: items open now may
    /// be from before the newest one.
    pub(crate) fn rule_from(&self, key: OwnKey, next: u64, seen: u64) -> Result<u64, StoreError> {
        let (run, track) = (key.0, TrackId(key.1));
        let mux = self.mux()?;
        let mut w = self.lock();
        let changes = || self.own_chains().get(key).map_or(0, |c| c.told().changes());
        if changes() != seen {
            return Ok(seen);
        }
        let late_of = self.own_chains().get(key).and_then(|c| c.late_of);
        let in_force = |model: &ProjectModel, run: RunId| model.state.runs.get(&run).and_then(|r| r.keep.rule(track).cloned());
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
        Ok(changes())
    }

    /// The writer of the track `key` wrote into piece `seq` of its own chain, a chunk of `items` when given: the project's bound
    /// is kept, then the track's rules.
    pub(crate) fn own_wrote(&self, key: OwnKey, seq: u64, items: Option<Items>) -> Result<(), StoreError> {
        self.own_chains().wrote(key, seq, items)?;
        self.drop_due(key)?;
        self.write_kept(key)?;
        self.write_evicted()?;
        self.shared_bound().map_or(Ok(()), |bound| bound.enforce())
    }

    /// Let go of the pieces of the track `key` that its rules let go of, batch by batch while they make one: several do once a
    /// stretch that held many is let go.
    pub(crate) fn drop_due(&self, key: OwnKey) -> Result<(), StoreError> {
        while self.drop_batch(key)? {}
        Ok(())
    }

    /// Let go of a batch of the track `key`, if one is due: entries name its pieces, then readers are told, then their bytes are
    /// freed. Whether one went, so that another may be due.
    fn drop_batch(&self, key: OwnKey) -> Result<bool, StoreError> {
        let now = self.options.wall_now();
        self.settle_marks(key);
        // asked at each chunk, so without the model's lock first
        if !self.own_chains().has_batch(key, now) {
            return Ok(false);
        }
        let mux = self.mux()?;
        let in_files = self.own_chains().in_files();
        if in_files {
            self.sync_made(&mux, key)?;
        }
        // read before the lock is held: it takes as long as the pieces are large
        let to_go = self.own_chains().going(key, now);
        let mut overviews = self.make_overviews(key, &to_go);
        let mut small = self.small_values(key);
        let mut w = self.lock();
        let going = self.own_chains().mark(key, now, |seq| overviews.contains_key(&seq));
        if going.is_empty() {
            return Ok(false);
        }
        let (run, track) = (key.0, TrackId(key.1));
        let mut told = Vec::new();
        // a restart must find the marks that let the pieces go
        let mut written = self.put_marks(&mux, &mut w, key).map(drop);
        for g in going {
            let why = match g.why {
                Why::PastWindow => DropWhyOwned::PastWindow(g.rule.rule.window),
                Why::KeptFull => DropWhyOwned::KeptFull(g.rule.rule.kept_max),
                Why::LetGo => DropWhyOwned::LetGo(g.rule.rule.kept_max),
                Why::Unjudged => DropWhyOwned::Unjudged(UnjudgedOwned { wait_max: g.rule.rule.wait_max, judges: g.behind.clone() }),
            };
            let made = g.seqs.iter().filter_map(|seq| overviews.remove(seq).flatten()).collect();
            written = written.and_then(|()| {
                let overview = self.write_overview(&mux, &w.model, key, (made, std::mem::take(&mut small)))?;
                let entry = DroppedOwned {
                    run,
                    track,
                    rule: g.rule.by,
                    spans: g.spans.clone(),
                    why,
                    overview,
                };
                self.call_unchecked(&mux, &mut w, self.options.actor, CallOwned::Dropped(entry)).map(drop)
            });
            if written.is_ok() {
                told.extend(g.seqs);
                if g.why == Why::Unjudged {
                    self.own_chains().say(key, g.behind.clone(), JudgeNoticeWhat::Unjudged);
                }
                if g.why == Why::KeptFull {
                    written = self.tell_not_kept(&mux, &mut w, key, &g.spans);
                }
            } else {
                // no entry names them: they stay
                self.own_chains().unmark(key, &g.seqs);
            }
        }
        drop(w);
        if in_files {
            // a file goes only once the entry that names it is on the disk
            mux.sync().map_err(StoreError::Mux)?;
        }
        let mut own = self.own_chains();
        own.let_go(key, &told)?;
        own.went()?;
        written.map(|()| true)
    }

    /// Count the kept stretches that lose a part of the track `key` as `spans` go, what is kept being full: each once.
    fn tell_not_kept(&self, mux: &TapeMux<RunTapes>, w: &mut Written, key: OwnKey, spans: &[DroppedSpan]) -> Result<(), StoreError> {
        let (run, track) = (key.0, TrackId(key.1));
        let Some(late_of) = self.own_chains().get(key).map(|c| c.late_of) else {
            return Ok(());
        };
        let runs = [Some(run), late_of];
        let mut counts: Vec<(NamedByOwned, u64, TickSpan)> = Vec::new();
        let mut told = Vec::new();
        {
            let own = self.own_chains();
            let keeps = runs.iter().flatten().filter_map(|run| w.model.state.runs.get(run)).map(|r| &r.keep);
            let held = keeps.flat_map(|k| k.held_by(track));
            for (at, span, by) in own.not_told(key, spans, held) {
                let is_again = told.contains(&at);
                told.push(at);
                let room = counts.len() < NOT_KEPT_NAMES_MAX;
                let by = if room || counts.iter().any(|(b, ..)| b == by) {
                    by
                } else {
                    &NamedByOwned::Others
                };
                if let Some((_, count, all)) = counts.iter_mut().find(|(b, ..)| b == by) {
                    *count += u64::from(!is_again);
                    *all = all.hull(span);
                } else {
                    counts.push((by.clone(), 1, span));
                }
            }
        }
        for (by, count, span) in counts {
            let not = NotKeptOwned { run, track, by, why: NotKeptWhy::BudgetFull, count, span };
            self.call_unchecked(mux, w, self.options.actor, CallOwned::NotKept(not))?;
        }
        let state = &w.model.state;
        let is_there = |at: &FactRef| {
            let of = |run: RunId| state.runs.get(&run).is_some_and(|r| r.keep.kept.contains_key(at));
            of(run) || late_of.is_some_and(of)
        };
        self.own_chains().told_not_kept(key, told, is_there);
        Ok(())
    }

    /// [Self::drop_due] of each track of run `run`: what waited for its batch long enough goes.
    pub(crate) fn drop_due_of(&self, run: RunId) -> Result<(), StoreError> {
        let tracks: Vec<TrackId> = self.own_chains().of_run(run).map(|(t, _)| t).collect();
        tracks.into_iter().try_for_each(|t| self.drop_due((run, t.0)))
    }

    /// Whether the project is one kept in memory that did not move to a file.
    pub(crate) fn lies_in_memory(&self) -> bool {
        self.ring().is_some_and(|r| r.tapes.file().is_none())
    }

    /// What track `track` of run `run` holds whatever a rule set now says ([KeepRuleSet::kept_by]).
    pub(crate) fn kept_from_rules(&self, run: RunId, track: TrackId) -> Option<KeptBy> {
        let own = self.own_chains();
        let takes_rules = match &own {
            OwnGuard::Ring(ring) => ring.tapes.file().is_none(),
            OwnGuard::Files(_) => own.get((run, track.0)).is_some_and(OwnChain::is_written),
        };
        if !takes_rules {
            return Some(KeptBy::File);
        }
        own.has_items_without_rule((run, track.0)).then_some(KeptBy::NoRule)
    }

    /// A judge `name` of track `track` of run `run` begins: the number of its handle, and its mark. On a track in no chain of its
    /// own, or whose run nothing writes now, which lets nothing go, handle 0, which speaks for none.
    pub(crate) fn add_judge(&self, (run, track): (RunId, TrackId), name: &str) -> Result<(u64, Option<Tick>), StoreError> {
        let key = (run, track.0);
        let joined = self.own_chains().add_judge(key, name);
        let refused = |why| StoreError::Refused(Refused::NoJudge { track, why });
        let Some(joined) = joined.transpose().map_err(refused)? else {
            return Ok((0, None));
        };
        // a restart must know that data waits for it
        if let Err(e) = self.save_marks(key) {
            self.judge_lost((run, track), joined.0);
            return Err(e);
        }
        Ok(joined)
    }

    /// The judge of `handle`, which makes the tracks `makes`, names nothing before `tick` any more: its mark now, None for one that
    /// speaks for none.
    pub(crate) fn judge_passed(&self, (run, track): (RunId, TrackId), (handle, makes): (u64, &[Output]), tick: Tick) -> Option<Tick> {
        // in memory nothing outlives the output
        let made = if self.lies_in_memory() { Vec::new() } else { self.made_now(makes) };
        self.own_chains().change_judges((run, track.0), |j| j.pass(handle, tick, made))?
    }

    /// The judge of `handle` holds nothing any more, once what it made of the tracks `makes` is in files.
    pub(crate) fn judge_finished(&self, (run, track): (RunId, TrackId), (handle, makes): (u64, &[Output])) {
        let made = if self.lies_in_memory() { Vec::new() } else { self.made_now(makes) };
        let held = self.own_chains().change_judges((run, track.0), |j| j.finish(handle, made));
        if held.is_some() {
            // not written down now it is with the next batch: until then a restart waits for it, and loses nothing
            _ = self.save_marks((run, track.0));
        }
    }

    /// The judge of `handle` made the tracks `makes` until now and makes others from now on: its marks to come wait for those too.
    pub(crate) fn judge_makes_anew(&self, (run, track): (RunId, TrackId), (handle, makes): (u64, &[Output])) {
        if !self.lies_in_memory() {
            let made = self.made_now(makes);
            self.own_chains().change_judges((run, track.0), |j| j.make_anew(handle, made));
            self.settle_marks((run, track.0));
        }
    }

    /// The handle `handle` of a judge went; nothing for one that finished.
    pub(crate) fn judge_lost(&self, (run, track): (RunId, TrackId), handle: u64) {
        self.own_chains().change_judges((run, track.0), |j| j.lose(handle));
    }

    /// What track `track` of run `run` holds now, what went of it unjudged left out; None for one in no chain of its own.
    pub(crate) fn keep_now(&self, (run, track): (RunId, TrackId)) -> Option<KeepNow> {
        let w = self.lock();
        let rule = w.model.state.runs.get(&run).and_then(|r| r.keep.rule(track)).map(|r| r.rule.clone());
        let own = self.own_chains();
        let key = (run, track.0);
        let (bytes, past) = own.holds(key)?;
        let folder = own.get(key).and_then(OwnChain::folder);
        Some(KeepNow {
            rule,
            window: Bytes::new(bytes.saturating_sub(past.waiting + past.kept + past.without_rule)),
            waiting: Bytes::new(past.waiting),
            kept: Bytes::new(past.kept),
            without_rule: Bytes::new(past.without_rule),
            judges: own.judge_marks(key),
            unjudged: Bytes::new(0),
            undeleted: own.get(key).and_then(|c| c.told().undeleted()),
            in_memory: Bytes::new(folder.as_ref().map_or(Ok(0), |f| f.held.bytes()).unwrap_or(0)),
            written: Bytes::new(folder.as_ref().map_or(0, |f| f.held.written())),
            unwritten: folder.and_then(|f| f.told.unwritten()),
            is_stopped: own.is_stopped(key),
            around: AroundNow::default(),
        })
    }

    pub(crate) fn take_judge_notices(&self) -> Vec<JudgeNotice> {
        self.own_chains().take_notices()
    }

    /// Whether late items of track `track` of run `run` that are held start in `span`.
    pub(crate) fn holds_late(&self, (run, track): (RunId, TrackId), span: TickSpan) -> bool {
        let late = self.own_chains().late_starts(run);
        late.get(&track).into_iter().flatten().any(|(a, b)| *a < span.end().0 && *b >= span.start().0)
    }

    /// What the tracks hold past the window of their rules.
    pub(crate) fn held_past_rule(&self) -> Vec<HeldPastRule> {
        let w = self.lock();
        let (held, late_of) = {
            let own = self.own_chains();
            let held = own.held_past_rule();
            let late_of: Vec<Option<RunId>> = held.iter().map(|(key, _)| own.get(*key).and_then(|c| c.late_of)).collect();
            (held, late_of)
        };
        let keep = |run: RunId| w.model.state.runs.get(&run).map(|r| &r.keep);
        let mut out = Vec::new();
        for (((run, track), past), late_of) in held.into_iter().zip(late_of) {
            let track = TrackId(track);
            let rule = keep(run).and_then(|k| k.rule(track)).map(|r| &r.rule);
            let (kept_max, wait_max) = rule.map_or((0, 0), |r| (r.kept_max.get(), r.wait_max.get()));
            let holder = |span: TickSpan| {
                let span = DroppedSpan { span, first: 0, end: 1, bytes: Bytes::new(0) };
                [Some(run), late_of].into_iter().flatten().find_map(|run| keep(run)?.holder(track, &[span]))
            };
            let kept = (past.kept, KeptBy::Stretch(past.oldest.and_then(holder)));
            let of = [kept, (past.waiting, KeptBy::Judge), (past.without_rule, KeptBy::NoRule)]
                .into_iter()
                .filter(|(bytes, _)| *bytes > 0);
            out.extend(of.map(|(bytes, by)| HeldPastRule { run, track, bytes, by, kept_max, wait_max }));
        }
        out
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
    /// The rule asks that nothing of the track is on the disk ([KeepOnDisk::Nothing]), and the project lies in a file, which
    /// holds all of its window.
    NothingOnDisk,
}

impl core::fmt::Display for NoKeepRule {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::SharedChain => "its data lies in pieces shared with other tracks",
            Self::State => "a state track keeps all its data",
            Self::NothingOnDisk => "the rule asks for nothing on the disk, and the project lies in a file",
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
