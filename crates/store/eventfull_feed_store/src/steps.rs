//! What tracks of a store's runs give one after the other, before anything is cut into blocks.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_core::{RunId, StoreNote, TrackId};
use eventfull_feed::{CutError, EventItems, LevelsBatch, News, SampleFlags, SampleValues, TrackForm, TrackShape, Wrong};
use eventfull_feed_api::{Bad, EndOwned, Gap, GapCause, HowOwned, Late, Mark, Next, REASON_MAX};
use eventfull_store::{
    BankHeld, CursorHeld, CursorItems, OpenChunk, OpenItems, OpenSeries, Pressure, RunCursor, RunEnd, Store, StoreError,
};
use eventfull_time::Tick;
use ww_tape::samples::Scalar;
use ww_tape::{ItemNum, SeriesGrid, TrackKindOwned, TrackNum};

use crate::banks::Bank;
use crate::define::{Definer, Whose};
use crate::notes::Notes;
use crate::numbering::CopiedRun;
use crate::source::{SourceError, StoreTrack};

/// One thing that tracks of a store give.
pub(crate) enum Step {
    /// A definition: one of ww_tape's `Describe` records.
    Define(Arc<[u8]>),
    /// The items of a sealed chunk from `from` up to `next_item`. The chunk is as the store holds it, not checked, and
    /// may begin before `from`.
    Chunk {
        form: Arc<TrackForm>,
        from: ItemNum,
        next_item: ItemNum,
        bytes: Arc<[u8]>,
    },
    /// Events that no chunk holds yet.
    Events {
        form: Arc<TrackForm>,
        first_item: ItemNum,
        items: EventItems,
    },
    /// Samples that no chunk holds yet.
    Samples {
        form: Arc<TrackForm>,
        first_item: ItemNum,
        grid: SeriesGrid,
        values: SampleValues,
        /// Those of `values`, counted from the first of them
        flags: SampleFlags,
    },
    /// A sealed chunk of a bank, from tick `from` to its end at `to`, as the store holds it and not checked. Its first change
    /// from there on is number `first_item` for the other side.
    LevelsChunk {
        form: Arc<TrackForm>,
        first_item: ItemNum,
        from: Tick,
        to: Tick,
        bytes: Arc<[u8]>,
    },
    /// What a bank does that no chunk holds yet.
    Levels { form: Arc<TrackForm>, batch: LevelsBatch },
    /// Items that do not come.
    Gap(Gap),
    /// A track is complete up to a time.
    Mark(Mark),
    /// Items came too late for a track.
    Late(Late),
    /// A track has ended.
    End(EndOwned),
}

/// Goes through tracks of a store's runs: definitions first, then each track's items in order, and what is said of
/// them. Dropping it ends its cursors.
pub(crate) struct Steps {
    store: Arc<Store>,
    definer: Definer,
    runs: Vec<Run>,
    /// The banks of digital signals, each read on its own
    banks: Vec<Bank>,
    /// The run or the bank to look at first, so that none waits for another
    turn: usize,
    ready: VecDeque<Step>,
    delay_max: Duration,
    /// Where the tick of each mark is noted with the number of the item that comes next
    notes: Option<Notes>,
    /// An error ended it: what it was about is not given again
    failed: bool,
}

/// Tracks of one run, each once.
struct Run {
    cursor: RunCursor,
    /// What the feed calls them
    named: Vec<StoreTrack>,
    /// How many definitions the run had when they were given last; None when it is to be asked
    defined: Option<u64>,
    tracks: BTreeMap<TrackId, Track>,
    /// The tracks whose numbers in the feed are those of the run they came from; None where none is
    copied: Option<CopiedRun>,
    /// Since when a mark or a late count of a track waits that no step gave
    unsaid: Option<Duration>,
}

/// What the store gave: items of a run, or what comes next of a bank, by its place in the steps.
enum Held {
    Items(usize, CursorItems),
    Levels(usize, BankHeld),
}

struct Track {
    form: Arc<TrackForm>,
    /// The first item in the numbers of the feed that can go
    start: ItemNum,
    /// The last mark said since the beginning
    mark: Option<Tick>,
    /// The last late count said since the beginning
    late: u64,
    ended: bool,
    /// The item after the last one given, in the numbers of the run
    next: u64,
    /// The same in the numbers of the feed
    next_in_feed: ItemNum,
    /// None while no item of it lies open
    waits: Option<Wait>,
    /// Its open items have waited long enough: they are taken until it has given some
    owes: bool,
}

