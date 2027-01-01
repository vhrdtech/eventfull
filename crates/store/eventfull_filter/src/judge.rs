//! Which items of an events track pass a filter, for a lane to dim the others (TL-387): judged where they lie, without a
//! run of a result.
//!
//! This judges the items of a track of events. A judge of a sampled series, by a condition on its numbers, gives
//! [SpanMatches](eventfull_matches::SpanMatches) instead and is a type of its own beside this one.

use std::collections::BTreeMap;
use std::ops::Range;

use eventfull_core::{RunId, TrackId};
use eventfull_field::{Field, FilterOwned};
use eventfull_follow::InputError;
use eventfull_matches::{ItemMatches, ItemMatchesBuilder, JudgeError};
use eventfull_store::{EventReads, HeldRun, RunSnapshot, Store, StoreError};
use eventfull_time::{Tick, TickSpan};
use ww_self::signature::Resolve;
use ww_tape::TrackKindOwned;

use crate::{Error, SettingsError};

/// The most items one [step](Judge::step) judges: a stop between two steps comes soon after it is asked for.
pub const STEP_ITEMS_MAX: u64 = 1 << 16;

/// Judges the items of one events track of one run by a [FilterOwned], a piece at a time, for a lane's filter.
///
/// It runs on a worker's thread: [Self::step] until nothing is left ([Step::left]), then wait for the store to change
/// ([Store::subscribe]) and go on; a run still written is never done, so a loop until [Step::is_done] alone would spin.
/// After any step [Self::snapshot] is what the lane is lent.
///
/// ```no_run
/// # use std::time::Duration;
/// # use eventfull_filter::{Error, Judge};
/// # use eventfull_matches::ItemMatches;
/// # use eventfull_store::Store;
/// fn follow(store: &Store, judge: &mut Judge, lend: impl Fn(ItemMatches)) -> Result<(), Error> {
///     // before the first step: what is written while it judges is a change
///     let mut changes = store.subscribe();
///     loop {
///         let step = judge.step(store)?;
///         lend(judge.snapshot());
///         if step.is_done() {
///             return Ok(());
///         }
///         if step.left == 0 {
///             // woken by a push, a close or a put; the time only bounds how long a stop waits
///             while changes.wait(Duration::from_secs(1)).is_empty() {}
///         }
///     }
/// }
/// ```
///
/// - What it said of an item whose number changes no more stands
///   ([stable_items](eventfull_store::TrackSnapshot::stable_items)). The newest ones of a run written now, where a late
///   item may still come between, are judged again as it grows, and the result says where they start
///   ([ItemMatchesBuilder::judge_open]).
/// - An item without the field, of another variant of an enum, does not match. One that does not read, or lies in a
///   damaged chunk, does not match either and is counted ([Tally::unread](eventfull_matches::Tally::unread)).
/// - The states of a state track are numbered by tick. Where a put or a trim moved their numbers it begins anew by itself.
/// - What came later than the reorder window went to the run's backfill run. That is another run with numbers of its own:
///   this does not judge it, a second judge does, by the run's id. It is the
///   [backfill](eventfull_store::RunSnapshot::backfill) of the run in [Store::snapshot] while written, and that of
///   [Store::read_relations] once closed. A lane takes both results and counts them together; without the second its late
///   items show as not judged.
pub struct Judge {
    run: RunId,
    track: TrackId,
    filter: FilterOwned,
    field: Field,
    /// Whether the items are states, numbered by tick
    is_state: bool,
    built: ItemMatchesBuilder,
    /// What is judged before the rest
    first: Option<TickSpan>,
    /// The files of a run nobody writes any more
    closed: Option<HeldRun>,
}

/// What a [step](Judge::step) did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// Items judged by it, [STEP_ITEMS_MAX] at most.
    pub judged: u64,
    /// Sealed or otherwise final items the run holds now that are not judged yet. With 0 the open ones are judged too,
    /// and there is nothing to do until the store changes.
    pub left: u64,
    /// Whether the run is still written: without it and with nothing left the judge is done.
    pub is_live: bool,
}

impl Step {
    /// Whether every item of the run is judged and no more can come: only once the run is closed, never of a live one.
    pub fn is_done(&self) -> bool {
        self.left == 0 && !self.is_live
    }
}

