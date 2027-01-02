//! What a host calls of a track with a keep rule while its run is written (CORE-277): its judges, stretches to keep, how much
//! the track holds and why, and what a person is to be told of a judge that is behind.

use std::sync::{Arc, Weak};

use eventfull_core::{
    Actor, CallOwned, DropWhyOwned, EntryRef, ItemRef, KeepRule, KeptSpan, KeptStretchOwned, NamedByOwned, NotKeptOwned, NotKeptWhy, RunId,
    TrackId,
};
use eventfull_time::{At, ClockKey, Tick, TickSpan};
use exact_units::{Bytes, Rounding};

use crate::error::{Refused, RunRefused, StoreError};
use crate::hidden::Hidden;
use crate::keep_around::AroundNow;
use crate::keep_hole::KeepHole;
use crate::project::judge_marks::Output;
use crate::project::judges::{JudgeMark, NoJudge};
use crate::store::{Inner, Store};

/// Tracks one judge may write ([Judge::makes]): as many as a feed carries.
pub const JUDGE_OUTPUTS_MAX: usize = 4096;

/// A reader that says what to keep of one track, or that it is past a tick ([Store::add_judge]).
///
/// Data past the window of the track's keep rule goes once every judge passed it. Name a stretch first ([Self::keep]), then
/// move the mark ([Self::passed]): a mark moved too early lets the data go.
///
/// Dropped without [Self::finished] it counts as hung: what it did not pass waits, up to what the rule allows, until a judge of
/// its name begins again and passes it. So a fault in a reader lets no data go unseen.
#[derive(Debug)]
pub struct Judge {
    store: Hidden<Weak<Inner>>,
    at: (RunId, TrackId),
    name: String,
    handle: u64,
    /// The clock its ticks count, and the track's; none where they are the track's own
    clocks: Option<(ClockKey, ClockKey)>,
    mark: Option<Tick>,
    /// The tracks it writes
    makes: Vec<Output>,
}

/// A stretch of one track to keep ([Store::keep]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepAsk {
    /// The ticks to keep, on the track's clock, any margins in them already.
    pub span: TickSpan,
    pub by: NamedByOwned,
    /// The item it is kept for.
    pub item: Option<ItemRef>,
    /// Why, for people.
    pub why: Option<String>,
}

/// What came of a stretch to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The entry that keeps it, which undoes it; none when all of it was gone.
    pub entry: Option<EntryRef>,
    /// What of it was gone already, each part with its reason, in order of item number.
    pub gone: Vec<KeepHole>,
}

/// What a track with a keep rule holds now ([Store::keep_now]), the piece being written and its open items left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepNow {
    /// The rule in force.
    pub rule: Option<KeepRule>,
    /// What lies in the window, with a batch of pieces on their way out.
    pub window: Bytes<u64>,
    /// What waits for a judge past the window.
    pub waiting: Bytes<u64>,
    /// What kept stretches hold past the window.
    pub kept: Bytes<u64>,
    /// What no rule covers past the window: recorded before the rule, or while it was off.
    pub without_rule: Bytes<u64>,
    /// The track's judges, the one furthest behind first.
    pub judges: Vec<JudgeMark>,
    /// What went so far before every judge had passed it.
    pub unjudged: Bytes<u64>,
    /// Files of pieces let go of that could not be deleted; they are tried again.
    pub undeleted: Option<Undeleted>,
    /// What lies in memory only, the piece being written with it: a stop loses it. Nothing for a track of a memory store, and none
    /// where the disk holds the window ([KeepOnDisk::Window](eventfull_core::KeepOnDisk::Window)). While the run is closed it is
    /// what is left to write.
    pub in_memory: Bytes<u64>,
    /// What moved from memory to files since the track was opened to write, those let go of later with it.
    pub written: Bytes<u64>,
    /// Pieces to be on the disk that it refused; they are tried again.
    pub unwritten: Option<Unwritten>,
    /// What was written to the track's files and is not synced: a power failure may take it, the end of the process does not.
    pub unsynced: Bytes<u64>,
    /// What was written since data past the window waits to be let go of, as the thread that does it is behind: it is held beside the
    /// window, in memory where that is. Past 512 MiB, or the window where that is less, the writer waits.
    pub behind: Bytes<u64>,
    /// How often the track's writer waited since it was opened to write, and for what.
    pub waits: WriterWaits,
    /// The run takes no more data: a judge was behind by all that the rule allows, and the rule says to stop then.
    pub is_stopped: bool,
    /// What came of keeping the data around what decoders marked ([KeepRule::around]).
    pub around: AroundNow,
}

