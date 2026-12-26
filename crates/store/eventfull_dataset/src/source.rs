//! A table to read, whatever holds it.

use std::num::{NonZeroU32, NonZeroU64};
use std::ops::{ControlFlow, Range};

use crate::page::{check_cells, held};
use crate::{ColumnFacts, ColumnIndex, Columns, Conditions, DatasetError, Page, READ_BYTES_MAX, RowCount, RowIndex, RowSet, Values};

/// The rows a scan reads at a time, of [TableSource::reduced] and its like as this trait gives them.
pub const SCAN_ROWS: RowCount = RowCount::new(4096);

/// Whether more rows may come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TableState {
    /// Someone is adding rows.
    Growing,
    /// Whoever wrote it said that it is whole.
    #[default]
    Finished,
    /// Whoever wrote it went away in the middle; the rows until then are here.
    EndedEarly,
}

/// A table to read: stored in a project, held in memory, or computed from another.
///
/// Every read may wait for a disk, so a window reads on a job's thread, never while it draws. Rows only ever come at
/// the end, and a cell never changes: what was read once stays right, and a caller takes [Self::row_count] once and
/// reads up to it.
///
/// A source has to say its columns, conditions and rows and read a range. The other reads follow from that one, and a
/// source that keeps summaries gives faster ones of its own with the same answers.
///
/// ```
/// # #[cfg(feature = "fakes")] {
/// use std::num::NonZeroU32;
/// use eventfull_dataset::{MemoryTable, RowIndex, TableSource};
///
/// let table = MemoryTable::sweep();
/// let gain = table.columns().find("gain").unwrap();
/// // rows 100 to 109
/// let page = table.rows(&[gain], RowIndex::new(100)..RowIndex::new(110)).unwrap();
/// assert_eq!(page.len(), 10);
/// // the whole column in 50 buckets, each peak kept
/// let buckets = NonZeroU32::new(50).unwrap();
/// let short = table.reduced(&[gain], table.all_rows(), buckets).unwrap();
/// assert!(short.len() <= 50 * 5);
/// # }
/// ```
pub trait TableSource: Send + Sync {
    /// Its columns, the same for as long as it is open.
    fn columns(&self) -> &Columns;

    /// What holds for the whole table.
    fn conditions(&self) -> &Conditions;

    /// How many rows there are now. A growing table has more at the next call, never fewer.
    fn row_count(&self) -> RowCount;

    /// The cells of `columns`, in the order given, in the rows `rows`.
    ///
    /// Rows past the end are left out, as they are not there; a range of none is an empty page. An error for a column
    /// the table does not have, for more than [CELLS_MAX](crate::CELLS_MAX) cells, and for what can't be read.
    fn rows(&self, columns: &[ColumnIndex], rows: Range<RowIndex>) -> Result<Page, DatasetError>;

    /// Whether more rows may come.
    fn state(&self) -> TableState {
        TableState::Finished
    }

    /// Every row there is now: what the reads below take for the whole table.
    fn all_rows(&self) -> Range<RowIndex> {
        RowIndex::new(0)..RowIndex::new(self.row_count().get())
    }

    /// Every `step`th row of `rows`, from its first: rows 0, 10, 20 for a step of 10. As [Self::rows] else.
    ///
    /// A peak between two of them is not seen; [Self::reduced] keeps it.
    fn every_nth(&self, columns: &[ColumnIndex], rows: Range<RowIndex>, step: NonZeroU64) -> Result<Page, DatasetError> {
        let first = rows.start.get();
        gather(self, columns, rows, |page| {
            let nth = |row: &RowIndex| (row.get() - first).is_multiple_of(step.get());
            page.rows().iter().enumerate().filter(|(_, row)| nth(row)).map(|(at, _)| at).collect()
        })
    }

    /// The rows `rows`, wherever they are in the table: what a box in a plot picked. Those past the end are left out. As
    /// [Self::rows] else. Only the parts of the table that hold one of them are read.
    fn picked(&self, columns: &[ColumnIndex], rows: &RowSet) -> Result<Page, DatasetError> {
        check_cells(rows.count().get(), columns.len())?;
        let mut gathered = Gathered::new(self, columns)?;
        let mut from = 0;
        while let Some(part) = rows.within(from, SCAN_ROWS) {
            from = part.end.get();
            gathered.scan(self, columns, part, |page| {
                let places = page.rows().iter().enumerate().filter(|(_, row)| rows.contains(**row));
                places.map(|(at, _)| at).collect()
            })?;
        }
        gathered.page()
    }

