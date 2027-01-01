//! What a job wrote: how its tracks ended, and how far each of them came.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use eventfull_feed::{EventRef, FeedSample, LevelsBatch, TrackForm, TrackShape, WriteItems};
use eventfull_feed_api::{Gap, GapCause, HowOwned, Late};
use eventfull_pipeline_api::Breach;
use eventfull_time::Tick;
use wire_weaver::shrink_wrap::prelude::*;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, SeriesGrid, TrackId, TrackNum};

use crate::remote::Allowed;

/// The most items at one start that are known by what they hold.
const SAME_MAX: usize = 1024;
/// The most gaps that are known one by one.
const GAPS_MAX: usize = 64;

/// The end of what came out of a track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reached {
    /// The start of the last item, in ticks; None before the first
    last: Option<i64>,
    /// How many start there
    count: u64,
    /// What those hold, as hashes, of [SAME_MAX] at most
    same: Vec<u64>,
    /// The gaps after the last item
    gaps: Vec<(GapCause, u64)>,
    /// Up to where a bank of digital signals is known; nothing else is said of one
    known_to: Option<Tick>,
}

impl Reached {
    /// `count` items that start at `start` came out, and `same` says what they hold.
    fn reach(&mut self, start: i64, count: u64, same: impl Iterator<Item = u64>) {
        if self.last != Some(start) {
            self.last = Some(start);
            self.count = 0;
            self.same.clear();
        }
        self.count = self.count.saturating_add(count);
        self.same.extend(same.take(SAME_MAX.saturating_sub(self.same.len())));
        self.gaps.clear();
    }

    fn lack(&mut self, gap: &Gap) {
        if self.gaps.len() < GAPS_MAX {
            self.gaps.push((gap.cause, gap.items));
        }
    }
}

/// What the runs before have of a track, less what came again already.
struct Again {
    of: Reached,
    /// All items at the last start come again: one before them did
    is_whole: bool,
}

impl Again {
    /// Whether the runs before have an item that starts at `start` and holds `same`.
    ///
    /// Where the job goes on in the middle of the items at the last start, only what they hold tells which of them come
    /// again.
    fn has(&mut self, start: i64, same: u64) -> bool {
        match Some(start).cmp(&self.of.last) {
            Ordering::Less => {
                self.is_whole = true;
                true
            }
            Ordering::Equal => self.has_at_last(same),
            Ordering::Greater => false,
        }
    }

    fn has_at_last(&mut self, same: u64) -> bool {
        if self.of.count == 0 {
            return false;
        }
        let known = u64::try_from(self.of.same.len()).unwrap_or(u64::MAX);
        match self.of.same.iter().position(|had| *had == same) {
            Some(at) => {
                self.of.same.swap_remove(at);
            }
            // a pipeline that begins anew may say it otherwise
            None if self.is_whole => {
                self.of.same.pop();
            }
            // past the limit nothing tells them apart
            None if self.of.count > known => {}
            None => return false,
        }
        self.of.count = self.of.count.saturating_sub(1);
        true
    }
}

/// What an item holds. Its relations are left out: they may name items by numbers that differ in each run.
fn same_event(item: &EventRef<'_>) -> u64 {
    let mut hash = DefaultHasher::new();
    (item.end.0, item.flags, item.payload).hash(&mut hash);
    hash.finish()
}

/// What each sample of `values` from sample `from` on holds.
fn same_samples<T: FeedSample>(values: &[T], lanes: usize, from: u64) -> impl Iterator<Item = u64> {
    let from = usize::try_from(from).unwrap_or(usize::MAX);
    values.chunks_exact(lanes).skip(from).map(|sample| {
        let mut hash = DefaultHasher::new();
        for value in sample {
            value.to_bits().hash(&mut hash);
        }
        hash.finish()
    })
}

/// How many of `0..count` come first for which `is_before` holds.
fn how_many(count: u64, is_before: impl Fn(u64) -> bool) -> u64 {
    let (mut from, mut to) = (0, count);
    while from < to {
        let middle = from.midpoint(to);
        if is_before(middle) {
            from = middle.saturating_add(1);
        } else {
            to = middle;
        }
    }
    from
}

/// How far each track came in the runs before, by its identity: its number may be another one after a restart.
pub type Earlier = BTreeMap<TrackId, Reached>;

/// Where a writer goes when its [Ends] is dropped before its end, as by a panic.
pub type Home<W> = Arc<Mutex<Option<W>>>;