/// How long the item that a track gives next lies open.
#[derive(Debug, Clone, Copy)]
struct Wait {
    since: Duration,
    /// Up to where the items lay open then. One after them came later.
    seen: u64,
}

impl Steps {
    /// Starts at the positions of `go_on`; a track not named there at its first item. Open items, marks without a block
    /// and late counts wait for others no longer than `delay_max`, open items also no longer than `pressure` allows.
    /// Takes `definer`, which [into_definer](Self::into_definer) gives back.
    ///
    /// Refused are a track that the store made for itself, as an origin map, which means something in its own store
    /// only, a track of a backfill run, whose items come in no order, and a position before the first item of a track:
    /// nobody attached those items.
    ///
    /// Positions and steps have the numbers of the feed: for a track of a copy, those of the run that numbered it first.
    pub(crate) fn begin(
        definer: &mut Definer,
        store: &Arc<Store>,
        tracks: &[StoreTrack],
        pressure: Pressure,
        go_on: &[Next],
        (delay_max, notes): (Duration, Option<Notes>),
    ) -> Result<Self, SourceError> {
        definer.begin_again();
        let mut ready = VecDeque::new();
        let mut runs = Vec::new();
        let mut banks = Vec::new();
        let asked = go_on;
        let go_on: BTreeMap<_, _> = go_on.iter().map(|n| (n.track, n.item)).collect();
        for (run, tracks) in by_run(tracks) {
            let own = store.own_tracks(run).map_err(SourceError::Store)?;
            if let Some(track) = tracks.iter().find(|t| own.contains(&t.id)) {
                return Err(SourceError::NoTrack(*track));
            }
            let described = store.described(run).map_err(SourceError::Store)?;
            let backfill = described.notes.iter().any(|note| matches!(note, StoreNote::Backfill { .. }));
            if let Some(track) = tracks.first().filter(|_| backfill) {
                return Err(SourceError::Backfill(*track));
            }
            if let Some(track) = tracks.iter().find(|t| described.track_by_id(t.id).is_none()) {
                return Err(SourceError::NoTrack(*track));
            }
            // one that was told to go under the numbers of its run stays so
            let is_bank = |t: &StoreTrack| described.track_by_id(t.id).is_some_and(|d| matches!(d.kind, TrackKindOwned::Levels(_)));
            let copies = tracks.iter().filter(|t| !is_bank(t) && definer.told(t) != Some(Whose::Run));
            let ids = copies.map(|t| t.id);
            let mut copied = CopiedRun::read(store, run, ids, &described)?;
            let mut starts = BTreeMap::new();
            for track in &tracks {
                let whose = definer.told(track).unwrap_or_else(|| copied.as_ref().and_then(|c| c.numbering(track.id)).into());
                definer.tell(track, whose);
                let numbering = whose.source();
                starts.insert(track.id, numbering.map_or(ItemNum::ZERO, |n| n.start));
            }
            let mut forms = BTreeMap::new();
            for defined in definer.tracks(run, &tracks, &described)? {
                ready.extend(defined.records.into_iter().map(Step::Define));
                let form = TrackForm::read(&defined.track).map_err(SourceError::Form)?;
                let form = Arc::new(form);
                if let Some(track) = tracks.iter().find(|t| t.id == defined.id && is_bank(t)) {
                    let asked = asked.iter().find(|next| next.track == track.number);
                    banks.push(Bank::begin(store, (*track, form), asked, pressure)?);
                    continue;
                }
                let start = starts.get(&defined.id).copied().unwrap_or(ItemNum::ZERO);
                forms.insert(
                    defined.id,
                    Track {
                        form,
                        start,
                        mark: None,
                        late: 0,
                        ended: false,
                        next: 0,
                        next_in_feed: ItemNum::ZERO,
                        waits: None,
                        owes: false,
                    },
                );
            }
            let tracks: Vec<StoreTrack> = tracks.iter().filter(|t| !is_bank(t)).copied().collect();
            if tracks.is_empty() {
                continue;
            }
            let cursor = open(store, (run, &tracks), pressure, &go_on, (&mut forms, copied.as_mut()))?;
            runs.push(Run {
                cursor,
                named: tracks,
                defined: None,
                tracks: forms,
                copied,
                unsaid: None,
            });
        }
        for run in &mut runs {
            run.say_all(&mut ready, notes.as_ref());
        }
        Ok(Self {
            store: Arc::clone(store),
            definer: std::mem::take(definer),
            runs,
            banks,
            turn: 0,
            ready,
            delay_max,
            notes,
            failed: false,
        })
    }