    /// The rows of `rows` that show what a long column does: they are cut into `buckets` stretches of the same number
    /// of rows, and each gives its rows of the least and the greatest number of each column, its first and last row,
    /// and the first row where a number is missing.
    ///
    /// So a line through the rows given keeps each peak and each gap, whichever column is across; and each is a row
    /// of the table, to point at. Rows short enough come whole. A column of another kind has its cells in the same
    /// rows and picks none.
    fn reduced(&self, columns: &[ColumnIndex], rows: Range<RowIndex>, buckets: NonZeroU32) -> Result<Page, DatasetError> {
        let all = held(&rows, self.row_count());
        let rows_each = (all.end - all.start).div_ceil(u64::from(buckets.get())).max(1);
        let mut picker = Picker::new(columns.len());
        gather(self, columns, RowIndex::new(all.start)..RowIndex::new(all.end), |page| {
            picker.pick(page, all.start, rows_each)
        })
    }

    /// What the whole of `column` holds now. A column of another kind than numbers has its rows and its missing cells
    /// counted.
    fn facts(&self, column: ColumnIndex) -> Result<ColumnFacts, DatasetError> {
        self.columns().get(column)?;
        let mut facts = ColumnFacts::default();
        scan(self, &[column], self.all_rows(), |page| {
            page.columns().iter().for_each(|(_, values)| facts.add(values));
            ControlFlow::Continue(())
        })?;
        Ok(facts)
    }
}

/// Reads `rows` of `source` a part at a time and shows each to `each`.
///
/// A part has [SCAN_ROWS] rows, or fewer where their texts are long: how to look at a whole table of any length. `each` breaks to
/// stop, once it knows enough or was cancelled. Refused where the texts of one row of `columns` are longer than one read
/// gives: read fewer columns.
///
/// ```
/// # #[cfg(feature = "fakes")] {
/// use std::ops::ControlFlow;
/// use eventfull_dataset::{MemoryTable, TableSource, scan};
///
/// let table = MemoryTable::sweep();
/// let gain = table.columns().find("gain").unwrap();
/// let mut above = 0;
/// scan(&table, &[gain], table.all_rows(), |page| {
///     above += page.numbers(gain).unwrap().iter().filter(|v| **v > 3.0).count();
///     ControlFlow::Continue(())
/// })
/// .unwrap();
/// assert!(above > 0);
/// # }
/// ```
pub fn scan<S: TableSource + ?Sized>(
    source: &S,
    columns: &[ColumnIndex],
    rows: Range<RowIndex>,
    mut each: impl FnMut(&Page) -> ControlFlow<()>,
) -> Result<(), DatasetError> {
    let all = held(&rows, source.row_count());
    let (mut from, mut step) = (all.start, SCAN_ROWS.get());
    while from < all.end {
        let to = from.saturating_add(step).min(all.end);
        let page = match source.rows(columns, RowIndex::new(from)..RowIndex::new(to)) {
            // long texts: fewer rows from here on, one at least
            Err(DatasetError::TooLong { .. }) if to - from > 1 => {
                step = (to - from) / 2;
                continue;
            }
            page => page?,
        };
        if each(&page).is_break() {
            return Ok(());
        }
        from = to;
    }
    Ok(())
}

/// The rows that `pick` chose of `rows`, by their place in the part it is shown.
fn gather<S: TableSource + ?Sized>(
    source: &S,
    columns: &[ColumnIndex],
    rows: Range<RowIndex>,
    pick: impl FnMut(&Page) -> Vec<usize>,
) -> Result<Page, DatasetError> {
    let mut gathered = Gathered::new(source, columns)?;
    gathered.scan(source, columns, rows, pick)?;
    gathered.page()
}

/// Rows chosen from one part of a table after the other, no more than one read gives.
struct Gathered {
    rows: Vec<RowIndex>,
    cells: Vec<(ColumnIndex, Values)>,
    /// The bytes of the texts among them
    bytes: u64,
}