impl Judge {
    /// A judge of `track` of run `run` of `store` by `filter`, nothing judged yet.
    ///
    /// The field is read by the bundle of the item type the run holds; `resolve` finds the definitions it leaves out,
    /// as for a [Producer](crate::Producer).
    ///
    /// # Errors
    ///
    /// A filter out of its ranges, a track that is not an events track of the run, a field its items do not have, or
    /// the store's.
    pub fn new(store: &Store, (run, track): (RunId, TrackId), filter: FilterOwned, resolve: Resolve<'_, '_>) -> Result<Self, Error> {
        filter.check().map_err(|e| Error::Settings(SettingsError::Filter(e)))?;
        let described = store.described(run)?;
        let def = described.track_by_id(track).ok_or(Error::Input(InputError::NoTrack))?;
        if !matches!(def.kind, TrackKindOwned::Events(_)) {
            return Err(Error::Input(InputError::NotEvents));
        }
        let field = Field::new(def, &described.bundles, &filter.field, resolve).map_err(Error::Field)?;
        Ok(Self {
            run,
            track,
            filter,
            field,
            is_state: def.repeat.state().is_some(),
            built: ItemMatchesBuilder::new(),
            first: None,
            closed: None,
        })
    }

    /// The run it judges.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// Judges the items that start in `span` before the others, on the run's own clock of the track: the window in
    /// sight. A later call takes the place of an earlier one.
    pub fn look_first(&mut self, span: TickSpan) {
        self.first = Some(span);
    }

    /// What is judged so far. It costs a few bytes.
    pub fn snapshot(&mut self) -> ItemMatches {
        self.built.snapshot()
    }

    /// Judges the next items: those of [Self::look_first], then the others from the first on.
    ///
    /// # Errors
    ///
    /// The store's when it does not read; the next step tries again. A damaged chunk is no error.
    pub fn step(&mut self, store: &Store) -> Result<Step, Error> {
        let live = live_run(store.snapshot()?.runs, self.run);
        if let Some(track) = live.as_ref().and_then(|r| r.tracks.get(&self.track)) {
            let reads = track.reads(std::sync::Arc::clone(store.cache()))?;
            self.closed = None;
            // a state is never final by its number: its start tells whether the number moved
            if self.is_state {
                return self.judge(&reads, reads.end_ordinal(), true);
            }
            let end = track.stable_items();
            let mut step = self.judge(&reads, end, true)?;
            if step.left == 0 {
                step.judged += self.judge_open(&reads, end..reads.end_ordinal())?;
            }
            return Ok(step);
        }
        let held = match self.closed.take() {
            Some(held) => held,
            None => store.read_run(self.run)?,
        };
        let step = held.chain_of(self.track).event_reads(self.track).map_err(Error::Store).and_then(|reads| {
            let end = reads.end_ordinal();
            self.judge(&reads, end, live.is_some())
        });
        let step = step?;
        // read anew where it may have grown since: written elsewhere, or resumed and closed again
        self.closed = (step.left > 0 && !step.is_live).then_some(held);
        Ok(step)
    }

    /// Judges the next of the items of `reads` before `end`.
    fn judge(&mut self, reads: &EventReads<'_>, end: u64, is_live: bool) -> Result<Step, Error> {
        let start_of = |o: u64| reads.start(o).ok().flatten().map(Tick);
        if self.is_state && self.built.snapshot().is_numbered_as(start_of) == Some(false) {
            self.built = ItemMatchesBuilder::new();
        }
        let from = reads.first_ordinal().unwrap_or(end).min(end);
        let done = self.built.snapshot();
        let done = done.settled().cloned().unwrap_or(done);
        let left = |m: &ItemMatches| (end - from).saturating_sub(m.count(&(from..end)).judged);
        let Some(piece) = self.next_piece(&done, reads, from..end)? else {
            return Ok(Step { judged: 0, left: 0, is_live });
        };
        let (matches, unread) = self.read(reads, piece.clone())?;
        let judged = piece.end - piece.start;
        let taken = if self.is_state {
            self.built.judge_states(piece, (matches, unread), start_of)
        } else {
            self.built.judge_unread(piece, matches, unread)
        };
        match taken {
            Ok(()) => Ok(Step { judged, left: left(&self.built.snapshot()), is_live }),
            // the numbers moved while it read: anew at the next step
            Err(JudgeError::Renumbered) => {
                self.built = ItemMatchesBuilder::new();
                Ok(Step { judged: 0, left: end - from, is_live })
            }
            Err(e) => Err(Error::Judge(e)),
        }
    }