/// What the writer of a track with a keep rule waited for ([KeepNow::waits]). It syncs and deletes nothing itself: others do, and are
/// waited for once too much is left to do.
///
/// Not counted is the wait at the first chunk under a rule that was set or changed, for the entries that say so, and a close's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriterWaits {
    /// For the syncs of its files: 512 MiB or 32 pieces were written and not synced.
    pub syncs: Waited,
    /// For the entry that says how far its items may be in memory: those said ahead were used up.
    pub numbers: Waited,
    /// For data past the window to go: [KeepNow::behind] was at its most.
    pub drops: Waited,
    /// For the system in a write to a file, 10 ms at least: the disk is slower than the data.
    pub throttled: Waited,
}

/// Waits of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Waited {
    /// How many there were, one under way with them.
    pub times: u64,
    /// The longest of those over.
    pub longest: exact_units::Nanos<u64>,
}

/// Files of pieces that a keep rule let go of and that are there still: another program may hold one open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undeleted {
    /// Their numbers in the track's folder, oldest first: the first is the one whose delete failed.
    pub pieces: Vec<u64>,
    /// Why, for people.
    pub why: String,
}

/// Pieces to be in the track's folder that are in memory still, as the disk refused them: those a kept stretch holds, and all that
/// are left where a close waits ([Store::close_waits]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unwritten {
    /// Their numbers, oldest first: the first is the one whose write failed.
    pub pieces: Vec<u64>,
    /// Why, for people.
    pub why: String,
}

/// What a person is to be told of judges behind, each once until they caught up ([Store::take_judge_notices]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JudgeNotice {
    pub run: RunId,
    pub track: TrackId,
    /// Those behind.
    pub judges: Vec<String>,
    /// What waits for them, of at most `wait_max`.
    pub waiting: Bytes<u64>,
    pub wait_max: Bytes<u64>,
    pub what: JudgeNoticeWhat,
}

/// What came of judges being behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum JudgeNoticeWhat {
    /// Half of what may wait for them does.
    HalfWaits,
    /// All of it does, and the oldest goes before they looked at it.
    Unjudged,
    /// All of it does, and the run takes no more data.
    Stopped,
}

impl Judge {
    /// Its name, as a hole says it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The tick of the track's clock before which it names nothing more; none until it said so. One that took the place of a
    /// judge of its name has that one's: read on from there.
    pub fn mark(&self) -> Option<Tick> {
        self.mark
    }

    /// It writes track `track` of run `run`, of this project, from what it reads: in a project file its marks count from now on once
    /// what was handed to that track before them is in files. So a stop never loses an output whose input went already. Call it
    /// before the first mark, for each track it writes.
    ///
    /// A run of an output that is left without a close, or aborted with a handle out, may have lost what it was handed: no mark made
    /// after that counts. Drop the judge and begin again under its name, which reads on from the last mark that counted.
    ///
    /// What a judge makes elsewhere it brings to the disk itself before it moves its mark.
    ///
    /// # Errors
    ///
    /// [RunRefused::NoTrack] for a track that this process does not write, or that is a grid;
    /// [NoJudge::TooManyOutputs] past [JUDGE_OUTPUTS_MAX].
    pub fn makes(&mut self, (run, track): (RunId, TrackId)) -> Result<(), StoreError> {
        let Some(inner) = self.store.upgrade() else {
            return Err(StoreError::Refused(Refused::ProjectClosed));
        };
        let output = inner.project.inner().check_makes((run, track))?;
        if !self.makes.iter().any(|o| o.is_of((run, track))) {
            if self.makes.len() >= JUDGE_OUTPUTS_MAX {
                let why = NoJudge::TooManyOutputs { max: JUDGE_OUTPUTS_MAX };
                return Err(StoreError::Refused(Refused::NoJudge { track: self.at.1, why }));
            }
            self.makes.push(output);
        }
        Ok(())
    }

    /// What it writes from now on it writes in another run: marks to come wait for what it [made](Self::makes) before, and for no more
    /// of it. Where that is lost none counts, until a judge of its name begins again.
    pub(crate) fn makes_anew(&mut self) {
        if let Some(inner) = self.store.upgrade() {
            inner.project.inner().judge_makes_anew(self.at, (self.handle, &self.makes));
        }
        self.makes.clear();
    }

