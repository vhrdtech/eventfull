//! The windows' counts from the starts of items in order, per channel, without a store.

use std::collections::VecDeque;
use std::num::NonZeroU32;

use eventfull_time::TickSpan;

use crate::settings::Windows;

/// Windows of the same count in a row, in order: what a [Counter] gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Items counted in each window.
    pub count: u32,
    /// The windows in a row with that count, at least 1.
    pub windows: u64,
}

/// Why a [Counter] refuses an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountError {
    /// An item starts before one given earlier: the input is not in order of start.
    Late,
    /// A window holds 2^32 items or more.
    Overflow,
    /// A window's start or index is past the range of 64-bit ticks.
    Range,
}

impl core::fmt::Display for CountError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Late => "an item starts before one given earlier",
            Self::Overflow => "a window holds 2^32 items or more",
            Self::Range => "a window past the range of 64-bit ticks",
        })
    }
}

impl std::error::Error for CountError {}

/// Where a [Counter] gives its windows.
pub trait CountSink {
    /// Why a window is not taken; a counter's own refusals are one too.
    type Error: From<CountError>;

    /// `windows` windows in a row from the one starting at tick `start`, whose counts per channel are `counts`: at
    /// least 1, more than 1 only for windows of no item.
    fn put(&mut self, start: i64, counts: &[u32], windows: u64) -> Result<(), Self::Error>;
}

impl CountSink for Vec<Counts> {
    type Error = CountError;

    /// The windows of a counter of one channel, joined to the last when its count is the same.
    fn put(&mut self, _start: i64, counts: &[u32], windows: u64) -> Result<(), CountError> {
        debug_assert!(counts.len() == 1, "counts of one channel go into a list of counts");
        let count = counts.first().copied().unwrap_or(0);
        match self.last_mut() {
            Some(last) if last.count == count => last.windows = last.windows.checked_add(windows).ok_or(CountError::Range)?,
            _ => self.push(Counts { count, windows }),
        }
        Ok(())
    }
}

/// The items in each window, counted per channel from their starts given in order.
///
/// Window `k` spans `[k * step, k * step + window)`. The windows given are those from the first that overlaps the
/// span, or holds the first item without one, to the last that overlaps the span, or starts at or before the last
/// item without one. A window is given once no later item can fall in it: once an item starts at or after its end.
/// Windows without items in a row come as one [Counts], however many.
///
/// The counts are kept in buckets of the window and step's greatest common divisor, those of the next window only:
/// at most [BUCKETS_MAX](crate::BUCKETS_MAX) of them a channel, however many items.
#[derive(Debug, Clone)]
pub struct Counter {
    windows: Windows,
    span: Option<TickSpan>,
    /// The first window; None before the first item without a span
    first: Option<i128>,
    /// The next window to give; None before the first item without a span
    next: Option<i128>,
    /// Values a bucket holds: one count a channel
    channels: usize,
    /// Items counted in buckets from the next window's first on, at most a window's buckets, a bucket's channels in a
    /// row
    buckets: VecDeque<u32>,
    /// The sum of `buckets` per channel: the next window's counts
    sums: Vec<u32>,
    /// The sum of `sums`: whether the next window holds an item
    total: u32,
    /// The start of the last item given
    last: Option<i64>,
}

impl Counter {
    /// No item counted yet, in `windows` over `span`, on one channel.
    pub fn new(windows: Windows, span: Option<TickSpan>) -> Self {
        Self::of_channels(windows, span, NonZeroU32::MIN)
    }

    /// No item counted yet, in `windows` over `span`, on `channels` channels.
    ///
    /// # Panics
    ///
    /// When the channels do not fit memory's addresses.
    pub fn of_channels(windows: Windows, span: Option<TickSpan>, channels: NonZeroU32) -> Self {
        let channels = usize::try_from(channels.get()).expect("channels fit memory");
        let mut c = Self {
            windows,
            span,
            first: None,
            next: None,
            channels,
            buckets: VecDeque::new(),
            sums: vec![0; channels],
            total: 0,
            last: None,
        };
        if let Some(s) = span {
            c.first = Some(c.first_over(s.start().0));
            c.next = c.first;
        }
        c
    }

    /// The tick the first window starts at; None until it is known, without a span before the first item.
    pub fn first_start(&self) -> Option<i64> {
        i64::try_from(self.first? * i128::from(self.windows.step)).ok()
    }

    /// The first window that ends after tick `t`: the smallest `k` with `k * step + window > t`.
    fn first_over(&self, t: i64) -> i128 {
        (i128::from(t) - i128::from(self.windows.window)).div_euclid(i128::from(self.windows.step)) + 1
    }

