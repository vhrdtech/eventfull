//! Windows of a fixed length over samples.

use std::collections::VecDeque;

use eventfull_feed::FeedSample;
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{ItemNum, TrackNum};

use crate::{Result, Samples, failed};

/// The longest window, and the longest step between two, in samples.
pub const WINDOW_MAX: u32 = 1 << 20;
/// The most bytes one window has, all channels together.
pub const WINDOW_BYTES_MAX: Bytes<u64> = Bytes::new(64 << 20);

/// Cuts the samples of one track into windows of a fixed length, as a mean or an FFT needs them.
///
/// The windows are the same however the samples are cut into batches: one may begin in one batch and end in a later one.
/// Samples that do not follow those before, in number or in time, begin anew, and a window that was not full is left out.
/// So no window reaches over a gap.
///
/// An input that takes several tracks needs one for each. The numbers are as they are stored: where [Samples::scale]
/// changes within a stretch, a window may hold numbers of both scales.
#[derive(Debug, Clone)]
pub struct Windows<T> {
    /// In samples
    len: usize,
    /// In samples
    step: usize,
    /// The numbers of one sample; 0 before the first
    lanes: usize,
    /// What is still needed. The first of it begins a window
    held: Vec<T>,
    /// The samples to leave out before the next window begins, where the step is longer than a window
    skip: usize,
    /// The starts of the windows that are not full, one `step` after the other from the first held sample on
    open: VecDeque<Tick>,
    /// The start and the end of the windows that the last call gave
    full: Vec<(Tick, Tick)>,
    next: Option<Next>,
}

/// The sample that goes on after the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Next {
    track: TrackNum,
    number: ItemNum,
    tick: Tick,
}

/// A full window of samples.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window<'a, T> {
    /// The time of its first sample.
    pub start: Tick,
    /// The time of the sample after its last one.
    pub end: Tick,
    /// Its numbers, the channels interleaved, a complex number as its two parts.
    pub values: &'a [T],
}

impl<T: FeedSample> Windows<T> {
    /// Windows of `len` samples, each `step` samples after the one before. They overlap where `step` is less than `len`,
    /// and leave samples out where it is more.
    ///
    /// # Errors
    ///
    /// One of them is 0 or more than [WINDOW_MAX].
    pub fn new(len: u32, step: u32) -> Result<Self> {
        let count = |samples: u32| match usize::try_from(samples) {
            Ok(count) if (1..=WINDOW_MAX).contains(&samples) => Ok(count),
            _ => Err(failed(format!("A window and its step have 1 to {WINDOW_MAX} samples."))),
        };
        Ok(Self {
            len: count(len)?,
            step: count(step)?,
            lanes: 0,
            held: Vec::new(),
            skip: 0,
            open: VecDeque::new(),
            full: Vec::new(),
            next: None,
        })
    }