    /// The form of bank `track`; None for a track that is no bank.
    pub(crate) fn bank_form(&self, track: TrackNum) -> Option<&Arc<TrackForm>> {
        self.banks.iter().find(|b| b.track.number == track).map(|b| &b.form)
    }

    /// Of the chunk or the levels of bank `track` given last, the changes before `next_item` went out, and all of it where
    /// `is_whole`. It is said before the next step is asked for.
    pub(crate) fn levels_went(&mut self, track: TrackNum, next_item: ItemNum, is_whole: bool) {
        if let Some(bank) = self.banks.iter_mut().find(|b| b.track.number == track) {
            bank.went(next_item, is_whole);
        }
    }

    /// What numbers the clocks and the items.
    pub(crate) fn definer(&mut self) -> &mut Definer {
        &mut self.definer
    }

    /// Ends the cursors and gives back what numbers the clocks, for the next beginning.
    pub(crate) fn into_definer(self) -> Definer {
        self.definer
    }

    /// The next step; None once every track has ended. Pending wakes the task when there is more, except for what only
    /// waits for [wake_at](Self::wake_at). After an error, [SourceError::Stopped] and no step more.
    pub(crate) fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Step>, SourceError>> {
        if self.failed {
            return Poll::Ready(Err(SourceError::Stopped));
        }
        let step = self.poll_step(cx, now);
        self.failed = matches!(step, Poll::Ready(Err(_)));
        step
    }

    /// Nothing more comes: a step given could not be used, and those after it would hide that.
    pub(crate) fn stop(&mut self) {
        self.failed = true;
    }