    /// The last window that starts at or before tick `t`.
    fn last_at(&self, t: i128) -> i128 {
        t.div_euclid(i128::from(self.windows.step))
    }

    /// The last window given: the span's last, or the one of the last item given; None without either.
    fn last_window(&self) -> Option<i128> {
        match (self.span, self.last) {
            (Some(s), _) => Some(self.last_at(i128::from(s.end().0) - 1)),
            (None, Some(t)) => Some(self.last_at(i128::from(t))),
            (None, None) => None,
        }
    }

    /// The item starting at `start`, counted on `channel` when one, after every item given before; each window it
    /// closes goes to `out`. An item that is not counted still closes the windows that end at or before it. A channel
    /// past the counter's is not counted.
    pub fn push<S: CountSink>(&mut self, start: i64, channel: Option<u32>, out: &mut S) -> Result<(), S::Error> {
        if self.last.is_some_and(|l| start < l) {
            return Err(CountError::Late.into());
        }
        self.last = Some(start);
        if self.first.is_none() {
            self.first = Some(self.first_over(start));
            self.next = self.first;
        }
        // every later item starts at or after this one: the windows that end by it are final
        let final_end = (i128::from(start) - i128::from(self.windows.window)).div_euclid(i128::from(self.windows.step));
        let through = match self.span {
            Some(_) => self.last_window().map_or(final_end, |l| l.min(final_end)),
            None => final_end,
        };
        self.give(through, out)?;
        let inside = self.span.is_none_or(|s| s.contains(eventfull_time::Tick(start)));
        if let Some(channel) = channel.and_then(|c| usize::try_from(c).ok()).filter(|c| *c < self.channels)
            && inside
        {
            self.count(start, channel)?;
        }
        Ok(())
    }

    /// Give every window left: no item comes after those given.
    pub fn finish<S: CountSink>(&mut self, out: &mut S) -> Result<(), S::Error> {
        match self.last_window() {
            Some(last) => self.give(last, out),
            None => Ok(()),
        }
    }

    /// Count an item starting at `start` on `channel` in the next window's buckets.
    fn count(&mut self, start: i64, channel: usize) -> Result<(), CountError> {
        let Some(next) = self.next else { return Ok(()) };
        let (bucket, per_step) = (i128::from(self.windows.bucket), i128::from(self.windows.step / self.windows.bucket));
        let at = i128::from(start).div_euclid(bucket) - next * per_step;
        // under 0: between two windows, a step longer than the window
        let Ok(at) = usize::try_from(at) else { return Ok(()) };
        debug_assert!(
            u64::try_from(at).is_ok_and(|at| at < self.windows.window / self.windows.bucket),
            "a counted item falls in the next window: the windows ending by it were given"
        );
        let sum = self.sums.get_mut(channel).ok_or(CountError::Range)?;
        *sum = sum.checked_add(1).ok_or(CountError::Overflow)?;
        self.total = self.total.checked_add(1).ok_or(CountError::Overflow)?;
        let cell = at * self.channels + channel;
        if self.buckets.len() <= cell {
            self.buckets.resize((at + 1) * self.channels, 0);
        }
        if let Some(b) = self.buckets.get_mut(cell) {
            *b += 1;
        }
        Ok(())
    }

    /// Give the windows from the next through window `through`.
    fn give<S: CountSink>(&mut self, through: i128, out: &mut S) -> Result<(), S::Error> {
        let Some(mut next) = self.next else { return Ok(()) };
        let per_step = usize::try_from(self.windows.step / self.windows.bucket).map_err(|_e| CountError::Range)?;
        while next <= through {
            let start = i64::try_from(next * i128::from(self.windows.step)).map_err(|_e| CountError::Range)?;
            if self.total == 0 {
                // no item in the buckets held: every window through `through` is empty
                let windows = u64::try_from(through - next + 1).map_err(|_e| CountError::Range)?;
                out.put(start, &self.sums, windows)?;
                self.buckets.clear();
                next = through + 1;
                break;
            }
            out.put(start, &self.sums, 1)?;
            // the buckets before the following window's first leave: all of them for a step not under the window
            let leaving = (per_step * self.channels).min(self.buckets.len());
            for (i, count) in self.buckets.drain(..leaving).enumerate() {
                if let Some(sum) = self.sums.get_mut(i % self.channels) {
                    *sum -= count;
                }
                self.total -= count;
            }
            next += 1;
        }
        self.next = Some(next);
        Ok(())
    }
}
