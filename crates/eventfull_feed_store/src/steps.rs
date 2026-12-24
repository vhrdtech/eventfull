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
    /// Since when an open item, a mark or a late count waits
    waits_since: Option<Duration>,
}

/// Tracks of one run, each once.
struct Run {
    cursor: RunCursor,
    /// What the feed calls them
    named: Vec<StoreTrack>,
    /// How many definitions the run had when they were given last; None when it is to be asked
    defined: Option<u64>,
    tracks: BTreeMap<TrackId, Track>,
    /// How many more times open items are taken. A writer that never pauses always has some: without an end to it
    /// each would go in a block of its own.
    takes: usize,
}

struct Track {
    form: Arc<TrackForm>,
    /// The last mark said since the beginning
    mark: Option<Tick>,
    /// The last late count said since the beginning
    late: u64,
    ended: bool,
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
                forms.insert(defined.id, Track { form, mark: None, late: 0, ended: false });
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
            runs.push(Run { cursor, named: tracks, defined: None, tracks: forms, takes: 0 });
        }
        for run in &mut runs {
            run.say(&mut ready);
        }
        Ok(Self {
            store: Arc::clone(store),
            definer: std::mem::take(definer),
            runs,
            turn: 0,
            ready,
            delay_max,
            waits_since: None,
        })
    }

    /// Ends the cursors and gives back what numbers the clocks, for the next beginning.
    pub(crate) fn into_definer(self) -> Definer {
        self.definer
    }

    /// The next step; None once every track has ended. Pending wakes the task when there is more, except for what only
    /// waits for [wake_at](Self::wake_at).
    pub(crate) fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Step>, SourceError>> {
        loop {
            if let Some(step) = self.ready.pop_front() {
                return Poll::Ready(Ok(Some(step)));
            }
            if self.is_due(now) {
                self.waits_since = None;
                for run in &mut self.runs {
                    run.takes = run.tracks.len();
                    run.say(&mut self.ready);
                }
                if !self.ready.is_empty() {
                    continue;
                }
            }
            let polled = self.poll_runs(cx);
            // before the items: they may be the last of their track
            self.define()?;
            match polled {
                Poll::Ready(Ok(Some((at, items)))) => {
                    self.give(at, items)?;
                    self.wait(now);
                }
                Poll::Ready(Ok(None)) => return Poll::Ready(Ok(None)),
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => {
                    self.wait(now);
                    if self.ready.is_empty() && !self.is_due(now) {
                        return Poll::Pending;
                    }
                }
            }
        }
    }

    /// When to poll again though no task is woken: something has then waited long enough.
    pub(crate) fn wake_at(&self) -> Option<Duration> {
        self.waits_since.map(|since| since.saturating_add(self.delay_max))
    }

    fn is_due(&self, now: Duration) -> bool {
        self.wake_at().is_some_and(|at| at <= now)
    }

    /// Notes since when something waits.
    fn wait(&mut self, now: Duration) {
        let waits = self.runs.iter().any(|r| r.cursor.has_open() || r.has_unsaid());
        self.waits_since = waits.then(|| self.waits_since.unwrap_or(now));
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
                // none is open now
                Poll::Pending => run.takes = 0,
            }
        }
        if ended == count { Poll::Ready(Ok(None)) } else { Poll::Pending }
    }

    /// Makes `items` of run `at` ready, with what is said once they are given.
    fn give(&mut self, at: usize, items: CursorItems) -> Result<(), SourceError> {
        let run = self.runs.get_mut(at).expect("a run that gave items");
        let track = run.tracks.get_mut(&items.track).expect("each track of the cursor is one of the run");
        let form = Arc::clone(&track.form);
        let first_item = ItemNum::new(items.items.start);
        let gap = |cause| {
            let count = items.items.end - items.items.start;
            Step::Gap(Gap { track: form.number, first_item, items: count, cause })
        };
        let step = match items.what {
            CursorHeld::End => {
                // a mark or a count after the end would be refused
                run.say(&mut self.ready);
                let how = how(run.cursor.end());
                self.ready.push_back(Step::End(EndOwned { track: form.number, items: first_item, how }));
                if let Some(track) = run.tracks.get_mut(&items.track) {
                    track.ended = true;
                }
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
            CursorHeld::Events(open) => {
                run.takes = run.takes.saturating_sub(1);
                Step::Events { form, first_item, items: events(open) }
            }
            CursorHeld::Samples(open) => {
                run.takes = run.takes.saturating_sub(1);
                let values = samples(&open, &form, items.items)?;
                Step::Samples { form, first_item, grid: open.grid(), values }
            }
        };
        self.ready.push_back(step);
        // of every track: a quiet one must not hold a reader that puts them in one order of time
        run.say(&mut self.ready);
        Ok(())
    }
}

impl Run {
    /// The next items. Open ones are left while they may wait for others, but no longer than the pressure allows: items
    /// left open count as behind, so a wait could make the cursor skip some.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<CursorItems>, StoreError>> {
        if self.takes == 0 && !self.cursor.open_items_due() {
            let left = self.cursor.poll_next(cx, OpenItems::Leave);
            // the call looked at the run anew
            if left.is_ready() || !self.cursor.open_items_due() {
                return left;
            }
        }
        self.cursor.poll_next(cx, OpenItems::Take)
    }

    /// Says what is new of each track: up to when it is complete, and how many items came too late.
    fn say(&mut self, ready: &mut VecDeque<Step>) {
        for (id, track) in self.tracks.iter_mut().filter(|(_, t)| !t.ended) {
            let number = track.form.number;
            if let Some(until) = new_mark(&self.cursor, *id, track) {
                track.mark = Some(until);
                ready.push_back(Step::Mark(Mark { track: number, until }));
            }
            if let Some(items) = new_late(&self.cursor, *id, track) {
                track.late = items;
                ready.push_back(Step::Late(Late { track: number, items }));
            }
        }
    }

    fn has_unsaid(&self) -> bool {
        let mut going = self.tracks.iter().filter(|(_, t)| !t.ended);
        going.any(|(id, t)| new_mark(&self.cursor, *id, t).is_some() || new_late(&self.cursor, *id, t).is_some())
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
