//! What was counted along time, in columns: [Columns].

use std::ops::Range;

/// Columns a track's time is cut into at most.
pub const COLUMNS_MAX: usize = 1024;

/// What a column holds of one row, folded with its neighbour's when columns grow wider.
pub trait Fold: Clone + Default {
    /// Take in what `other`, a later column, holds.
    fn fold(&mut self, other: &Self);
}

/// Numbers of one column: how many, their least and most, sum and sum of squares.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stat {
    count: u64,
    least: f64,
    most: f64,
    sum: f64,
    squares: f64,
}

impl Stat {
    /// Take in the finite number `x`, `times` times.
    #[expect(clippy::cast_precision_loss, reason = "a count under 2^53")]
    pub(crate) fn add(&mut self, x: f64, times: u64) {
        let n = times as f64;
        self.fold(&Self { count: times, least: x, most: x, sum: x * n, squares: x * x * n });
    }

    /// Finite numbers in it.
    pub fn count(&self) -> u64 {
        self.count
    }

    /// The least; None without a number.
    pub fn least(&self) -> Option<f64> {
        (self.count > 0).then_some(self.least)
    }

    /// The greatest; None without a number.
    pub fn most(&self) -> Option<f64> {
        (self.count > 0).then_some(self.most)
    }

    /// The mean, by a plain sum; None without a number.
    #[expect(clippy::cast_precision_loss, reason = "a count under 2^53")]
    pub fn mean(&self) -> Option<f64> {
        (self.count > 0).then(|| self.sum / self.count as f64)
    }

    /// The root of the mean square; None without a number.
    #[expect(clippy::cast_precision_loss, reason = "a count under 2^53")]
    pub fn rms(&self) -> Option<f64> {
        (self.count > 0).then(|| libm::sqrt(self.squares / self.count as f64))
    }
}

impl Fold for Stat {
    fn fold(&mut self, other: &Self) {
        if other.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = *other;
            return;
        }
        self.count += other.count;
        self.least = self.least.min(other.least);
        self.most = self.most.max(other.most);
        self.sum += other.sum;
        self.squares += other.squares;
    }
}

/// The mean of the cells under one point of a grid's picture.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mean {
    count: u64,
    sum: f64,
}

impl Mean {
    pub(crate) fn add(&mut self, x: f64) {
        self.count += 1;
        self.sum += x;
    }

    /// The mean; None without a finite number.
    #[expect(clippy::cast_precision_loss, reason = "a count under 2^53")]
    pub fn mean(&self) -> Option<f64> {
        (self.count > 0).then(|| self.sum / self.count as f64)
    }
}

impl Fold for Mean {
    fn fold(&mut self, other: &Self) {
        self.count += other.count;
        self.sum += other.sum;
    }
}

/// The items that start in one column of an events track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Starts {
    count: u64,
    /// The latest end, where the count is above 0
    end: i64,
}

impl Starts {
    pub(crate) fn add(&mut self, end: i64) {
        self.fold(&Self { count: 1, end });
    }

    /// Items that start in it.
    pub fn count(&self) -> u64 {
        self.count
    }

    /// The tick the last of them ends at; None without an item.
    pub fn end(&self) -> Option<i64> {
        (self.count > 0).then_some(self.end)
    }
}

impl Fold for Starts {
    fn fold(&mut self, other: &Self) {
        if other.count > 0 {
            self.end = if self.count > 0 { self.end.max(other.end) } else { other.end };
            self.count += other.count;
        }
    }
}

/// A track's time in at most [COLUMNS_MAX] columns of one width, each with a `T` for every row.
///
/// The width is a power of two of the track's ticks and doubles as the track grows, so what a column holds depends on
/// the track alone, not on the pieces it was counted in.
#[derive(Debug, Clone, PartialEq)]
pub struct Columns<T> {
    /// Ticks a column spans, as a power of two
    shift: u32,
    /// The first column's number: its first tick over the width
    first: i64,
    rows: usize,
    /// Column after column
    cells: Vec<T>,
    /// The first and the last tick counted
    span: Option<(i64, i64)>,
}

impl<T: Fold> Columns<T> {
    /// No column yet, of `rows` rows; a column spans `ticks_min` ticks at least.
    pub(crate) fn new(rows: usize, ticks_min: u64) -> Self {
        Self {
            shift: ticks_min.max(1).checked_next_power_of_two().map_or(62, u64::trailing_zeros).min(62),
            first: 0,
            rows: rows.max(1),
            cells: Vec::new(),
            span: None,
        }
    }

    /// Columns held.
    pub fn len(&self) -> usize {
        self.cells.len() / self.rows
    }

    /// Whether nothing was counted.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Rows of a column.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Ticks a column spans.
    pub fn width(&self) -> u64 {
        1 << self.shift
    }

    /// The ticks of column `at`, the first of them and past the last.
    pub fn ticks(&self, at: usize) -> Range<i64> {
        let edge = |i: i64| i64::try_from(i128::from(i) << self.shift).unwrap_or(if i < 0 { i64::MIN } else { i64::MAX });
        let i = self.first.saturating_add(i64::try_from(at).unwrap_or(i64::MAX));
        edge(i)..edge(i.saturating_add(1))
    }

