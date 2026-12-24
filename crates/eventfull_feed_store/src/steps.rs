//! What tracks of a store's runs give one after the other, before anything is cut into blocks.

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_core::{RunId, StoreNote, TrackId};
use eventfull_feed::{CutError, EventItems, SampleValues, TrackForm, TrackShape};
use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned, Late, Mark, Next, REASON_MAX};
use eventfull_store::{CursorHeld, CursorItems, OpenChunk, OpenItems, OpenSeries, Pressure, RunCursor, RunEnd, Store, StoreError};
use eventfull_time::Tick;
use ww_tape::samples::Scalar;
use ww_tape::{ItemNum, SeriesGrid};

use crate::define::Definer;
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
    },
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
    /// The run to look at first, so that none waits for another
    turn: usize,
    ready: VecDeque<Step>,
    delay_max: Duration,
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
    /// Since when a mark or a late count of a track waits that no step gave
    unsaid: Option<Duration>,
}

struct Track {
    form: Arc<TrackForm>,
    /// The last mark said since the beginning
    mark: Option<Tick>,
    /// The last late count said since the beginning
    late: u64,
    ended: bool,
    /// The item after the last one given
    next: u64,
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
    /// Takes `definer`, which [into_definer](Self::into_definer) gives back. Starts at the positions of `go_on`; a track not named there at its first item. Open items, marks without a
    /// block and late counts wait for others no longer than `delay_max`, open items also no longer than `pressure`
    /// allows.
    ///
    /// Refused are a track that the store made for itself, as an origin map, which means something in its own store
    /// only, a track of a backfill run, whose items come in no order, and a position before the first item of a track:
    /// nobody attached those items.
    pub(crate) fn begin(
        definer: &mut Definer,
        store: &Arc<Store>,
        tracks: &[StoreTrack],
        pressure: Pressure,
        go_on: &[Next],
        delay_max: Duration,
    ) -> Result<Self, SourceError> {
        definer.begin_again();
        let mut ready = VecDeque::new();
        let mut runs = Vec::new();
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
            let mut forms = BTreeMap::new();
            for defined in definer.tracks(run, &tracks, &described)? {
                ready.extend(defined.records.into_iter().map(Step::Define));
                let form = TrackForm::read(&defined.track).map_err(SourceError::Form)?;
                let form = Arc::new(form);
                forms.insert(
                    defined.id,
                    Track {
                        form,
                        mark: None,
                        late: 0,
                        ended: false,
                        next: 0,
                        waits: None,
                        owes: false,
                    },
                );
            }
            let position = |t: &StoreTrack| (t.id, go_on.get(&t.number).copied().unwrap_or(t.first_item).get());
            let from: Vec<(TrackId, u64)> = tracks.iter().map(position).collect();
            let cursor = RunCursor::new(Arc::clone(store), run, &from, pressure).map_err(SourceError::Store)?;
            for (track, (id, next)) in tracks.iter().zip(&from) {
                let there = cursor.final_items(*id).map_err(SourceError::Store)?.unwrap_or_default();
                let there = track.first_item..ItemNum::new(there);
                let asked = ItemNum::new(*next);
                if asked < there.start || asked > there.end {
                    return Err(SourceError::Position { track: *track, asked, there });
                }
            }
            for (id, next) in &from {
                if let Some(track) = forms.get_mut(id) {
                    track.next = *next;
                }
            }
            runs.push(Run {
                cursor,
                named: tracks,
                defined: None,
                tracks: forms,
                unsaid: None,
            });
        }
        for run in &mut runs {
            run.say_all(&mut ready);
        }
        Ok(Self {
            store: Arc::clone(store),
            definer: std::mem::take(definer),
            runs,
            turn: 0,
            ready,
            delay_max,
            failed: false,
        })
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
                run.end_waits(now, self.delay_max, &mut self.ready);
            }
            if !self.ready.is_empty() {
                continue;
            }
            let polled = self.poll_runs(cx);
            // before the items: they may be the last of their track
            self.define()?;
            match polled {
                Poll::Ready(Ok(Some((at, items)))) => {
                    self.give(at, items)?;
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
        let since = self.runs.iter().filter_map(Run::waits_since).min()?;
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
        Ok(())
    }

    /// The next items of any run; None once every run has ended.
    fn poll_runs(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<(usize, CursorItems)>, SourceError>> {
        let count = self.runs.len();
        let mut ended = 0;
        for i in 0..count {
            let at = (self.turn + i) % count;
            let run = self.runs.get_mut(at).expect("a run below the count");
            match run.poll_next(cx) {
                Poll::Ready(Ok(Some(items))) => {
                    self.turn = (at + 1) % count;
                    return Poll::Ready(Ok(Some((at, items))));
                }
                Poll::Ready(Ok(None)) => ended += 1,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(SourceError::Store(e))),
                Poll::Pending => {}
            }
        }
        if ended == count { Poll::Ready(Ok(None)) } else { Poll::Pending }
    }

    /// Makes `items` of run `at` ready, with what is said once they are given.
    fn give(&mut self, at: usize, items: CursorItems) -> Result<(), SourceError> {
        let run = self.runs.get_mut(at).expect("a run that gave items");
        let track = run.tracks.get_mut(&items.track).expect("each track of the cursor is one of the run");
        let form = Arc::clone(&track.form);
        track.next = items.items.end;
        track.owes = false;
        let first_item = ItemNum::new(items.items.start);
        let gap = |cause| {
            let count = items.items.end - items.items.start;
            Step::Gap(Gap { track: form.number, first_item, items: count, cause })
        };
        let step = match items.what {
            CursorHeld::End => {
                // a mark or a count after the end would be refused
                track.say(&run.cursor, items.track, &mut self.ready);
                track.ended = true;
                let how = how(run.cursor.end());
                self.ready.push_back(Step::End(EndOwned { track: form.number, items: first_item, how }));
                return Ok(());
            }
            CursorHeld::Skipped => gap(GapCause::FellBehind),
            CursorHeld::Dropped => gap(GapCause::MemoryLimit),
            CursorHeld::Missing => gap(GapCause::Damaged),
            CursorHeld::Chunk(bytes) => Step::Chunk {
                form,
                from: first_item,
                next_item: ItemNum::new(items.items.end),
                bytes,
            },
            CursorHeld::Events(open) => Step::Events { form, first_item, items: events(open) },
            CursorHeld::Samples(open) => {
                let values = samples(&open, &form, items.items)?;
                Step::Samples { form, first_item, grid: open.grid(), values }
            }
        };
        self.ready.push_back(step);
        // the others are said once they have waited: with many tracks each block would bring a mark of all
        track.say(&run.cursor, items.track, &mut self.ready);
        Ok(())
    }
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
    fn say_all(&mut self, ready: &mut VecDeque<Step>) {
        self.unsaid = None;
        for (id, track) in &mut self.tracks {
            track.say(&self.cursor, *id, ready);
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
    fn end_waits(&mut self, now: Duration, delay_max: Duration, ready: &mut VecDeque<Step>) {
        let is_due = |since: Duration| since.saturating_add(delay_max) <= now;
        for track in self.tracks.values_mut().filter(|t| t.waits.is_some_and(|w| is_due(w.since))) {
            track.owes = true;
        }
        if self.unsaid.is_some_and(is_due) {
            self.say_all(ready);
        }
    }
}

impl Track {
    /// Says what is new of it: up to when it is complete, and how many items came too late.
    fn say(&mut self, cursor: &RunCursor, id: TrackId, ready: &mut VecDeque<Step>) {
        if self.ended {
            return;
        }
        let number = self.form.number;
        if let Some(until) = new_mark(cursor, id, self) {
            self.mark = Some(until);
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

/// How a track ended whose run ended so.
fn how(end: Option<RunEnd>) -> HowOwned {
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
