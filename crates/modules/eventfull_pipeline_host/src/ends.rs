//! What a job wrote: how its tracks ended, and how far each of them came.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use eventfull_feed::{EventRef, FeedSample, TrackForm, TrackShape, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late};
use eventfull_time::Tick;
use wire_weaver::shrink_wrap::prelude::*;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, SeriesGrid, TrackId, TrackNum};

/// The last items of a track that came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reached {
    /// The start of the last one, in ticks.
    last: i64,
    /// How many start there.
    count: u64,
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
/// how the same ones are known.
pub struct Ends<W> {
    /// None once it is given away
    writer: Option<W>,
    how: Option<HowOwned>,
    earlier: Earlier,
    tracks: BTreeMap<TrackNum, Track>,
    home: Home<W>,
}

/// A track that is written.
struct Track {
    id: TrackId,
    /// None for a track of events
    series: Option<Series>,
    /// The number of its next item, those left out counted too
    next: ItemNum,
    /// How many were left out
    left_out: u64,
    /// What is left out: every item before the last of the runs before, and as many as they have at its start
    again: Option<Reached>,
    /// None before anything came out
    reached: Option<Reached>,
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
            TrackShape::Events { .. } => None,
        };
        Self {
            id: form.id,
            series,
            next: ItemNum::ZERO,
            left_out: 0,
            again: earlier,
            reached: earlier,
        }
    }

    /// Whether an event that starts at `start` is new.
    fn is_new(&mut self, start: i64) -> bool {
        let Some(again) = &mut self.again else { return true };
        match start.cmp(&again.last) {
            Ordering::Less => false,
            Ordering::Equal if again.count > 0 => {
                again.count -= 1;
                false
            }
            Ordering::Equal => true,
            Ordering::Greater => {
                self.again = None;
                true
            }
        }
    }

    /// `count` items are left out.
    fn leave_out(&mut self, count: u64) {
        self.left_out = self.left_out.saturating_add(count);
        self.pass(count);
    }

    fn pass(&mut self, count: u64) {
        self.next = self.next.checked_add(count).unwrap_or(self.next);
    }

    /// An item that starts at `start` is written.
    fn reach(&mut self, start: i64) {
        self.reached = Some(match self.reached {
            Some(Reached { last, count }) if last == start => Reached { last, count: count.saturating_add(1) },
            _ => Reached { last: start, count: 1 },
        });
    }

    /// How many of the next `count` samples the runs before have.
    fn samples_again(&mut self, count: u64) -> u64 {
        let (Some(again), Some(series)) = (self.again, &self.series) else {
            return 0;
        };
        let Some(grid) = series.grid else { return 0 };
        let is_again = |n: u64| {
            let tick = self.next.checked_add(n).and_then(|item| grid.tick(series.period, item));
            tick.is_some_and(|tick| tick <= again.last)
        };
        // the ticks rise: the samples to leave out come first
        let (mut from, mut to) = (0, count);
        while from < to {
            let middle = from.midpoint(to);
            if is_again(middle) {
                from = middle.saturating_add(1);
            } else {
                to = middle;
            }
        }
        if from < count {
            self.again = None;
        }
        from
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
        }
    }

    /// The writer, how the job ended (finished when no track says otherwise), and how far each track came by now.
    pub fn into_parts(mut self) -> (W, HowOwned, Earlier) {
        let how = self.how.take().unwrap_or(HowOwned::Finished);
        let mut reached = std::mem::take(&mut self.earlier);
        reached.extend(self.tracks.values().filter_map(|track| Some((track.id, track.reached?))));
        let writer = self.writer.take().expect("only this and the drop take it, and each is the last");
        (writer, how, reached)
    }

    fn writer(&mut self) -> &mut W {
        self.writer.as_mut().expect("it is given away only at the end")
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
        self.writer().poll_room(cx)
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), W::Error> {
        self.writer().define(definition)?;
        if let DescribeOwned::Track(def) = definition
            // the writer took it, so it reads; a track that would not is written as it comes
            && let Some(form) = definition.to_ww_bytes_owned().ok().and_then(|record| TrackForm::read(&record).ok())
            && self.tracks.get(&def.number).is_none_or(|track| track.id != form.id)
        {
            let earlier = self.earlier.get(&form.id).copied();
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
        if !t.is_new(item.start.0) {
            t.leave_out(1);
            return Ok(());
        }
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        writer.push(track, item)?;
        t.pass(1);
        t.reach(item.start.0);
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
        let again = t.samples_again(count);
        t.leave_out(again);
        let skipped = usize::try_from(again).unwrap_or(usize::MAX).saturating_mul(lanes);
        let new = values.get(skipped..).unwrap_or_default();
        if new.is_empty() {
            return Ok(());
        }
        if let Some((grid, period)) = t.series.as_ref().filter(|s| !s.is_told).and_then(|s| Some((s.grid?, s.period))) {
            writer.start_samples(track, t.writers_grid(grid, period))?;
        }
        writer.push_flagged(track, new, flags)?;
        t.pass(count.saturating_sub(again).saturating_sub(1));
        let last = t.series.as_mut().and_then(|series| {
            series.is_told = true;
            series.grid?.tick(series.period, t.next)
        });
        t.pass(1);
        if let Some(last) = last {
            t.reached = Some(Reached { last, count: 1 });
        }
        Ok(())
    }

    fn gap(&mut self, gap: Gap) -> Result<(), W::Error> {
        let writer = self.writer.as_mut().expect("it is given away only at the end");
        let Some(t) = self.tracks.get_mut(&gap.track) else {
            return writer.gap(gap);
        };
        if t.again.is_some() {
            // between items that a run before has, which has the gap too
            t.leave_out(gap.items);
            return Ok(());
        }
        writer.gap(Gap { first_item: ItemNum::new(t.writers_next()), ..gap })?;
        t.pass(gap.items);
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), W::Error> {
        self.writer().mark(track, until)
    }

    fn late(&mut self, late: Late) -> Result<(), W::Error> {
        self.writer().late(late)
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), W::Error> {
        self.how = Some(how.clone());
        self.writer().end(track, how)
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
                let tick = self.grid.expect("a grid first").tick(period(), item).expect("a tick");
                self.samples.push((tick, *value));
            }
            Ok(())
        }
        fn gap(&mut self, _: Gap) -> Result<(), Infallible> {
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
        let grid = GridDefOwned {
            channels: UNib32(1),
            period: period(),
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
            let item = EventRef {
                start: Tick(*start),
                end: Tick(*start),
                flags: 0,
                payload: &[],
                relations: &[],
            };
            ends.push(track, item).expect("it is written");
        }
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