    /// The first and the last tick counted: a column's edges may lie past them. None before the first.
    pub fn span(&self) -> Option<(i64, i64)> {
        self.span
    }

    /// The columns in order, each its rows.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &[T]> {
        self.cells.chunks_exact(self.rows)
    }

    /// The tick past the column that would hold `tick`.
    pub(crate) fn past(&self, tick: i64) -> i64 {
        let past = (i128::from(tick >> self.shift) + 1) << self.shift;
        i64::try_from(past).unwrap_or(i64::MAX)
    }

    /// The rows of the column that holds `tick`, made where there is none yet.
    pub(crate) fn at(&mut self, tick: i64) -> &mut [T] {
        self.cover(tick, tick);
        let i = usize::try_from((tick >> self.shift) - self.first).expect("covered") * self.rows;
        self.cells.get_mut(i..i + self.rows).expect("covered")
    }

    /// Have a column for every tick from `from` to `to`, wider ones where they would be too many.
    pub(crate) fn cover(&mut self, from: i64, to: i64) {
        let (first, last) = self.span.unwrap_or((from, from));
        self.span = Some((first.min(from), last.max(to)));
        loop {
            let (mut lo, mut hi) = (from >> self.shift, to.max(from) >> self.shift);
            if !self.cells.is_empty() {
                lo = lo.min(self.first);
                hi = hi.max(self.first.saturating_add(i64::try_from(self.len()).unwrap_or(i64::MAX) - 1));
            }
            let columns = i128::from(hi) - i128::from(lo) + 1;
            if columns > COLUMNS_MAX as i128 {
                self.widen();
                continue;
            }
            if self.cells.is_empty() {
                self.first = lo;
            }
            let before = usize::try_from(self.first - lo).expect("at most COLUMNS_MAX") * self.rows;
            if before > 0 {
                self.cells.splice(0..0, std::iter::repeat_n(T::default(), before));
                self.first = lo;
            }
            let columns = usize::try_from(columns).expect("at most COLUMNS_MAX");
            self.cells.resize(columns * self.rows, T::default());
            return;
        }
    }

    /// Make each column twice as wide.
    fn widen(&mut self) {
        let first = self.first >> 1;
        let mut wide: Vec<T> = Vec::with_capacity(self.cells.len() / 2 + 2 * self.rows);
        for (i, column) in (self.first..).zip(self.cells.chunks_exact(self.rows)) {
            let at = usize::try_from((i >> 1) - first).expect("from the first on") * self.rows;
            match wide.get_mut(at..at + self.rows) {
                Some(rows) => rows.iter_mut().zip(column).for_each(|(a, b)| a.fold(b)),
                None => wide.extend_from_slice(column),
            }
        }
        (self.first, self.cells) = (first, wide);
        self.shift += 1;
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use super::*;

    /// The columns by their first tick, those with a number.
    fn counts(c: &Columns<Stat>) -> Vec<(i64, u64)> {
        let all = c.iter().enumerate().map(|(i, rows)| (c.ticks(i).start, rows[0].count()));
        all.filter(|(_, n)| *n > 0).collect()
    }

    #[test]
    fn columns_depend_on_the_ticks_and_not_on_their_order() {
        let ticks = [-5_000i64, 0, 1, 77, 4_000, 900_000, 900_001];
        let of = |ticks: &mut dyn Iterator<Item = i64>| {
            let mut c = Columns::<Stat>::new(1, 1);
            ticks.for_each(|t| c.at(t)[0].add(t as f64, 1));
            c
        };
        let (forth, back) = (of(&mut ticks.into_iter()), of(&mut ticks.into_iter().rev()));
        assert_eq!(forth.width(), 1024, "905 000 ticks in at most 1024 columns");
        assert!(forth.len() <= COLUMNS_MAX);
        assert_eq!(counts(&forth), counts(&back));
        assert_eq!((forth.span(), back.span()), (Some((-5_000, 900_001)), Some((-5_000, 900_001))));
        assert_eq!(counts(&forth), [(-5_120, 1), (0, 3), (3_072, 1), (899_072, 2)]);
    }

    #[test]
    fn a_wider_column_holds_what_its_two_held() {
        let mut c = Columns::<Stat>::new(2, 1);
        c.at(0)[1].add(3.0, 1);
        c.at(1)[1].add(-4.0, 2);
        c.cover(0, 2_000);
        let rows = c.iter().next().expect("the first column");
        assert_eq!(rows[0], Stat::default());
        assert_eq!((rows[1].count(), rows[1].least(), rows[1].most()), (3, Some(-4.0), Some(3.0)));
        assert_eq!((rows[1].mean(), rows[1].rms()), (Some(-5.0 / 3.0), Some((41.0f64 / 3.0).sqrt())));
    }

    #[test]
    fn the_ends_of_time_are_columns_too() {
        let mut c = Columns::<Starts>::new(1, 100);
        assert_eq!(c.width(), 128);
        c.at(i64::MAX)[0].add(i64::MAX);
        c.at(i64::MIN)[0].add(5);
        assert_eq!(c.iter().map(|r| r[0].count()).sum::<u64>(), 2);
        assert_eq!((c.ticks(0).start, c.ticks(c.len() - 1).end), (i64::MIN, i64::MAX));
    }
}
