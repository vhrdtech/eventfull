//! The windows' counts from the starts of items in order, without a store.

use std::collections::VecDeque;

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

/// The items in each window, counted from their starts given in order.
///
/// Window `k` spans `[k * step, k * step + window)`. The windows given are those from the first that overlaps the
/// span, or holds the first item without one, to the last that overlaps the span, or starts at or before the last
/// item without one. A window is given once no later item can fall in it: once an item starts at or after its end.
/// Windows without items in a row come as one [Counts], however many.
///
/// The counts are kept in buckets of the window and step's greatest common divisor, those of the next window only:
/// at most [BUCKETS_MAX](crate::BUCKETS_MAX) of them, however many items.
#[derive(Debug, Clone)]
pub struct Counter {
    windows: Windows,
    span: Option<TickSpan>,
    /// The first window; None before the first item without a span
    first: Option<i128>,
    /// The next window to give; None before the first item without a span
    next: Option<i128>,
    /// Items counted in buckets from the next window's first on, at most a window's buckets
    buckets: VecDeque<u32>,
    /// The sum of `buckets`: the next window's count
    sum: u32,
    /// The start of the last item given
    last: Option<i64>,
}

impl Counter {
    /// No item counted yet, in `windows` over `span`.
    pub fn new(windows: Windows, span: Option<TickSpan>) -> Self {
        let mut c = Self {
            windows,
            span,
            first: None,
            next: None,
            buckets: VecDeque::new(),
            sum: 0,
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

    /// The item starting at `start`, counted when `counted`, after every item given before; each window it closes is
    /// added to `out`. An item that is not counted still closes the windows that end at or before it.
    pub fn push(&mut self, start: i64, counted: bool, out: &mut Vec<Counts>) -> Result<(), CountError> {
        if self.last.is_some_and(|l| start < l) {
            return Err(CountError::Late);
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
        if counted && inside {
            self.count(start)?;
        }
        Ok(())
    }

    /// Give every window left: no item comes after those given.
    pub fn finish(&mut self, out: &mut Vec<Counts>) -> Result<(), CountError> {
        match self.last_window() {
            Some(last) => self.give(last, out),
            None => Ok(()),
        }
    }

    /// Count an item starting at `start` in the next window's buckets.
    fn count(&mut self, start: i64) -> Result<(), CountError> {
        let Some(next) = self.next else { return Ok(()) };
        let (bucket, per_step) = (i128::from(self.windows.bucket), i128::from(self.windows.step / self.windows.bucket));
        let at = i128::from(start).div_euclid(bucket) - next * per_step;
        // under 0: between two windows, a step longer than the window
        let Ok(at) = usize::try_from(at) else { return Ok(()) };
        debug_assert!(
            u64::try_from(at).is_ok_and(|at| at < self.windows.window / self.windows.bucket),
            "a counted item falls in the next window: the windows ending by it were given"
        );
        self.sum = self.sum.checked_add(1).ok_or(CountError::Overflow)?;
        if self.buckets.len() <= at {
            self.buckets.resize(at + 1, 0);
        }
        if let Some(b) = self.buckets.get_mut(at) {
            *b += 1;
        }
        Ok(())
    }

    /// Give the windows from the next through window `through`.
    fn give(&mut self, through: i128, out: &mut Vec<Counts>) -> Result<(), CountError> {
        let Some(mut next) = self.next else { return Ok(()) };
        let per_step = usize::try_from(self.windows.step / self.windows.bucket).map_err(|_e| CountError::Range)?;
        while next <= through {
            if self.sum == 0 {
                // no item in the buckets held: every window through `through` is empty
                let windows = u64::try_from(through - next + 1).map_err(|_e| CountError::Range)?;
                push(out, Counts { count: 0, windows })?;
                self.buckets.clear();
                next = through + 1;
                break;
            }
            push(out, Counts { count: self.sum, windows: 1 })?;
            // the buckets before the following window's first leave: all of them for a step not under the window
            for _ in 0..per_step.min(self.buckets.len()) {
                self.sum -= self.buckets.pop_front().unwrap_or(0);
            }
            next += 1;
        }
        self.next = Some(next);
        Ok(())
    }
}

/// Add `c` to `out`, joined to the last when its count is the same.
fn push(out: &mut Vec<Counts>, c: Counts) -> Result<(), CountError> {
    match out.last_mut() {
        Some(last) if last.count == c.count => last.windows = last.windows.checked_add(c.windows).ok_or(CountError::Range)?,
        _ => out.push(c),
    }
    Ok(())
}