    /// Nothing before `tick` will be named by it any more. A tick before its mark changes nothing.
    ///
    /// On another clock than the track's the tick is brought to the track's by the maps as they are now, rounded down by their
    /// error. That reads the clock graph: call it some times a second, not for each item.
    ///
    /// # Errors
    ///
    /// The clock maps no longer join its clock to the track's at `tick`: its mark stays.
    pub fn passed(&mut self, tick: Tick) -> Result<(), StoreError> {
        let Some(inner) = self.store.upgrade() else { return Ok(()) };
        let tick = match self.clocks {
            None => tick,
            Some((clock, track)) => {
                let graph = inner.clock_graph()?;
                let at = At { clock, tick };
                let to = graph.convert_for(self.at.0, at, track, Rounding::Floor).map_err(StoreError::NoRoute)?;
                Tick(to.mapped.at.tick.0.saturating_sub_unsigned(to.mapped.error))
            }
        };
        let passed = inner.project.inner().judge_passed(self.at, (self.handle, &self.makes), tick);
        self.mark = passed.or(self.mark.max(Some(tick)));
        Ok(())
    }

    /// Keep the ticks `span` of its track, on the track's clock, for `item`: [Store::keep] in its name.
    pub fn keep(&self, span: TickSpan, item: Option<ItemRef>, why: Option<&str>) -> Result<Kept, StoreError> {
        let Some(inner) = self.store.upgrade() else {
            return Err(StoreError::Refused(Refused::ProjectClosed));
        };
        let by = NamedByOwned::Judge(self.name.clone());
        let ask = KeepAsk { span, by, item, why: why.map(str::to_owned) };
        inner.keep(None, self.at, ask)
    }

    /// It is done and names nothing more: it holds no data from now on, in a project file once what it [makes](Self::makes) is in
    /// files.
    pub fn finished(self) {
        if let Some(inner) = self.store.upgrade() {
            inner.project.inner().judge_finished(self.at, (self.handle, &self.makes));
        }
        // the drop that follows finds no judge of its handle
    }
}

impl Drop for Judge {
    fn drop(&mut self) {
        if let Some(inner) = self.store.upgrade() {
            inner.project.inner().judge_lost(self.at, self.handle);
        }
    }
}

impl Store {
    /// A judge `name` of track `track` of run `run`, its ticks on the track's own clock: what its keep rule would let go of waits
    /// until the judge passed it, late items too.
    ///
    /// One of a name whose handle was dropped without [Judge::finished] takes its place and its [mark](Judge::mark). In a project
    /// file judges and marks are kept over a restart: each counts as hung until one of its name begins again
    /// ([Self::let_judge_go] for one that never does). On a track that lets nothing go (not added with a chain of pieces, or of a
    /// run not written now) it holds nothing and no name is taken.
    ///
    /// # Errors
    ///
    /// [Refused::NoJudge] with why; [RunRefused::NoTrack] for a track the run does not hold.
    pub fn add_judge(&self, (run, track): (RunId, TrackId), name: &str) -> Result<Judge, StoreError> {
        self.judge((run, track), name, None)
    }

    /// [Self::add_judge], its ticks on clock `clock`.
    ///
    /// # Errors
    ///
    /// Those of [Self::add_judge], and [StoreError::NoRoute] where no clock map joins `clock` to the track's.
    pub fn add_judge_on(&self, (run, track): (RunId, TrackId), name: &str, clock: ClockKey) -> Result<Judge, StoreError> {
        self.judge((run, track), name, Some(clock))
    }

    /// The judge `name` of track `track` of run `run` holds nothing any more, over a restart too: one whose handle went without a
    /// word, or that was at work before the project was opened and does not come back. Whether there was one. The data that waited
    /// for it goes by the rule, as of a judge that [finished](Judge::finished).
    ///
    /// # Errors
    ///
    /// [NoJudge::NameTaken] for one at work, which says itself that it finished.
    pub fn let_judge_go(&self, (run, track): (RunId, TrackId), name: &str) -> Result<bool, StoreError> {
        if let Some(store) = self.inner.unsaved_store(run) {
            return store.let_judge_go((run, track), name);
        }
        self.inner.project.inner().let_judge_go((run, track), name)
    }

    fn judge(&self, at: (RunId, TrackId), name: &str, clock: Option<ClockKey>) -> Result<Judge, StoreError> {
        let (run, track) = at;
        if let Some(store) = self.inner.unsaved_store(run) {
            return store.judge(at, name, clock);
        }
        if self.inner.with_run_state(run, |r| r.tracks.contains(&track)) != Some(true) {
            return Err(StoreError::Runs(RunRefused::NoTrack { run, track }));
        }
        let clocks = match clock {
            None => None,
            Some(clock) => {
                let own = self.inner.track_clock(run, track);
                let own = own.ok_or(StoreError::Runs(RunRefused::UnknownClock { run, track }))?;
                self.inner.clock_graph()?.route_for(run, clock, own).map_err(StoreError::NoRoute)?;
                (clock != own).then_some((clock, own))
            }
        };
        let (handle, mark) = self.inner.project.inner().add_judge(at, name)?;
        Ok(Judge {
            store: Arc::downgrade(&self.inner).into(),
            at,
            name: name.to_owned(),
            handle,
            clocks,
            mark,
            makes: Vec::new(),
        })
    }