/// The writer that lies in `home`.
pub fn take_home<W>(home: &Home<W>) -> Option<W> {
    home.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// A writer that remembers how the tracks ended: all end the same way, as the job did.
///
/// A job that goes on after a crash works on the last inputs again whose output the app may have. What the runs before
/// hold already is left out here, so no item is in two runs. The items of a track come in order of their start, which is
/// how the same ones are known; at the last start also what they hold counts.
///
/// Where the last item of the runs before does not come again, nobody can tell whether a gap is theirs: it is left out only
/// where they end with one of the same cause and length.
pub struct Ends<W> {
    /// None once it is given away
    writer: Option<W>,
    how: Option<HowOwned>,
    earlier: Earlier,
    tracks: BTreeMap<TrackNum, Track>,
    home: Home<W>,
    /// The tracks that may come; None where nobody checks them
    allowed: Option<Allowed>,
    /// What came against them first. Nothing is written after it
    breach: Option<Breach>,
}

/// A track that is written.
struct Track {
    id: TrackId,
    /// None for a track without samples
    series: Option<Series>,
    /// None for a track that is no bank of digital signals
    bank: Option<Bank>,
    /// The number of its next item, those left out counted too
    next: ItemNum,
    /// How many were left out
    left_out: u64,
    /// What is left out; None once an item after it came
    again: Option<Again>,
    /// Gaps of which the next item tells whether the runs before have them; they count as left out until then
    owed: Vec<Gap>,
    /// The gaps at the end of the runs before
    known_gaps: Vec<(GapCause, u64)>,
    reached: Reached,
}

/// A bank of digital signals that is written. It goes on by time, and no item of it is counted.
#[derive(Default)]
struct Bank {
    /// Up to where the runs before have it
    had: Option<Tick>,
    /// The levels at the end of what was left out, a batch of no length: nothing is written yet
    levels: Option<LevelsBatch>,
    /// The last gap that was left out, which the runs before have where nothing is missing behind them
    gap: Option<Gap>,
    begun: bool,
}

impl Bank {
    /// What of `batch` the runs before do not have; None where they have it all.
    fn new_part(&mut self, batch: &LevelsBatch) -> Option<LevelsBatch> {
        let Some(had) = self.had.filter(|had| !self.begun && batch.from < *had) else {
            return Some(batch.clone());
        };
        if batch.to > had {
            return Some(batch.clone().after(had));
        }
        self.gap = None;
        self.levels = Some(batch.clone().after(batch.to));
        None
    }

    /// The levels hold up to `until`: what of that the runs before do not have, where nothing says it yet.
    fn hold(&mut self, until: Tick) -> Option<LevelsBatch> {
        let had = self.had.filter(|had| until > *had)?;
        let levels = self.levels.take_if(|_| !self.begun && self.gap.is_none())?;
        Some(LevelsBatch { from: had.max(levels.from), to: until, ..levels })
    }
}

struct Series {
    period: Ratio64,
    /// The numbers of a sample
    lanes: usize,
    grid: Option<SeriesGrid>,
    /// The writer has the grid
    is_told: bool,
}

impl Track {
    fn new(form: &TrackForm, earlier: Option<Reached>) -> Self {
        let series = match &form.shape {
            TrackShape::Series { shape, period } => Some(Series {
                period: *period,
                // a series without lanes takes no samples, which the writer says
                lanes: shape.lanes().and_then(|lanes| usize::try_from(lanes).ok()).unwrap_or(1),
                grid: None,
                is_told: false,
            }),
            TrackShape::Events { .. } | TrackShape::Levels(_) => None,
        };
        // samples a tick or more apart are known by their time alone
        let is_whole = series.as_ref().is_some_and(|series: &Series| {
            let (ticks, samples) = series.period.parts();
            ticks >= samples
        });
        let reached = earlier.unwrap_or_default();
        let is_bank = matches!(form.shape, TrackShape::Levels(_));
        Self {
            id: form.id,
            series,
            bank: is_bank.then(|| Bank { had: reached.known_to, ..Bank::default() }),
            next: ItemNum::ZERO,
            left_out: 0,
            again: (!is_bank && reached != Reached::default()).then(|| Again { of: reached.clone(), is_whole }),
            owed: Vec::new(),
            known_gaps: reached.gaps.clone(),
            reached,
        }
    }

    /// Whether the runs before have an event that starts at `start` and holds `same`.
    fn is_again(&mut self, start: i64, same: u64) -> bool {
        let Some(again) = &mut self.again else { return false };
        let is_again = again.has(start, same);
        if Some(start) > again.of.last {
            self.again = None;
        }
        is_again
    }

    /// `count` items are left out, and with them the gaps before them, which the runs before have too.
    fn leave_out(&mut self, count: u64) {
        self.owed.clear();
        self.left_out = self.left_out.saturating_add(count);
        self.pass(count);
    }

    fn pass(&mut self, count: u64) {
        self.next = self.next.checked_add(count).unwrap_or(self.next);
    }

    /// Keeps `gap` until it is known whether the runs before have it.
    fn owe(&mut self, gap: Gap) {
        self.left_out = self.left_out.saturating_add(gap.items);
        self.pass(gap.items);
        let is_full = self.owed.len() >= GAPS_MAX;
        match self.owed.last_mut().filter(|_| is_full) {
            Some(last) => last.items = last.items.saturating_add(gap.items),
            None => self.owed.push(gap),
        }
    }

    /// Something after all that the runs before have comes next: tells `writer` of the gaps before it.
    fn tell_gaps<W: WriteItems>(&mut self, writer: &mut W) -> Result<(), W::Error> {
        for gap in std::mem::take(&mut self.owed) {
            let told = self.known_gaps.iter().position(|known| *known == (gap.cause, gap.items));
            if let Some(at) = told {
                self.known_gaps.remove(at);
                continue;
            }
            writer.gap(Gap { first_item: ItemNum::new(self.writers_next()), ..gap })?;
            self.left_out = self.left_out.saturating_sub(gap.items);
            self.reached.lack(&gap);
        }
        Ok(())
    }

    /// Whether nothing that the runs before have can come again once the track is complete up to `until`. A sample may lie
    /// one tick before its time.
    fn is_past(&self, until: Tick) -> bool {
        let is_before = |last: i64| last.saturating_add(1) < until.0;
        self.again.as_ref().is_some_and(|again| again.of.last.is_none_or(is_before))
    }

    /// How many of the next samples `values` the runs before have: they come first.
    fn samples_again<T: FeedSample>(&mut self, values: &[T], lanes: usize, count: u64) -> u64 {
        let (Some(again), Some(series)) = (&mut self.again, &self.series) else {
            return 0;
        };
        let (Some(grid), Some(last)) = (series.grid, again.of.last) else {
            self.again = None;
            return 0;
        };
        let (next, period) = (self.next, series.period);
        let tick = |n: u64| next.checked_add(n).and_then(|item| grid.tick(period, item));
        let before = how_many(count, |n| tick(n).is_some_and(|tick| tick < last));
        if before > 0 {
            again.is_whole = true;
        }
        let at_last = how_many(count, |n| tick(n).is_some_and(|tick| tick <= last)).saturating_sub(before);
        let mut all = before;
        for (_, same) in (0..at_last).zip(same_samples(values, lanes, before)) {
            if !again.has_at_last(same) {
                break;
            }
            all = all.saturating_add(1);
        }
        if all < count {
            self.again = None;
        }
        all
    }

    /// The next samples `values` are written, `count` of them.
    fn reach_samples<T: FeedSample>(&mut self, values: &[T], lanes: usize, count: u64) {
        let Some((grid, period)) = self.series.as_ref().and_then(|series| Some((series.grid?, series.period))) else {
            return;
        };
        let next = self.next;
        let tick = |n: u64| next.checked_add(n).and_then(|item| grid.tick(period, item));
        let Some(last) = count.checked_sub(1).and_then(tick) else { return };
        let before = how_many(count, |n| tick(n).is_some_and(|tick| tick < last));
        self.reached.reach(last, count.saturating_sub(before), same_samples(values, lanes, before));
    }

    /// The grid of the samples by the numbers of the writer, which does not count those left out.
    ///
    /// Where the grid begins before what the writer can number, a later sample at a whole tick takes the place of its
    /// beginning. Before the first of those the times may be less than one tick early.
    fn writers_grid(&self, grid: SeriesGrid, period: Ratio64) -> SeriesGrid {
        if self.left_out == 0 {
            return grid;
        }
        let moved = || {
            let (ticks, samples) = period.parts();
            let times = self.left_out.saturating_sub(grid.grid_index).div_ceil(samples);
            let index = grid.grid_index.checked_add(times.checked_mul(samples)?)?;
            let later = i64::try_from(times).ok()?.checked_mul(i64::try_from(ticks).ok()?)?;
            (index <= self.next.get()).then_some(SeriesGrid {
                grid_index: index.checked_sub(self.left_out)?,
                grid_tick: grid.grid_tick.checked_add(later)?,
                scale: grid.scale,
            })
        };
        moved().unwrap_or_else(|| {
            let tick = grid.tick(period, self.next).unwrap_or(grid.grid_tick);
            SeriesGrid::start(self.writers_next(), tick, grid.scale)
        })
    }

    /// Writes `batch` of a bank, which the runs before do not have.
    fn write_levels<W: WriteItems>(&mut self, batch: LevelsBatch, writer: &mut W) -> Result<(), W::Error> {
        let Some(bank) = &mut self.bank else {
            return writer.push_levels(&batch);
        };
        // where nothing is missing behind the runs before, the gap is theirs
        let gap = bank.gap.take().filter(|_| bank.had.is_some_and(|had| batch.from > had));
        bank.begun = true;
        bank.levels = None;
        let first_item = ItemNum::new(self.writers_next());
        if let Some(gap) = gap {
            writer.gap(Gap { first_item, ..gap })?;
        }
        let batch = LevelsBatch { first_item, ..batch };
        writer.push_levels(&batch)?;
        self.pass(u64::try_from(batch.len()).unwrap_or(u64::MAX));
        self.reached.known_to = self.reached.known_to.max(Some(batch.to));
        Ok(())
    }

    /// The writer's number of the next item.
    fn writers_next(&self) -> u64 {
        self.next.get().saturating_sub(self.left_out)
    }
}

impl<W> Ends<W> {
    /// Writes into `writer` what the runs of `earlier` do not hold.
    pub fn new(writer: W, earlier: Earlier) -> Self {
        Self::with_home(writer, earlier, Home::default())
    }

    /// The same, and dropped before [into_parts](Self::into_parts) it leaves the writer in `home`.
    pub fn with_home(writer: W, earlier: Earlier, home: Home<W>) -> Self {
        Self {
            writer: Some(writer),
            how: None,
            earlier,
            tracks: BTreeMap::new(),
            home,
            allowed: None,
            breach: None,
        }
    }

    /// The same, and it takes only the tracks that are `allowed`. At another one it stands still and tells the
    /// [breach](Self::breach).
    #[must_use]
    pub fn only(mut self, allowed: Allowed) -> Self {
        self.allowed = Some(allowed);
        self
    }

    /// What is wrong with a track that came and is not allowed.
    pub fn breach(&self) -> Option<Breach> {
        self.breach
    }

    /// The writer, how the job ended (finished when no track says otherwise), and how far each track came by now.
    pub fn into_parts(mut self) -> (W, HowOwned, Earlier) {
        let how = self.how.take().unwrap_or(HowOwned::Finished);
        let mut reached = std::mem::take(&mut self.earlier);
        reached.extend(std::mem::take(&mut self.tracks).into_values().map(|track| (track.id, track.reached)));
        let writer = self.writer.take().expect("only this and the drop take it, and each is the last");
        (writer, how, reached)
    }

    fn writer(&mut self) -> &mut W {
        self.writer.as_mut().expect("it is given away only at the end")
    }
}

impl<W: WriteItems> Ends<W> {
    /// The job broke off: tells the gaps of which the next item would have said whether the runs before have them. Told
    /// here, they are not told again when they come once more.
    ///
    /// # Errors
    ///
    /// They cannot be written.
    pub fn break_off(&mut self) -> Result<(), W::Error> {
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        self.tracks.values_mut().try_for_each(|track| track.tell_gaps(writer))
    }
}

impl<W> Drop for Ends<W> {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            *self.home.lock().unwrap_or_else(PoisonError::into_inner) = Some(writer);
        }
    }
}