    /// Judges the open items `open`, whose numbers may change, unless they are the ones it judged last; answers how many.
    fn judge_open(&mut self, reads: &EventReads<'_>, open: Range<u64>) -> Result<u64, Error> {
        let start_of = |o: u64| reads.start(o).ok().flatten().map(Tick);
        let held = self.built.snapshot();
        let judged = held.count(&(open.start..u64::MAX)).judged;
        if judged == open.end - open.start && held.is_numbered_as(start_of) != Some(false) {
            return Ok(0);
        }
        let named = self.read(reads, open.clone())?;
        let items = open.end - open.start;
        self.built.judge_open(open, named, start_of).map_err(Error::Judge)?;
        Ok(items)
    }

    /// The next items of `held` that `done` does not hold: of the span looked at first, else from the first on.
    fn next_piece(&self, done: &ItemMatches, reads: &EventReads<'_>, held: Range<u64>) -> Result<Option<Range<u64>>, Error> {
        let mut stretches = [None, Some(held.clone())];
        if let ([first, _], Some(span)) = (&mut stretches, self.first) {
            let from = reads.lower_bound(span.start().0)?.max(held.start);
            let to = reads.lower_bound(span.end().0)?.min(held.end);
            *first = (from < to).then_some(from..to);
        }
        Ok(stretches.into_iter().flatten().find_map(|within| {
            let start = not_judged_from(done, &within)?;
            let cut = start.saturating_add(STEP_ITEMS_MAX).min(within.end);
            // up to what is judged already
            let is_open = |o: u64| done.count(&(start..o)).judged == 0;
            Some(start..last_where(start + 1..cut, is_open))
        }))
    }

    /// The items of `piece` that match, and those that do not read.
    fn read(&self, reads: &EventReads<'_>, piece: Range<u64>) -> Result<(Vec<u64>, Vec<u64>), Error> {
        let (mut matches, mut unread) = (Vec::new(), Vec::new());
        let mut next = piece.start;
        let mut sort = |o: u64, passes: Option<bool>| match passes {
            Some(true) => matches.push(o),
            Some(false) => {}
            None => unread.push(o),
        };
        for item in reads.iter_items(piece.clone()) {
            match item {
                Ok(item) => {
                    // no chunk holds those between
                    (next..item.ordinal).for_each(|o| sort(o, None));
                    next = item.ordinal + 1;
                    sort(item.ordinal, self.passes(&item.payload));
                }
                Err(e) if is_damage(&e) => break,
                Err(e) => return Err(e.into()),
            }
        }
        // past a damaged chunk, one by one
        for o in next..piece.end {
            match reads.with_payload(o, |p| self.passes(p)) {
                Ok(passes) => sort(o, passes.flatten()),
                Err(e) if is_damage(&e) => sort(o, None),
                Err(e) => return Err(e.into()),
            }
        }
        Ok((matches, unread))
    }

    fn passes(&self, payload: &[u8]) -> Option<bool> {
        self.filter.passes_reading(self.field.read(payload))
    }
}

/// Run `run` of the live ones `runs`, or of their backfill runs.
fn live_run(mut runs: BTreeMap<RunId, RunSnapshot>, run: RunId) -> Option<RunSnapshot> {
    let backfill = |r: RunSnapshot| r.backfill.map(|b| *b).filter(|b| b.run == run);
    runs.remove(&run).or_else(|| runs.into_values().find_map(backfill))
}

/// Whether what a read asked for is damaged for good, not only out of reach now.
fn is_damage(e: &StoreError) -> bool {
    matches!(e, StoreError::Damaged(_) | StoreError::Block(_) | StoreError::Codec(_))
}

/// The first ordinal of `within` that `done` did not judge.
fn not_judged_from(done: &ItemMatches, within: &Range<u64>) -> Option<u64> {
    let is_judged = |o: u64| done.count(&(within.start..o)).judged == o - within.start;
    let judged_to = last_where(within.clone(), is_judged);
    (judged_to < within.end).then_some(judged_to)
}

/// The last ordinal of `range`, its end among them, that `holds` for, which holds for its start and then up to some
/// ordinal.
fn last_where(range: Range<u64>, holds: impl Fn(u64) -> bool) -> u64 {
    let (mut low, mut high) = (range.start, range.end.max(range.start));
    while low < high {
        let middle = high - (high - low) / 2;
        if holds(middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    low
}