    fn poll_step(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Step>, SourceError>> {
        loop {
            if let Some(step) = self.ready.pop_front() {
                return Poll::Ready(Ok(Some(step)));
            }
            for run in &mut self.runs {
                run.end_waits(now, self.delay_max, (&mut self.ready, self.notes.as_ref()));
            }
            if !self.ready.is_empty() {
                continue;
            }
            let polled = self.poll_runs(cx, now);
            // before the items: they may be the last of their track
            self.define()?;
            match polled {
                Poll::Ready(Ok(Some(held))) => {
                    self.give(held)?;
                    self.wait(now)?;
                }
                Poll::Ready(Ok(None)) if self.ready.is_empty() => return Poll::Ready(Ok(None)),
                Poll::Ready(Ok(None)) => {}
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => {
                    self.wait(now)?;
                    if self.ready.is_empty() && self.wake_at().is_none_or(|at| at > now) {
                        return Poll::Pending;
                    }
                }
            }
        }
    }

    /// When to poll again though no task is woken: something has then waited long enough.
    pub(crate) fn wake_at(&self) -> Option<Duration> {
        let banks = self.banks.iter().filter_map(Bank::waits_since);
        let since = self.runs.iter().filter_map(Run::waits_since).chain(banks).min()?;
        Some(since.saturating_add(self.delay_max))
    }

    /// Notes since when something waits.
    fn wait(&mut self, now: Duration) -> Result<(), SourceError> {
        self.runs.iter_mut().try_for_each(|run| run.wait(now)).map_err(SourceError::Store)
    }

    /// Makes ready what the runs define since they were asked last: a clock, a map or a type that came later, or a map in
    /// place of one given before.
    fn define(&mut self) -> Result<(), SourceError> {
        for run in &mut self.runs {
            // counted before the definitions are read, so what comes between is asked for again
            let count = run.cursor.definitions();
            if run.defined == Some(count) {
                continue;
            }
            let described = self.store.described(run.cursor.run()).map_err(SourceError::Store)?;
            for defined in self.definer.tracks(run.cursor.run(), &run.named, &described)? {
                self.ready.extend(defined.records.into_iter().map(Step::Define));
            }
            run.defined = Some(count);
        }
        for bank in &mut self.banks {
            let count = bank.definitions();
            if bank.defined == Some(count) {
                continue;
            }
            let described = self.store.described(bank.track.run).map_err(SourceError::Store)?;
            for defined in self.definer.tracks(bank.track.run, &[bank.track], &described)? {
                self.ready.extend(defined.records.into_iter().map(Step::Define));
            }
            bank.defined = Some(count);
        }
        Ok(())
    }

    /// What comes next of any run or bank; None once every one has ended.
    fn poll_runs(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Held>, SourceError>> {
        let count = self.runs.len() + self.banks.len();
        let mut ended = 0;
        for i in 0..count {
            let at = (self.turn + i) % count;
            let polled = if let Some(run) = self.runs.get_mut(at) {
                run.poll_next(cx)
                    .map_ok(|items| items.map(|items| Held::Items(at, items)))
                    .map_err(SourceError::Store)
            } else {
                let at = at - self.runs.len();
                let bank = self.banks.get_mut(at).expect("a bank below the count");
                let polled = bank.poll_next(cx, now, self.delay_max);
                polled.map_ok(|held| held.map(|held| Held::Levels(at, held)))
            };
            match polled {
                Poll::Ready(Ok(Some(held))) => {
                    self.turn = (at + 1) % count;
                    return Poll::Ready(Ok(Some(held)));
                }
                Poll::Ready(Ok(None)) => ended += 1,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => {}
            }
        }
        if ended == count { Poll::Ready(Ok(None)) } else { Poll::Pending }
    }

    /// Makes what the store gave ready, with what is said once it is given.
    fn give(&mut self, given: Held) -> Result<(), SourceError> {
        let (at, items) = match given {
            Held::Items(at, items) => (at, items),
            Held::Levels(at, held) => {
                let bank = self.banks.get_mut(at).expect("a bank that gave something");
                self.ready.push_back(bank.step(held));
                return Ok(());
            }
        };
        let run = self.runs.get_mut(at).expect("a run that gave items");
        let track = run.tracks.get_mut(&items.track).expect("each track of the cursor is one of the run");
        let id = items.track;
        let copied = run.copied.as_mut().filter(|c| c.has(id));
        let named = (id, track.form.number);
        track.next = items.items.end;
        track.owes = false;
        let left_out = match &items.what {
            CursorHeld::Skipped => Some(GapCause::FellBehind),
            CursorHeld::Dropped => Some(GapCause::MemoryLimit),
            CursorHeld::Pruned => Some(GapCause::Removed),
            CursorHeld::Missing => Some(GapCause::Damaged),
            CursorHeld::End | CursorHeld::Chunk(_) | CursorHeld::Events(_) | CursorHeld::Samples(_) => None,
        };
        if let Some(cause) = left_out {
            let gaps = match copied {
                Some(copied) => copied.leave_out(&self.store, named, &items.items, cause)?,
                None => vec![Gap {
                    track: track.form.number,
                    first_item: ItemNum::new(items.items.start),
                    items: items.items.end - items.items.start,
                    cause,
                }],
            };
            track.next_in_feed = after_gaps(&gaps).unwrap_or(track.next_in_feed);
            self.ready.extend(gaps.into_iter().map(Step::Gap));
        } else {
            let (gaps, first_item) = match copied {
                Some(copied) => copied.place(&self.store, named, &items.items)?,
                None => (vec![], ItemNum::new(items.items.start)),
            };
            let count = items.items.end.saturating_sub(items.items.start);
            track.next_in_feed = first_item.checked_add(count).ok_or(SourceError::Cut(CutError::ItemsOverflow(track.form.number)))?;
            self.ready.extend(gaps.into_iter().map(Step::Gap));
            if matches!(items.what, CursorHeld::End) {
                // a mark or a count after the end would be refused
                track.say(&run.cursor, id, (&mut self.ready, self.notes.as_ref()));
                track.ended = true;
                let how = how(run.cursor.end());
                self.ready.push_back(Step::End(EndOwned { track: track.form.number, items: first_item, how }));
                return Ok(());
            }
            self.ready.push_back(held(&track.form, items, first_item)?);
        }
        // the others are said once they have waited: with many tracks each block would bring a mark of all
        track.say(&run.cursor, id, (&mut self.ready, self.notes.as_ref()));
        Ok(())
    }
}

/// The item after the last of `gaps`, which are in order; None without one.
fn after_gaps(gaps: &[Gap]) -> Option<ItemNum> {
    gaps.last().and_then(|gap| gap.first_item.checked_add(gap.items))
}

/// A cursor over `tracks` of `run` from where each goes on: at its position in `go_on`, else at its first item. Notes that
/// in `of`, what is known of each, and in `copied`, the tracks that have the numbers of a feed.
fn open(
    store: &Arc<Store>,
    (run, tracks): (RunId, &[StoreTrack]),
    pressure: Pressure,
    go_on: &BTreeMap<TrackNum, ItemNum>,
    (of, mut copied): (&mut BTreeMap<TrackId, Track>, Option<&mut CopiedRun>),
) -> Result<RunCursor, SourceError> {
    let mut from: Vec<(TrackId, u64)> = Vec::new();
    for track in tracks {
        let of = of.get_mut(&track.id).ok_or(SourceError::NoTrack(*track))?;
        of.start = of.start.max(track.first_item);
        let asked = go_on.get(&track.number).copied().unwrap_or(of.start);
        // one before the start is refused below, where the cursor says up to where it could be
        let from_item = asked.max(of.start);
        of.next_in_feed = from_item;
        of.next = match copied.as_deref_mut().filter(|c| c.has(track.id)) {
            Some(copied) => {
                let there = of.start..copied.known_end(track.id).unwrap_or(of.start);
                let next = copied.go_on(track.id, from_item);
                next.ok_or(SourceError::Position { track: *track, asked, there })?
            }
            None => from_item.get(),
        };
        from.push((track.id, of.next));
    }
    let cursor = RunCursor::new(Arc::clone(store), run, &from, pressure).map_err(SourceError::Store)?;
    for track in tracks {
        let there = cursor.final_items(track.id).map_err(SourceError::Store)?.unwrap_or_default();
        let of = of.get(&track.id).ok_or(SourceError::NoTrack(*track))?;
        let asked = go_on.get(&track.number).copied().unwrap_or(of.start);
        if asked < of.start || of.next > there {
            let copied = copied.as_deref().filter(|c| c.has(track.id));
            let end = copied.map_or(Some(there), |c| c.feed_item(track.id, there));
            // a number past the last one there can be is of no item
            let there = of.start..ItemNum::new(end.unwrap_or(u64::MAX));
            return Err(SourceError::Position { track: *track, asked, there });
        }
    }
    Ok(cursor)
}

/// `items`, which the store holds, as a step, the first of them under number `first_item` in the feed.
fn held(form: &Arc<TrackForm>, items: CursorItems, first_item: ItemNum) -> Result<Step, SourceError> {
    let form = Arc::clone(form);
    let from = items.items.start;
    let by = first_item.get().checked_sub(from).ok_or(SourceError::Cut(CutError::ItemsOverflow(form.number)))?;
    Ok(match items.what {
        CursorHeld::Chunk(bytes) if by == 0 => Step::Chunk {
            form,
            from: first_item,
            next_item: ItemNum::new(items.items.end),
            bytes,
        },
        CursorHeld::Chunk(bytes) => moved(form, &items.items, first_item, &bytes)?,
        CursorHeld::Events(open) => Step::Events { form, first_item, items: events(open) },
        CursorHeld::Samples(open) => {
            let flags = sample_flags(&open, &items.items);
            let values = samples(&open, &form, items.items)?;
            let grid = move_grid(open.grid(), by, &form)?;
            Step::Samples { form, first_item, grid, values, flags }
        }
        CursorHeld::End | CursorHeld::Skipped | CursorHeld::Dropped | CursorHeld::Pruned | CursorHeld::Missing => {
            unreachable!("they hold no items, and were given before")
        }
    })
}

/// The items `items` of a sealed chunk, whose numbers in the feed are others, from `first_item` on; a gap where the chunk
/// does not read.
fn moved(form: Arc<TrackForm>, items: &Range<u64>, first_item: ItemNum, bytes: &[u8]) -> Result<Step, SourceError> {
    let count = items.end - items.start;
    let is_all = |len: usize| u64::try_from(len).is_ok_and(|len| len == count);
    let cause = match News::of_chunk(&form, ItemNum::new(items.start), bytes) {
        Ok(News::Events(batch)) if is_all(batch.items.len()) => {
            return Ok(Step::Events { form, first_item, items: batch.items });
        }
        Ok(News::Samples(batch)) if is_all(batch.len()) => {
            let grid = move_grid(batch.grid, first_item.get() - items.start, &form)?;
            return Ok(Step::Samples { form, first_item, grid, values: batch.values, flags: batch.flags });
        }
        Err(Wrong::Frame(Bad::TooLarge { .. })) => GapCause::TooLarge,
        Ok(_) | Err(_) => GapCause::Damaged,
    };
    Ok(Step::Gap(Gap { track: form.number, first_item, items: count, cause }))
}

/// `grid` for samples whose numbers are `by` higher: each keeps its tick.
fn move_grid(grid: SeriesGrid, by: u64, form: &TrackForm) -> Result<SeriesGrid, SourceError> {
    let grid_index = grid.grid_index.checked_add(by).ok_or(SourceError::Cut(CutError::ItemsOverflow(form.number)))?;
    Ok(SeriesGrid { grid_index, ..grid })
}

impl Run {
    /// The next items. Open ones are left while they may wait for others, but no longer than the pressure allows: items
    /// left open count as behind, so a wait could make the cursor skip some.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<CursorItems>, StoreError>> {
        let owes = self.tracks.values().any(|t| t.owes);
        if !owes && !self.cursor.open_items_due() {
            let left = self.cursor.poll_next(cx, OpenItems::Leave);
            // the call looked at the run anew
            if left.is_ready() || !self.cursor.open_items_due() {
                return left;
            }
        }
        let taken = self.cursor.poll_next(cx, OpenItems::Take);
        if taken.is_pending() {
            // none is open now
            self.tracks.values_mut().for_each(|t| t.owes = false);
        }
        taken
    }

    /// Says what is new of each track.
    fn say_all(&mut self, ready: &mut VecDeque<Step>, notes: Option<&Notes>) {
        self.unsaid = None;
        for (id, track) in &mut self.tracks {
            track.say(&self.cursor, *id, (&mut *ready, notes));
        }
    }

    /// Notes since when something waits. What waits already keeps its time.
    fn wait(&mut self, now: Duration) -> Result<(), StoreError> {
        let open = self.cursor.has_open();
        for (id, track) in &mut self.tracks {
            let there = if open {
                self.cursor.final_items(*id)?.unwrap_or_default()
            } else {
                0
            };
            let waits = track.waits.filter(|w| w.seen > track.next).unwrap_or(Wait { since: now, seen: there });
            track.waits = (there > track.next).then_some(waits);
        }
        let unsaid = self.tracks.iter().any(|(id, t)| t.has_unsaid(&self.cursor, *id));
        self.unsaid = unsaid.then(|| self.unsaid.unwrap_or(now));
        Ok(())
    }

    /// Since when the first thing waits.
    fn waits_since(&self) -> Option<Duration> {
        let open = self.tracks.values().filter_map(|t| t.waits).map(|w| w.since);
        open.chain(self.unsaid).min()
    }

    /// Ends each wait that began `delay_max` ago: its items are to be taken, what is unsaid is said.
    fn end_waits(&mut self, now: Duration, delay_max: Duration, (ready, notes): (&mut VecDeque<Step>, Option<&Notes>)) {
        let is_due = |since: Duration| since.saturating_add(delay_max) <= now;
        for track in self.tracks.values_mut().filter(|t| t.waits.is_some_and(|w| is_due(w.since))) {
            track.owes = true;
        }
        if self.unsaid.is_some_and(is_due) {
            self.say_all(ready, notes);
        }
    }
}

impl Track {
    /// Says what is new of it: up to when it is complete, and how many items came too late.
    fn say(&mut self, cursor: &RunCursor, id: TrackId, (ready, notes): (&mut VecDeque<Step>, Option<&Notes>)) {
        if self.ended {
            return;
        }
        let number = self.form.number;
        if let Some(until) = new_mark(cursor, id, self) {
            self.mark = Some(until);
            if let Some(notes) = notes {
                notes.note(number, self.next_in_feed, until);
            }
            ready.push_back(Step::Mark(Mark { track: number, until }));
        }
        if let Some(items) = new_late(cursor, id, self) {
            self.late = items;
            ready.push_back(Step::Late(Late { track: number, items }));
        }
    }