/// Batches go item by item and span by span, as the trait does it by default: some of them may be left out.
impl<W: WriteItems> WriteItems for Ends<W> {
    type Error = W::Error;

    fn poll_room(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), W::Error>> {
        if self.breach.is_some() {
            // nobody wakes it: who feeds it asks for the breach
            return Poll::Pending;
        }
        self.writer().poll_room(cx)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), W::Error> {
        if let Some(allowed) = &mut self.allowed
            && let Err(breach) = allowed.check(definition)
        {
            self.breach.get_or_insert(breach);
            return Ok(());
        }
        self.writer().define(definition)?;
        if let DescribeOwned::Track(def) = definition
            // the writer took it, so it reads; a track that would not is written as it comes
            && let Some(form) = definition.to_ww_bytes_owned().ok().and_then(|record| TrackForm::read(&record).ok())
            && self.tracks.get(&def.number).is_none_or(|track| track.id != form.id)
        {
            let earlier = self.earlier.get(&form.id).cloned();
            self.tracks.insert(def.number, Track::new(&form, earlier));
        }
        Ok(())
    }

    fn restart(&mut self, track: TrackNum) -> Result<(), W::Error> {
        self.writer().restart(track)
    }

    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, W::Error> {
        let next = self.writer().begin_track(track, first_item)?;
        if let Some(t) = self.tracks.get_mut(&track) {
            t.next = next;
        }
        Ok(next)
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), W::Error> {
        let Some(t) = self.tracks.get_mut(&track) else {
            return self.writer().push(track, item);
        };
        let same = same_event(&item);
        if t.is_again(item.start.0, same) {
            t.leave_out(1);
            return Ok(());
        }
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        t.tell_gaps(writer)?;
        writer.push(track, item)?;
        t.pass(1);
        t.reached.reach(item.start.0, 1, std::iter::once(same));
        Ok(())
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), W::Error> {
        // told with the next sample that is written: only then it is known how many are left out
        if let Some(series) = self.tracks.get_mut(&track).and_then(|t| t.series.as_mut()) {
            series.grid = Some(grid);
            series.is_told = false;
            return Ok(());
        }
        self.writer().start_samples(track, grid)
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), W::Error> {
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        let Some(t) = self.tracks.get_mut(&track) else {
            return writer.push_flagged(track, values, flags);
        };
        let Some(lanes) = t.series.as_ref().map(|series| series.lanes.max(1)) else {
            return writer.push_flagged(track, values, flags);
        };
        let count = u64::try_from(values.len() / lanes).unwrap_or(u64::MAX);
        let again = t.samples_again(values, lanes, count);
        if again > 0 {
            t.leave_out(again);
        }
        let skipped = usize::try_from(again).unwrap_or(usize::MAX).saturating_mul(lanes);
        let new = values.get(skipped..).unwrap_or_default();
        if new.is_empty() {
            return Ok(());
        }
        t.tell_gaps(writer)?;
        if let Some((grid, period)) = t.series.as_ref().filter(|s| !s.is_told).and_then(|s| Some((s.grid?, s.period))) {
            writer.start_samples(track, t.writers_grid(grid, period))?;
        }
        writer.push_flagged(track, new, flags)?;
        if let Some(series) = &mut t.series {
            series.is_told = true;
        }
        let count = count.saturating_sub(again);
        t.reach_samples(new, lanes, count);
        t.pass(count);
        Ok(())
    }

    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), W::Error> {
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        let Some((t, bank)) = self.tracks.get_mut(&batch.track).and_then(|t| t.bank.take().map(|bank| (t, bank))) else {
            return writer.push_levels(batch);
        };
        let new = t.bank.insert(bank).new_part(batch);
        let Some(new) = new else {
            t.leave_out(u64::try_from(batch.len()).unwrap_or(u64::MAX));
            return Ok(());
        };
        let left_out = batch.len().saturating_sub(new.len());
        t.leave_out(u64::try_from(left_out).unwrap_or(u64::MAX));
        t.write_levels(new, writer)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), W::Error> {
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        let Some(t) = self.tracks.get_mut(&gap.track) else {
            return writer.gap(gap);
        };
        if let Some(bank) = t.bank.as_mut().filter(|bank| bank.had.is_some() && !bank.begun) {
            bank.gap = Some(gap);
            return Ok(());
        }
        if t.again.is_some() {
            t.owe(gap);
            return Ok(());
        }
        writer.gap(Gap { first_item: ItemNum::new(t.writers_next()), ..gap })?;
        t.pass(gap.items);
        t.reached.lack(&gap);
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), W::Error> {
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        if let Some(t) = self.tracks.get_mut(&track) {
            if let Some(held) = t.bank.as_mut().and_then(|bank| bank.hold(until)) {
                t.write_levels(held, writer)?;
            }
            if let Some(bank) = &t.bank {
                if bank.had.is_some() && !bank.begun {
                    // the runs before have it, or nothing is known there
                    return Ok(());
                }
                t.reached.known_to = t.reached.known_to.max(Some(until));
            } else if t.is_past(until) {
                t.tell_gaps(writer)?;
                t.again = None;
            }
        }
        writer.mark(track, until)
    }

    fn late(&mut self, late: Late) -> Result<(), W::Error> {
        self.writer().late(late)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), W::Error> {
        self.how = Some(how.clone());
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        if let Some(t) = self.tracks.get_mut(&track) {
            t.tell_gaps(writer)?;
        }
        writer.end(track, how)
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use ww_tape::{
        ClockNum, ElementDesc, Ends as EventEnds, EventsDef, GridDefOwned, ItemsOwned, Magnitude, Segment, TrackDefOwned, TrackKindOwned,
        TrackRepeat, track_key,
    };

    use super::*;

    /// What a writer was given: the starts of events, and the ticks and values of samples by its own numbers.
    #[derive(Default)]
    struct Written {
        starts: Vec<i64>,
        samples: Vec<(i64, i16)>,
        grid: Option<SeriesGrid>,
        grids: usize,
        /// None for that of [period]
        period: Option<Ratio64>,
        /// The first item and the length of each
        gaps: Vec<(u64, u64)>,
    }

    /// Three samples in ten ticks.
    fn period() -> Ratio64 {
        Ratio64::new(10, 3).expect("a period")
    }

    impl WriteItems for Written {
        type Error = Infallible;

        fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }
        fn define(&mut self, _: &DescribeOwned) -> Result<(), Infallible> {
            Ok(())
        }
        fn restart(&mut self, _: TrackNum) -> Result<(), Infallible> {
            Ok(())
        }
        fn begin_track(&mut self, _: TrackNum, _: ItemNum) -> Result<ItemNum, Infallible> {
            Ok(ItemNum::ZERO)
        }
        fn push(&mut self, _: TrackNum, item: EventRef<'_>) -> Result<(), Infallible> {
            self.starts.push(item.start.0);
            Ok(())
        }
        fn start_samples(&mut self, _: TrackNum, grid: SeriesGrid) -> Result<(), Infallible> {
            self.grid = Some(grid);
            self.grids += 1;
            Ok(())
        }
        fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, values: &[T], _: u32) -> Result<(), Infallible> {
            let values = T::wrap(values.to_vec());
            for value in values.get::<i16>().expect("samples of 16 bits") {
                let item = ItemNum::new(u64::try_from(self.samples.len()).expect("few"));
                let tick = self.grid.expect("a grid first").tick(self.period.unwrap_or_else(period), item).expect("a tick");
                self.samples.push((tick, *value));
            }
            Ok(())
        }
        fn push_levels(&mut self, _: &LevelsBatch) -> Result<(), Infallible> {
            Ok(())
        }

        fn gap(&mut self, gap: Gap) -> Result<(), Infallible> {
            self.gaps.push((gap.first_item.get(), gap.items));
            Ok(())
        }
        fn mark(&mut self, _: TrackNum, _: Tick) -> Result<(), Infallible> {
            Ok(())
        }
        fn late(&mut self, _: Late) -> Result<(), Infallible> {
            Ok(())
        }
        fn end(&mut self, _: TrackNum, _: &HowOwned) -> Result<(), Infallible> {
            Ok(())
        }
    }

    fn def(number: u32, items: ItemsOwned, kind: TrackKindOwned) -> DescribeOwned {
        DescribeOwned::Track(TrackDefOwned {
            number: TrackNum::new(number),
            key: track_key(0xfeed, &[Segment::Name("out")]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items,
            label: "out".into(),
            repeat: TrackRepeat::Stream,
            kind,
            owner: [0; 32],
            relations: vec![],
            defined_twice: false,
        })
    }

    fn numbers() -> ItemsOwned {
        ItemsOwned::Numbers {
            element: ElementDesc::of_scalar(<i16 as ww_tape::Sample>::SCALAR, 1),
            unit: None,
        }
    }

    fn events(number: u32) -> DescribeOwned {
        def(number, numbers(), TrackKindOwned::Events(EventsDef { ends: EventEnds::Spans, flags: false }))
    }

    fn series(number: u32) -> DescribeOwned {
        series_of(number, period())
    }

    fn series_of(number: u32, period: Ratio64) -> DescribeOwned {
        let grid = GridDefOwned {
            channels: UNib32(1),
            period,
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: vec![],
        };
        def(number, numbers(), TrackKindOwned::Series(grid))
    }

    /// The writer after `definition`, with `earlier` runs.
    fn ends(definition: &DescribeOwned, earlier: Earlier) -> (Ends<Written>, TrackNum) {
        let DescribeOwned::Track(def) = definition else { panic!("a track") };
        let mut ends = Ends::new(Written::default(), earlier);
        ends.define(definition).expect("it is defined");
        ends.begin_track(def.number, ItemNum::ZERO).expect("it begins");
        (ends, def.number)
    }

    fn put(ends: &mut Ends<Written>, track: TrackNum, starts: &[i64]) {
        for start in starts {
            put_one(ends, track, *start, &[]);
        }
    }

    fn put_one(ends: &mut Ends<Written>, track: TrackNum, start: i64, payload: &[u8]) {
        let item = EventRef {
            start: Tick(start),
            end: Tick(start),
            flags: 0,
            payload,
            relations: &[],
        };
        ends.push(track, item).expect("it is written");
    }

    /// `items` that the source left out before the item `first_item` of the pipeline.
    fn lose(ends: &mut Ends<Written>, track: TrackNum, first_item: u64, items: u64) {
        let gap = Gap {
            track,
            first_item: ItemNum::new(first_item),
            items,
            cause: GapCause::FellBehind,
        };
        ends.gap(gap).expect("it is told");
    }

    #[test]
    fn a_new_item_at_the_last_start_is_written() {
        let (mut first, track) = ends(&events(1), Earlier::new());
        put_one(&mut first, track, 10, b"a");
        put_one(&mut first, track, 20, b"b");
        let reached = first.into_parts().2;

        // the job goes on after the first item at 20
        let (mut second, track) = ends(&events(1), reached.clone());
        put_one(&mut second, track, 20, b"c");
        put_one(&mut second, track, 30, b"d");
        assert_eq!(second.into_parts().0.starts, [20, 30], "the item at 20 is another one");

        // and here before it
        let (mut second, track) = ends(&events(1), reached.clone());
        put_one(&mut second, track, 20, b"b");
        put_one(&mut second, track, 20, b"c");
        assert_eq!(second.into_parts().0.starts, [20], "one of them is new");

        // from the beginning, with a pipeline that counts otherwise after a restart
        let (mut second, track) = ends(&events(1), reached);
        put_one(&mut second, track, 10, b"x");
        put_one(&mut second, track, 20, b"y");
        assert!(second.into_parts().0.starts.is_empty(), "each has its place in the run before");
    }

    #[test]
    fn a_gap_is_in_one_of_the_runs() {
        let (mut first, track) = ends(&events(1), Earlier::new());
        put(&mut first, track, &[10]);
        lose(&mut first, track, 1, 5);
        put(&mut first, track, &[20]);
        let (written, _, reached) = first.into_parts();
        assert_eq!(written.gaps, [(1, 5)]);

        let (mut second, track) = ends(&events(1), reached.clone());
        lose(&mut second, track, 0, 7);
        put(&mut second, track, &[30]);
        let written = second.into_parts().0;
        assert_eq!((written.gaps, written.starts), (vec![(0, 7)], vec![30]), "it fell behind as it was started again");

        let (mut second, track) = ends(&events(1), reached.clone());
        put(&mut second, track, &[10]);
        lose(&mut second, track, 1, 5);
        put(&mut second, track, &[20]);
        lose(&mut second, track, 7, 3);
        put(&mut second, track, &[30]);
        let written = second.into_parts().0;
        assert_eq!((written.gaps, written.starts), (vec![(0, 3)], vec![30]), "the first is in the run before");

        let (mut second, track) = ends(&events(1), reached);
        lose(&mut second, track, 0, 7);
        second.mark(track, Tick(21)).expect("a mark");
        assert!(second.writer().gaps.is_empty(), "the item at 20 may still come again");
        second.mark(track, Tick(100)).expect("a mark");
        assert_eq!(second.writer().gaps, [(0, 7)], "no item is needed to tell it");
        put(&mut second, track, &[100]);
        assert_eq!(second.into_parts().0.gaps, [(0, 7)], "once");
    }

    #[test]
    fn a_gap_at_the_end_of_the_run_before_is_not_told_again() {
        let (mut first, track) = ends(&events(1), Earlier::new());
        put(&mut first, track, &[10]);
        lose(&mut first, track, 1, 5);
        let reached = first.into_parts().2;
        let (mut second, track) = ends(&events(1), reached);
        lose(&mut second, track, 0, 5);
        lose(&mut second, track, 5, 6);
        second.end(track, &HowOwned::Finished).expect("it ends");
        assert_eq!(second.into_parts().0.gaps, [(0, 6)], "the end tells the other");
    }

    #[test]
    fn a_gap_that_waits_as_the_job_breaks_off_is_told_once() {
        let (mut first, track) = ends(&events(1), Earlier::new());
        put(&mut first, track, &[10]);
        let reached = first.into_parts().2;
        let (mut second, track) = ends(&events(1), reached);
        lose(&mut second, track, 0, 7);
        second.break_off().expect("it is told");
        let (written, _, reached) = second.into_parts();
        assert_eq!(written.gaps, [(0, 7)], "though no item came after it");
        let (mut third, track) = ends(&events(1), reached);
        lose(&mut third, track, 0, 7);
        put(&mut third, track, &[30]);
        let written = third.into_parts().0;
        assert_eq!((written.gaps, written.starts), (vec![], vec![30]), "and not again");
    }

    #[test]
    fn a_gap_before_the_first_item_is_told_once() {
        let (mut first, track) = ends(&events(1), Earlier::new());
        lose(&mut first, track, 0, 7);
        let reached = first.into_parts().2;
        let (mut second, track) = ends(&events(1), reached);
        lose(&mut second, track, 0, 7);
        put(&mut second, track, &[10]);
        lose(&mut second, track, 8, 2);
        let written = second.into_parts().0;
        assert_eq!((written.gaps, written.starts), (vec![(1, 2)], vec![10]));
    }

    #[test]
    fn a_new_sample_within_the_last_tick_is_written() {
        // four samples in a tick
        let fine = Ratio64::new(1, 4).expect("a period");
        let run = |earlier: Earlier, at: i64, values: &[i16]| {
            let (mut ends, track) = ends(&series_of(1, fine), earlier);
            ends.writer().period = Some(fine);
            ends.start_samples(track, SeriesGrid::start(0, at, Magnitude::ONE)).expect("a grid");
            ends.push_samples(track, values).expect("samples");
            let (written, _, reached) = ends.into_parts();
            (written.samples.into_iter().map(|(_, value)| value).collect::<Vec<_>>(), reached)
        };
        let (written, reached) = run(Earlier::new(), 100, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(written, [1, 2, 3, 4, 5, 6]);
        assert_eq!(run(reached.clone(), 101, &[7, 8, 9]).0, [7, 8, 9], "it goes on after the last one");
        assert_eq!(run(reached.clone(), 101, &[6, 7, 8]).0, [7, 8], "at the last one");
        assert_eq!(run(reached, 100, &[1, 2, 3, 4, 5, 6, 7, 8]).0, [7, 8], "at the first one");
    }

    #[test]
    fn an_item_of_the_run_before_is_not_written_again() {
        let (mut first, track) = ends(&events(1), Earlier::new());
        put(&mut first, track, &[10, 20, 20]);
        let (written, _, reached) = first.into_parts();
        assert_eq!(written.starts, [10, 20, 20]);

        // the track has another number after the restart, and a third item at the last start is new
        let (mut second, track) = ends(&events(7), reached);
        put(&mut second, track, &[10, 20, 20, 20]);
        let (written, _, reached) = second.into_parts();
        assert_eq!(written.starts, [20]);

        let (mut third, track) = ends(&events(2), reached);
        put(&mut third, track, &[20, 20, 20, 20, 30]);
        assert_eq!(third.into_parts().0.starts, [20, 30], "the items of all runs before count");
    }

    #[test]
    fn a_sample_of_the_run_before_is_not_written_again_and_the_times_stay() {
        let all = [1_i16, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let grid = SeriesGrid::start(0, 100, Magnitude::ONE);
        let (mut whole, track) = ends(&series(1), Earlier::new());
        whole.start_samples(track, grid).expect("a grid");
        whole.push_samples(track, &all).expect("samples");
        let whole = whole.into_parts().0.samples;

        let (mut first, track) = ends(&series(1), Earlier::new());
        first.start_samples(track, grid).expect("a grid");
        first.push_samples(track, &all[..6]).expect("samples");
        let (mut both, _, reached) = first.into_parts();

        let (mut second, track) = ends(&series(3), reached);
        second.start_samples(track, grid).expect("a grid");
        second.push_samples(track, &all[..4]).expect("samples");
        second.push_samples(track, &all[4..]).expect("samples");
        let second = second.into_parts().0;
        assert_eq!(second.grids, 1);
        both.samples.extend(second.samples);
        assert_eq!(both.samples, whole);
    }

    #[test]
    fn a_dropped_writer_goes_home() {
        let home = Home::default();
        drop(Ends::with_home(Written::default(), Earlier::new(), Arc::clone(&home)));
        assert!(take_home(&home).is_some());
        let ends = Ends::with_home(Written::default(), Earlier::new(), Arc::clone(&home));
        drop(ends.into_parts());
        assert!(take_home(&home).is_none(), "one that was given away does not");
    }
}