    /// Takes the next samples, and gives the windows that they fill.
    ///
    /// # Errors
    ///
    /// The samples are not of type `T`, are of another track than those before, or a window of them has more than
    /// [WINDOW_BYTES_MAX].
    pub fn over<'a>(&'a mut self, samples: &Samples<'_>) -> Result<impl Iterator<Item = Window<'a, T>> + use<'a, T>> {
        self.drop_given();
        self.take(samples)?;
        let this: &'a Self = self;
        // never 0, which would panic: without a number in a sample nothing is held, and there is no window
        let numbers = |samples: usize| samples.saturating_mul(this.lanes).max(1);
        let parts = this.held.windows(numbers(this.len)).step_by(numbers(this.step));
        let times = this.full.iter().copied();
        Ok(times.zip(parts).map(|((start, end), values)| Window { start, end, values }))
    }

    /// The start of the oldest window that is not full: an item made of it is still to come, so
    /// [hold](crate::Outputs::hold) needs it.
    pub fn open(&self) -> Option<Tick> {
        self.open.front().copied()
    }

    /// Leaves out the windows that are not full, and begins anew with the next sample. [Pipeline::gap](crate::Pipeline::gap)
    /// calls it, so that [open](Self::open) says nothing of before the gap.
    pub fn clear(&mut self) {
        self.held.clear();
        self.open.clear();
        self.full.clear();
        self.skip = 0;
        self.next = None;
    }

    /// Drops the samples that no later window needs.
    fn drop_given(&mut self) {
        let past = self.step.saturating_mul(self.full.len());
        self.full.clear();
        let here = past.min(self.count());
        self.held.drain(..here.saturating_mul(self.lanes));
        self.skip = self.skip.saturating_add(past.saturating_sub(here));
    }

    /// The samples held.
    fn count(&self) -> usize {
        self.held.len().checked_div(self.lanes).unwrap_or(0)
    }

    fn take(&mut self, samples: &Samples<'_>) -> Result<()> {
        let values = samples.values::<T>()?;
        let (track, number, tick) = (samples.track(), samples.number(0), samples.tick(0)?);
        if self.next.is_some_and(|next| next.track != track) {
            return Err(failed("The module is faulty: it cuts windows out of several tracks at once."));
        }
        if self.next.is_none_or(|next| Some(next.number) != number || next.tick != tick) {
            self.clear();
        }
        self.lanes = values.len().checked_div(samples.len()).unwrap_or(0);
        let window = self.len.saturating_mul(self.lanes).saturating_mul(size_of::<T>());
        if u64::try_from(window).is_ok_and(|window| window > WINDOW_BYTES_MAX.get()) {
            return Err(failed(format!("A window has more than {} MiB.", WINDOW_BYTES_MAX.get() >> 20)));
        }

        let before = self.count();
        let skipped = self.skip.min(samples.len());
        self.skip = self.skip.saturating_sub(skipped);
        self.held.extend_from_slice(values.get(skipped.saturating_mul(self.lanes)..).unwrap_or_default());
        let count = self.count();
        // the held sample `at`, one of this batch or the one after it
        let tick = |at: usize| samples.tick(at.saturating_sub(before).saturating_add(skipped));

        let mut start = self.open.len().saturating_mul(self.step);
        while start < count {
            self.open.push_back(tick(start)?);
            start = start.saturating_add(self.step);
        }
        let mut end = self.len;
        while end <= count
            && let Some(start) = self.open.pop_front()
        {
            self.full.push((start, tick(end)?));
            end = end.saturating_add(self.step);
        }
        let next = samples.len();
        self.next = match samples.number(next) {
            Some(number) => Some(Next { track, number, tick: samples.tick(next)? }),
            None => None,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use eventfull_feed::{SampleBatch, SampleFlags};
    use ww_tape::samples::Scalar;
    use ww_tape::{ElementDesc, Magnitude, Ratio64, SampleShape, SeriesGrid};

    use super::*;

    /// A window as its start, its end and its numbers.
    type Given = (i64, i64, Vec<i16>);

    /// The ticks between two samples: no whole number.
    fn period() -> Ratio64 {
        Ratio64::new(8, 30).expect("a period")
    }

    /// `values` from sample `first` on, of `lanes` numbers each, on `grid`.
    fn batch(track: u32, grid: SeriesGrid, first: u64, lanes: u32, values: &[i16]) -> SampleBatch {
        let first_item = ItemNum::new(first);
        SampleBatch {
            track: TrackNum::new(track),
            first_item,
            first_tick: grid.tick(period(), first_item).expect("a tick"),
            grid,
            shape: SampleShape::new(ElementDesc::of_scalar(Scalar::I16, lanes), 1),
            values: i16::wrap(values.to_vec()),
            flags: SampleFlags::default(),
        }
    }

    fn over(windows: &mut Windows<i16>, batch: &SampleBatch) -> Vec<Given> {
        let samples = Samples::of(batch, period(), &(0..batch.len()));
        let given = windows.over(&samples).expect("the windows");
        given.map(|window| (window.start.0, window.end.0, window.values.to_vec())).collect()
    }

    /// The windows of `values`, a stretch that begins with sample `first` at `tick`, cut into batches of `size` samples.
    fn stretch(windows: &mut Windows<i16>, (first, tick): (u64, i64), lanes: u32, values: &[i16], size: usize) -> Vec<Given> {
        let grid = SeriesGrid::start(first, tick, Magnitude::ONE);
        let parts = values.chunks(size * usize::try_from(lanes).expect("small"));
        let batches = parts.scan(first, |next, part| {
            let batch = batch(1, grid, *next, lanes, part);
            *next += u64::try_from(batch.len()).expect("small");
            Some(batch)
        });
        batches.flat_map(|batch| over(windows, &batch)).collect()
    }

    fn numbers(count: i16) -> Vec<i16> {
        (0..count).collect()
    }

    /// The tick of sample `at` of a stretch that begins at `tick`.
    fn tick(tick: i64, at: usize) -> i64 {
        tick + i64::try_from(at).expect("small") * 8 / 30
    }

    /// The same with the times counted from `tick`.
    fn since(tick: i64, given: Vec<Given>) -> Vec<Given> {
        given.into_iter().map(|(start, end, values)| (start - tick, end - tick, values)).collect()
    }

    #[test]
    fn windows_are_the_same_for_every_batch_size() {
        let values = numbers(50);
        for (len, step) in [(4, 4), (4, 1), (4, 3), (3, 7), (1, 1), (1, 20), (50, 50), (50, 1), (51, 1)] {
            // cut by hand
            let starts = (0..values.len()).step_by(step).filter(|start| start + len <= values.len());
            let expected: Vec<Given> = starts
                .map(|start| {
                    let window = values.iter().copied().skip(start).take(len);
                    (tick(1000, start), tick(1000, start + len), window.collect())
                })
                .collect();
            for size in 1..=values.len() {
                let count = |samples| u32::try_from(samples).expect("small");
                let mut windows = Windows::new(count(len), count(step)).expect("windows");
                let given = stretch(&mut windows, (0, 1000), 1, &values, size);
                assert_eq!(given, expected, "{len} samples every {step}, in batches of {size}");
            }
        }
    }

    #[test]
    fn a_window_has_all_numbers_of_its_samples() {
        let values = numbers(20);
        for size in 1..=10 {
            let mut windows = Windows::new(3, 3).expect("windows");
            let given = stretch(&mut windows, (0, 0), 2, &values, size);
            let given: Vec<_> = given.into_iter().map(|(.., values)| values).collect();
            assert_eq!(given, [numbers(6), (6..12).collect(), (12..18).collect()], "in batches of {size}");
        }
    }

    #[test]
    fn windows_begin_anew_after_a_gap() {
        let values = numbers(10);
        // the time makes a step, samples are missing, or another recording begins
        for (first, start) in [(10, 5000), (17, 1004), (0, 9000)] {
            // the step of 7 leaves samples out where the first stretch ends
            for (len, step) in [(4, 4), (3, 7)] {
                for size in 1..=values.len() {
                    let mut windows = Windows::new(len, step).expect("windows");
                    let one = stretch(&mut windows, (0, 1000), 1, &values, size);
                    let other = stretch(&mut windows, (first, start), 1, &values, size);
                    let what = format!("{len} every {step}, sample {first} at {start}, in batches of {size}");
                    assert_eq!(one.len(), 2, "{what}");
                    assert_eq!(since(start, other), since(1000, one), "{what}");
                }
            }
        }
    }

    #[test]
    fn the_oldest_window_that_is_not_full_is_told() {
        let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
        let mut windows = Windows::new(30, 15).expect("windows");
        assert_eq!(windows.open(), None, "nothing came");
        assert!(over(&mut windows, &batch(1, grid, 0, 1, &numbers(29))).is_empty(), "one sample is missing");
        assert_eq!(windows.open(), Some(Tick(0)));
        assert_eq!(over(&mut windows, &batch(1, grid, 29, 1, &[29])), [(0, 8, numbers(30))]);
        assert_eq!(windows.open(), Some(Tick(4)), "the second began at sample 15");
        windows.clear();
        assert_eq!(windows.open(), None);
        assert_eq!(
            over(&mut windows, &batch(1, grid, 30, 1, &numbers(30))),
            [(8, 16, numbers(30))],
            "it began with sample 30"
        );
    }

    #[test]
    fn what_cannot_be_cut_is_refused() {
        for (len, step) in [(0, 1), (1, 0), (WINDOW_MAX + 1, 1), (1, WINDOW_MAX + 1)] {
            assert!(Windows::<i16>::new(len, step).is_err(), "{len} every {step}");
        }
        let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
        let period = period();

        let mut windows = Windows::<i16>::new(4, 4).expect("windows");
        over(&mut windows, &batch(1, grid, 0, 1, &[1, 2]));
        let other = batch(2, grid, 2, 1, &[3, 4]);
        assert!(windows.over(&Samples::of(&other, period, &(0..2))).is_err(), "another track");

        let mut floats = Windows::<f32>::new(4, 4).expect("windows");
        assert!(floats.over(&Samples::of(&other, period, &(0..2))).is_err(), "another type");

        let wide = batch(1, grid, 0, 64, &[0; 64]);
        let mut windows = Windows::<i16>::new(WINDOW_MAX, 1).expect("windows");
        assert!(windows.over(&Samples::of(&wide, period, &(0..1))).is_err(), "128 MiB in a window");
    }
}