    fn has_unsaid(&self, cursor: &RunCursor, id: TrackId) -> bool {
        !self.ended && (new_mark(cursor, id, self).is_some() || new_late(cursor, id, self).is_some())
    }
}

/// Up to when `track` is complete, when that is later than was said.
fn new_mark(cursor: &RunCursor, id: TrackId, track: &Track) -> Option<Tick> {
    // None, nothing said, is before any
    cursor.complete_to(id).filter(|until| Some(*until) > track.mark)
}

/// How many items came too late for `track`, when they are more than was said.
fn new_late(cursor: &RunCursor, id: TrackId, track: &Track) -> Option<u64> {
    cursor.late_items(id).filter(|items| *items > track.late)
}

/// `tracks` by run, in groups that name no track twice: a cursor tells its tracks apart by their id.
fn by_run(tracks: &[StoreTrack]) -> Vec<(RunId, Vec<StoreTrack>)> {
    let mut groups: BTreeMap<(RunId, usize), Vec<StoreTrack>> = BTreeMap::new();
    let mut times: BTreeMap<(RunId, TrackId), usize> = BTreeMap::new();
    for track in tracks {
        let time = times.entry((track.run, track.id)).or_default();
        groups.entry((track.run, *time)).or_default().push(*track);
        *time += 1;
    }
    groups.into_iter().map(|((run, _), tracks)| (run, tracks)).collect()
}

fn events(open: OpenChunk) -> EventItems {
    EventItems {
        starts: open.starts,
        ends: open.ends,
        flags: open.flags,
        payload: open.payload,
        lengths: open.lengths,
        relations: open.relations,
    }
}

/// The samples `items` of `open`, which holds them.
fn samples(open: &OpenSeries, form: &TrackForm, items: Range<u64>) -> Result<SampleValues, SourceError> {
    let TrackShape::Series { shape, .. } = &form.shape else {
        return Err(SourceError::Cut(CutError::Kind(form.number)));
    };
    macro_rules! read {
        ($($name:ident $t:ty),*) => {
            match shape.element.scalar() {
                $(Scalar::$name => {
                    let mut out: Vec<$t> = Vec::new();
                    open.read(items, &mut out).map_err(SourceError::Store)?;
                    Ok(out.into())
                })*
            }
        };
    }
    read!(I8 i8, I16 i16, I32 i32, I64 i64, U8 u8, U16 u16, U32 u32, U64 u64, F32 f32, F64 f64, Bool bool)
}

/// The flags of the samples `items` of `open`, counted from the first of them.
fn sample_flags(open: &OpenSeries, items: &Range<u64>) -> SampleFlags {
    let mut flags = SampleFlags::default();
    // the samples are in memory, so a count of them fits
    let at = |item: u64| usize::try_from(item.saturating_sub(items.start)).unwrap_or(usize::MAX);
    open.visit_flags(items.clone(), &mut |run, word| flags.push(at(run.start)..at(run.end), word));
    flags
}

/// How a track ended whose run ended so.
pub(crate) fn how(end: Option<RunEnd>) -> HowOwned {
    match end {
        Some(RunEnd::Closed) => HowOwned::Finished,
        Some(RunEnd::Aborted(mut why)) => {
            why.truncate(why.floor_char_boundary(REASON_MAX));
            HowOwned::Failed(why)
        }
        Some(RunEnd::Cut) | None => HowOwned::Failed("its writer stopped without closing the run".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_reason_is_cut_between_characters() {
        // two bytes each, after one of one byte: the limit falls inside a character
        let why = format!("a{}", "\u{e9}".repeat(REASON_MAX));
        let HowOwned::Failed(cut) = how(Some(RunEnd::Aborted(why.clone()))) else {
            panic!("an aborted run fails its tracks");
        };
        assert_eq!(cut.len(), REASON_MAX - 1, "as much as fits");
        assert!(why.starts_with(&cut), "its beginning");
    }

    #[test]
    fn a_run_whose_writer_is_gone_fails_its_tracks_and_a_closed_one_does_not() {
        assert_eq!(how(Some(RunEnd::Closed)), HowOwned::Finished, "closed");
        assert!(matches!(how(Some(RunEnd::Cut)), HowOwned::Failed(why) if why.contains("without closing")), "cut");
    }
}