    /// Keep a stretch of track `track` of run `run` past the window of its keep rule, its late items too, by `actor` or the
    /// store's own for None. It may reach past what is recorded.
    ///
    /// What was gone already is told, and counted by an entry ([NotKeptWhy::Gone]); with nothing left of it no stretch is kept.
    ///
    /// # Errors
    ///
    /// Refused by the model for a run with as many stretches as it may have, each with data.
    pub fn keep(&self, actor: Option<Actor>, (run, track): (RunId, TrackId), ask: KeepAsk) -> Result<Kept, StoreError> {
        self.inner.keep(actor, (run, track), ask)
    }

    /// What track `track` of run `run` holds now, and for what; None for one in no chain of its own in memory, whose rule lets
    /// nothing go. Late items are in the backfill run, which has its own.
    pub fn keep_now(&self, (run, track): (RunId, TrackId)) -> Option<KeepNow> {
        if let Some(store) = self.inner.unsaved_store(run) {
            let now = store.keep_now((run, track))?;
            // the reader of a decoder is asked of this store
            return Some(KeepNow { around: self.inner.around_now((run, track)), ..now });
        }
        let unjudged = self.inner.with_run_state(run, |r| {
            let holes = r.keep.holes.get(&track).into_iter().flat_map(|h| h.iter());
            let unjudged = holes.filter(|h| matches!(h.why, DropWhyOwned::Unjudged(_)));
            unjudged.map(|h| h.gone.bytes.get()).sum()
        })?;
        let now = self.inner.project.inner().keep_now((run, track))?;
        let around = self.inner.around_now((run, track));
        Some(KeepNow { unjudged: Bytes::new(unjudged), around, ..now })
    }

    /// What a person is to be told of judges that are behind, since the last call, oldest first: when half of what may wait for
    /// them does, and when the oldest goes unseen or the run stops. Each is said once, until the judges caught up. Subscriptions
    /// hear of it.
    pub fn take_judge_notices(&self) -> Vec<JudgeNotice> {
        let mut all = self.inner.project.inner().take_judge_notices();
        for run in self.unsaved_runs() {
            if let Some(store) = self.inner.unsaved_store(run) {
                all.extend(store.take_judge_notices());
            }
        }
        all
    }
}

impl Inner {
    /// [Store::keep].
    pub(crate) fn keep(&self, actor: Option<Actor>, (run, track): (RunId, TrackId), ask: KeepAsk) -> Result<Kept, StoreError> {
        if let Some(store) = self.unsaved_store(run) {
            return store.inner.keep(actor, (run, track), ask);
        }
        let KeepAsk { span, by, item, why } = ask;
        let of_it = |h: &KeepHole| h.span.overlaps(span);
        let gone = || -> Vec<KeepHole> { self.dropped_by_rules(run, track).into_iter().filter(of_it).collect() };
        let call = |mut call| {
            let names = self.save_call(&mut call)?;
            let at = self.project.call_unless(actor, call, names.as_deref(), |_| Ok(()))?;
            self.raise();
            Ok::<_, StoreError>(at)
        };
        let is_gone = is_covered(span, &gone()) && !self.project.inner().holds_late((run, track), span);
        let entry = if is_gone {
            None
        } else {
            let spans = vec![KeptSpan { track, span }];
            Some(call(CallOwned::KeptStretch(KeptStretchOwned {
                run,
                spans,
                by: by.clone(),
                item,
                why,
                instead_of: None,
            }))?)
        };
        // asked once more: a piece may have gone before the entry, none goes after it
        let gone = gone();
        let lost = gone.iter().filter_map(|h| h.span.intersect(span)).reduce(|a, b| a.hull(b));
        if let Some(span) = lost {
            call(CallOwned::NotKept(NotKeptOwned { run, track, by, why: NotKeptWhy::Gone, count: 1, span }))?;
        }
        Ok(Kept { entry, gone })
    }
}

/// Whether `holes` leave no tick of `span`.
fn is_covered(span: TickSpan, holes: &[KeepHole]) -> bool {
    let mut spans: Vec<TickSpan> = holes.iter().map(|h| h.span).collect();
    spans.sort_by_key(|s| s.start());
    let reached = spans.iter().fold(span.start(), |at, s| if s.start() <= at { at.max(s.end()) } else { at });
    reached >= span.end() && !spans.is_empty()
}