impl Gathered {
    /// Takes the rows that `pick` chose of `rows`, by their place in the part it is shown.
    fn scan<S: TableSource + ?Sized>(
        &mut self,
        source: &S,
        columns: &[ColumnIndex],
        rows: Range<RowIndex>,
        mut pick: impl FnMut(&Page) -> Vec<usize>,
    ) -> Result<(), DatasetError> {
        let mut fits = Ok(());
        scan(source, columns, rows, |page| {
            fits = self.add(page, &pick(page));
            if fits.is_ok() {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })?;
        fits
    }

    fn new<S: TableSource + ?Sized>(source: &S, columns: &[ColumnIndex]) -> Result<Self, DatasetError> {
        let kinds = columns.iter().map(|at| Ok((*at, Values::of(&source.columns().get(*at)?.kind))));
        Ok(Self {
            rows: Vec::new(),
            cells: kinds.collect::<Result<_, DatasetError>>()?,
            bytes: 0,
        })
    }

    /// Takes the rows of `page` at `places`, rising.
    fn add(&mut self, page: &Page, places: &[usize]) -> Result<(), DatasetError> {
        self.rows.extend(places.iter().filter_map(|at| page.row(*at)));
        check_cells(self.rows.len() as u64, self.cells.len())?;
        for (_, values) in page.columns() {
            if let Values::Texts(texts) = values {
                let taken = places.iter().filter_map(|at| texts.get(*at)?.as_ref());
                self.bytes = taken.fold(self.bytes, |bytes, text| bytes.saturating_add(text.len() as u64));
            }
        }
        if self.bytes > READ_BYTES_MAX.get() {
            return Err(DatasetError::TooLong { max: READ_BYTES_MAX });
        }
        for ((_, cells), (_, more)) in self.cells.iter_mut().zip(page.columns()) {
            if !cells.extend_from(more, places.iter().copied()) {
                return Err(DatasetError::Damaged("a read gave cells of another kind than its column".into()));
            }
        }
        Ok(())
    }

    fn page(self) -> Result<Page, DatasetError> {
        Page::new(self.rows, self.cells)
    }
}

/// Picks the rows of [TableSource::reduced], a part at a time. A bucket that a part ends in is picked from both sides:
/// a few rows more, none lost.
struct Picker {
    /// The least and the greatest number of each column in the bucket, with their places in the part
    extremes: Vec<Extremes<usize>>,
}

/// What a column of numbers shows in a stretch of rows, each found at a `P`: a place in a page, or a row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Extremes<P> {
    /// The least finite number, and the first place it is at
    pub least: Option<(f64, P)>,
    /// The greatest finite number, and the first place it is at
    pub most: Option<(f64, P)>,
    /// The first place where a number is missing
    pub missing: Option<P>,
}

impl Picker {
    fn new(columns: usize) -> Self {
        Self { extremes: vec![Extremes::default(); columns] }
    }

    /// The places of the rows to keep of `page`, rising, for buckets of `rows_each` rows from the row `first`.
    fn pick(&mut self, page: &Page, first: u64, rows_each: u64) -> Vec<usize> {
        let mut places = Vec::new();
        let mut from = 0;
        for bucket in page.rows().chunk_by(|a, b| (a.get() - first) / rows_each == (b.get() - first) / rows_each) {
            let to = from + bucket.len();
            self.extremes.fill(Extremes::default());
            for (seen, (_, values)) in self.extremes.iter_mut().zip(page.columns()) {
                if let Some(numbers) = values.numbers() {
                    numbers.iter().enumerate().take(to).skip(from).for_each(|(at, v)| seen.see(at, *v));
                }
            }
            let start = places.len();
            places.extend([from, to - 1]);
            for seen in &self.extremes {
                places.extend(seen.places());
            }
            if let Some(new) = places.get_mut(start..) {
                new.sort_unstable();
            }
            from = to;
        }
        places.dedup();
        places
    }
}

impl<P: Copy> Extremes<P> {
    /// Takes in the number `v` at `at`, after every place before it.
    pub(crate) fn see(&mut self, at: P, v: f64) {
        if v.is_nan() {
            self.missing.get_or_insert(at);
        } else if v.is_finite() {
            if self.least.is_none_or(|(least, _)| v < least) {
                self.least = Some((v, at));
            }
            if self.most.is_none_or(|(most, _)| v > most) {
                self.most = Some((v, at));
            }
        }
    }

    /// Where they are, in no order.
    pub(crate) fn places(&self) -> impl Iterator<Item = P> + use<P> {
        [self.least.map(|(_, at)| at), self.most.map(|(_, at)| at), self.missing].into_iter().flatten()
    }
}
