//! The rows of a table that a range of the axis across shows.

use std::num::NonZeroU32;
use std::ops::{ControlFlow, Range};

use eventfull_dataset::{
    CELLS_MAX, CellCount, ColumnFacts, ColumnIndex, DatasetError, Order, Page, RowCount, RowIndex, RowSet, TableSource, scan,
};

use crate::ValueRange;

/// The most runs of rows that are reduced one by one. A cloud of more is reduced as a whole.
const RUNS_MAX: u64 = 1 << 16;

/// The column of numbers that lies across.
#[derive(Clone, Copy)]
pub(super) struct AcrossColumn {
    pub(super) at: ColumnIndex,
    /// From its unit to the axis', above 0
    pub(super) by: f64,
    pub(super) facts: ColumnFacts,
}

/// Rows read for a plot.
pub(super) struct Shown {
    /// The rows of each part rise, and so do the parts
    pub(super) pages: Vec<Page>,
    /// The places among all rows read, rising, where a line begins anew: the row before is no neighbour, and a line
    /// from it would cross the plot where the table has none
    pub(super) starts: Vec<usize>,
}

/// Reads the cells `asked` of the first `count` rows of `source` that `range` shows, reduced to `buckets`, with the
/// rows just outside. No `across` stands for the rows themselves, no `range` for all.
pub(super) fn read(
    source: &dyn TableSource,
    asked: &[ColumnIndex],
    (across, count): (Option<AcrossColumn>, RowCount),
    range: Option<ValueRange>,
    buckets: NonZeroU32,
) -> Result<Shown, DatasetError> {
    let count = count.get();
    let inside = match (range, across) {
        (None, _) => 0..count,
        (Some(range), None) => places_in(range, count),
        (Some(range), Some(across)) => match across.facts.order {
            // a cell that is missing or infinite could stand anywhere in the order
            Order::Rising | Order::Falling if across.facts.missing.get() + across.facts.infinite.get() == 0 => {
                search(source, across, range, count)?
            }
            _ => return scattered(source, asked, across, (range, count), buckets),
        },
    };
    let rows = match range {
        Some(_) => inside.start.saturating_sub(1)..inside.end.saturating_add(1).min(count),
        None => inside,
    };
    Ok(Shown {
        pages: vec![source.reduced(asked, indexes(rows), buckets)?],
        starts: Vec::new(),
    })
}

fn indexes(rows: Range<u64>) -> Range<RowIndex> {
    RowIndex::new(rows.start)..RowIndex::new(rows.end)
}

/// The rows whose own place lies in `range`, row 0 at 0.
fn places_in(range: ValueRange, count: u64) -> Range<u64> {
    let end = ((range.hi.floor() + 1.0).max(0.0) as u64).min(count);
    (range.lo.ceil().max(0.0) as u64).min(end)..end
}

/// The rows of a column that rises or falls whose value lies in `range`, found by a few reads of one row.
fn search(source: &dyn TableSource, across: AcrossColumn, range: ValueRange, count: u64) -> Result<Range<u64>, DatasetError> {
    let falls = across.facts.order == Order::Falling;
    let before = |v: f64| if falls { v > range.hi } else { v < range.lo };
    let not_after = |v: f64| if falls { v >= range.lo } else { v <= range.hi };
    let start = first_not(source, across, 0..count, before)?;
    Ok(start..first_not(source, across, start..count, not_after)?)
}

/// The first of `rows` whose value is not `early`, where the early ones come first; their end where all are.
fn first_not(source: &dyn TableSource, across: AcrossColumn, rows: Range<u64>, early: impl Fn(f64) -> bool) -> Result<u64, DatasetError> {
    let (mut from, mut to) = (rows.start, rows.end);
    while from < to {
        let middle = from + (to - from) / 2;
        let page = source.rows(&[across.at], indexes(middle..middle + 1))?;
        let value = page.numbers(across.at).and_then(|v| v.first().copied());
        let value = value.ok_or_else(|| DatasetError::Damaged(format!("row {middle} is not there")))?;
        if early(value * across.by) {
            from = middle + 1;
        } else {
            to = middle;
        }
    }
    Ok(from)
}

/// Where a row lies beside a range.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lies {
    Below,
    Inside,
    Above,
    /// Its cell is missing
    Nowhere,
}

impl Lies {
    fn of(v: f64, range: ValueRange) -> Self {
        if v.is_nan() {
            Self::Nowhere
        } else if v < range.lo {
            Self::Below
        } else if v > range.hi {
            Self::Above
        } else {
            Self::Inside
        }
    }

    /// Whether a line between two rows, one after the other, is seen in the range. One beside a gap is taken in too: it
    /// says that the line ends there.
    fn joins(self, other: Self) -> bool {
        self == Self::Inside || other == Self::Inside || matches!((self, other), (Self::Below, Self::Above) | (Self::Above, Self::Below))
    }
}

/// A row that a range shows, itself or a line to it.
#[derive(Clone, Copy)]
struct Seen {
    row: u64,
    /// Which run it is of: rows one after the other, joined by lines that are seen
    run: u64,
    /// Whether the row before is of the same run
    before: bool,
    /// Whether the row after is
    after: bool,
}

/// Goes along the rows of a table and tells which are seen, each once the row after it is known.
struct Walk {
    range: ValueRange,
    by: f64,
    /// The last row, where it lies, and whether it is joined to the one before
    last: Option<(u64, Lies, bool)>,
    run: u64,
}

impl Walk {
    fn new(range: ValueRange, by: f64) -> Self {
        Self { range, by, last: None, run: 0 }
    }

    /// Takes in the next row; gives the one before if it is seen.
    fn next(&mut self, row: u64, across: f64) -> Option<Seen> {
        let lies = Lies::of(across * self.by, self.range);
        let joined = self.last.is_some_and(|(_, last, _)| last.joins(lies));
        let seen = self.seen(joined);
        self.last = Some((row, lies, joined));
        seen
    }

    /// The last row, if it is seen, `after` telling whether it is joined to a row after it.
    fn seen(&mut self, after: bool) -> Option<Seen> {
        let (row, lies, before) = self.last?;
        let seen = (before || after || lies == Lies::Inside).then_some(Seen { row, run: self.run, before, after });
        if seen.is_some() && !after {
            self.run += 1;
        }
        seen
    }
}

/// The rows that `range` shows of a column in no order, wherever they are in the table: all of the column is read.
fn scattered(
    source: &dyn TableSource,
    asked: &[ColumnIndex],
    across: AcrossColumn,
    (range, count): (ValueRange, u64),
    buckets: NonZeroU32,
) -> Result<Shown, DatasetError> {
    let runs_max = u64::from(buckets.get()).min(RUNS_MAX);
    let (mut runs, mut total) = (Vec::<Range<u64>>::new(), 0_u64);
    let mut walk = Walk::new(range, across.by);
    let mut see = |seen: Seen| {
        total += 1;
        match runs.last_mut() {
            Some(run) if seen.before && seen.run < runs_max => run.end = seen.row + 1,
            _ if seen.run < runs_max => runs.push(seen.row..seen.row + 1),
            _ => {}
        }
    };
    scan(source, &[across.at], indexes(0..count), |page| {
        for (row, v) in page.rows().iter().zip(page.numbers(across.at).unwrap_or_default()) {
            walk.next(row.get(), *v).into_iter().for_each(&mut see);
        }
        ControlFlow::Continue(())
    })?;
    walk.seen(false).into_iter().for_each(&mut see);
    if walk.run > runs_max {
        return cloud(source, asked, across, (range, count), total.div_ceil(u64::from(buckets.get())));
    }
    // a loop driven up and down is a few long runs: each is a line of its own
    let mut shown = Shown {
        pages: Vec::with_capacity(runs.len()),
        starts: Vec::with_capacity(runs.len()),
    };
    let mut rows = 0;
    for run in runs {
        let share = (u128::from(buckets.get()) * u128::from(run.end - run.start)).div_ceil(u128::from(total.max(1)));
        let share = u32::try_from(share).ok().and_then(NonZeroU32::new).unwrap_or(buckets);
        let page = source.reduced(asked, indexes(run), share)?;
        shown.starts.push(rows);
        rows += page.len();
        check_cells(rows, asked.len())?;
        shown.pages.push(page);
    }
    Ok(shown)
}

/// The row of the least and the greatest number of one column in one stretch, and the first without one.
#[derive(Clone, Copy, Default)]
struct Peaks {
    least: Option<(f64, Seen)>,
    most: Option<(f64, Seen)>,
    missing: Option<Seen>,
}

impl Peaks {
    fn see(&mut self, v: f64, seen: Seen) {
        if v.is_nan() {
            self.missing.get_or_insert(seen);
        } else if v.is_finite() {
            if self.least.is_none_or(|(least, _)| v < least) {
                self.least = Some((v, seen));
            }
            if self.most.is_none_or(|(most, _)| v > most) {
                self.most = Some((v, seen));
            }
        }
    }
}

/// The rows chosen of a cloud, with the run of each.
struct Chosen {
    /// What the stretch being read holds, a column each
    peaks: Vec<Peaks>,
    /// Rows seen so far
    seen: u64,
    rows_each: u64,
    rows: Vec<(u64, u64)>,
}

impl Chosen {
    /// Takes in a row with its number in each column.
    fn see(&mut self, seen: Seen, numbers: &[f64]) -> Result<(), DatasetError> {
        if self.seen > 0 && self.seen.is_multiple_of(self.rows_each) {
            self.close()?;
        }
        self.seen += 1;
        self.peaks.iter_mut().zip(numbers).for_each(|(peaks, v)| peaks.see(*v, seen));
        Ok(())
    }

    /// Ends a stretch: its peaks and gaps are chosen, each with the rows it is joined to.
    fn close(&mut self) -> Result<(), DatasetError> {
        let from = self.rows.len();
        for peaks in &mut self.peaks {
            let Peaks { least, most, missing } = std::mem::take(peaks);
            for seen in [least.map(|(_, seen)| seen), most.map(|(_, seen)| seen), missing].into_iter().flatten() {
                let first = if seen.before { seen.row - 1 } else { seen.row };
                let last = if seen.after { seen.row + 1 } else { seen.row };
                self.rows.extend((first..=last).map(|row| (row, seen.run)));
            }
        }
        if let Some(new) = self.rows.get_mut(from..) {
            new.sort_unstable();
        }
        self.rows.dedup();
        check_cells(self.rows.len(), self.peaks.len())
    }
}

/// A cloud: more short runs than there are buckets. The rows seen are cut into stretches of `rows_each`, and each gives
/// the rows of the least and the greatest number of each column and its first gap, with the rows they are joined to.
fn cloud(
    source: &dyn TableSource,
    asked: &[ColumnIndex],
    across: AcrossColumn,
    (range, count): (ValueRange, u64),
    rows_each: u64,
) -> Result<Shown, DatasetError> {
    let mut chosen = Chosen {
        peaks: vec![Peaks::default(); asked.len()],
        seen: 0,
        rows_each: rows_each.max(1),
        rows: Vec::new(),
    };
    let mut walk = Walk::new(range, across.by);
    // the numbers of the row before, which is told only now
    let mut before = vec![f64::NAN; asked.len()];
    let mut fits = Ok(());
    scan(source, asked, indexes(0..count), |page| {
        let columns: Vec<_> = page.columns().iter().map(|(_, values)| values.numbers().unwrap_or_default()).collect();
        for ((at, row), x) in page.rows().iter().enumerate().zip(page.numbers(across.at).unwrap_or_default()) {
            if let Some(seen) = walk.next(row.get(), *x) {
                fits = chosen.see(seen, &before);
                if fits.is_err() {
                    return ControlFlow::Break(());
                }
            }
            for (before, numbers) in before.iter_mut().zip(&columns) {
                *before = numbers.get(at).copied().unwrap_or(f64::NAN);
            }
        }
        ControlFlow::Continue(())
    })?;
    fits?;
    if let Some(seen) = walk.seen(false) {
        chosen.see(seen, &before)?;
    }
    chosen.close()?;
    let mut rows = chosen.rows;
    rows.sort_unstable();
    rows.dedup();
    let page = source.picked(asked, &rows.iter().map(|(row, _)| RowIndex::new(*row)).collect::<RowSet>())?;
    if page.len() != rows.len() {
        return Err(DatasetError::Damaged("rows read before are not there any more".into()));
    }
    let new = rows.windows(2).enumerate().filter(|(_, two)| matches!(two, [(_, a), (_, b)] if a != b));
    let starts = new.map(|(at, _)| at + 1).collect();
    Ok(Shown { pages: vec![page], starts })
}

/// Refuses more cells than one read gives, also where several reads add up to them.
fn check_cells(rows: usize, columns: usize) -> Result<(), DatasetError> {
    let asked = CellCount::new((rows as u64).saturating_mul(columns as u64));
    if asked > CELLS_MAX {
        Err(DatasetError::TooMany { asked, max: CELLS_MAX })
    } else {
        Ok(())
    }
}
