//! A table kept in a project.
//!
//! Its ticks count rows, which a writer gives in order, so no cell comes late: a column is read from its run alone.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroU64};
use std::ops::{ControlFlow, Range};
use std::sync::{Arc, Mutex, PoisonError};

use eventfull_core::{ClockRef, PathContentOwned, TrackId};
use eventfull_store::{ChunkCache, EventReads, HeldRun, NumberBufs, RunReader, Store, TrackSnapshot};
use ww_tape::TrackKindOwned;

use super::numbers::{NumberColumn, Numbers, Search, element_of};
use super::{check_clock, check_note, events, track_of};
use crate::page::{check_cells, held};
use crate::source::Extremes;
use crate::stored::{DatasetOwned, StoredKindOwned, StoredTableOwned};
use crate::write::ROWS_WITHOUT_CELL_MAX;
use crate::{
    COLUMNS_MAX, ColumnIndex, ColumnKind, Columns, Conditions, DatasetError, Page, READ_BYTES_MAX, RowCount, RowIndex, RowSet, SCAN_ROWS,
    TableSource, TableState, Values, scan,
};

/// A table kept in a project, open to read.
///
/// It reads its run without the [Store] it was opened from, so a table being written stands still until
/// [Self::refresh]: [TableSource::row_count] and [TableSource::state] say what the open or the last refresh found.
/// Rows are only ever added, and a page read before stays right.
///
/// The rows of a table being written are those that every column of numbers has. A table without one has then the rows
/// that every column has a cell at or after; missing cells at the end of a column show once the table is whole.
pub struct StoredRows {
    description: StoredTableOwned,
    /// Where the description was found, to see it say that the table is whole; none for a value of a path
    path: Option<String>,
    columns: Columns,
    conditions: Conditions,
    cache: Arc<ChunkCache>,
    /// What reads take: the lock is held to take it or to put another in its place, never while something is read
    now: Mutex<Arc<Now>>,
    /// The look before that one: once no read has it, a refresh reads on from it, not the run from its start
    spare: Mutex<Option<Arc<Now>>>,
}

/// The table as one look found it, which stays as it is while it is read.
struct Now {
    rows: u64,
    state: TableState,
    run: HeldRun,
    /// The events tracks of a run being written, with the items no chunk holds yet
    live: BTreeMap<TrackId, TrackSnapshot>,
    /// The samples of each track of numbers
    numbers: BTreeMap<TrackId, Numbers>,
}

impl std::fmt::Debug for StoredRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let now = self.now();
        f.debug_struct("StoredRows")
            .field("description", &self.description)
            .field("rows", &now.rows)
            .field("state", &now.state)
            .finish_non_exhaustive()
    }
}

impl StoredRows {
    /// The table that `description` describes.
    pub(super) fn open(store: &Store, description: StoredTableOwned) -> Result<Self, DatasetError> {
        let has = description.columns.len();
        if has > COLUMNS_MAX {
            return Err(DatasetError::TooWide { has, max: COLUMNS_MAX });
        }
        check_note(&description.note)?;
        let conditions = description.conditions()?;
        let run = store.read_run(description.run)?;
        check_tracks(&run, &description)?;
        let names = store.clock_names();
        let element = |track| element_of(track_of(&run, track, "a column")?.0, "a column");
        let clock = |on: ClockRef| {
            let unknown = || DatasetError::Damaged("the clock of a column of times is defined by no run".to_owned());
            let (rate, _) = names.said(on).ok_or_else(unknown)?;
            if rate.is_none() {
                return Err(DatasetError::Damaged("the clock of a column of times counts places".to_owned()));
            }
            names.resolve(on).ok_or_else(unknown)
        };
        let columns = description.columns(element, clock)?;
        let mut now = Now::unread(run);
        now.look(store, &description, description.rows)?;
        Ok(Self {
            description,
            path: None,
            columns,
            conditions,
            cache: Arc::clone(store.cache()),
            now: Mutex::new(Arc::new(now)),
            spare: Mutex::new(None),
        })
    }

    /// The description is the one at `path`: a refresh looks there whether the table is whole.
    pub(super) fn follow_path(&mut self, path: &str) {
        self.path = Some(path.to_owned());
    }

    /// What the project says of it, as it was when this was opened: a table opened while it was written keeps no
    /// number of rows here, though [TableSource::state] says that it is whole now.
    pub fn description(&self) -> &StoredTableOwned {
        &self.description
    }

    /// Whether whoever wrote it went away before it was whole.
    pub fn ended_early(&self) -> bool {
        self.state() == TableState::EndedEarly
    }

    /// Takes in the rows written since the open or the last refresh, and whether more may come. `store` is the one it
    /// was opened from. It reads what was added, not the table again; one that is whole is not looked at. The first
    /// refresh, and one while a long read of the look before goes on, takes in the run's index anew.
    ///
    /// No read waits for it, and it waits for none: a read under way goes on with the rows there were. Refreshes of
    /// several threads go one after the other. An error leaves the rows seen before.
    pub fn refresh(&self, store: &Store) -> Result<TableState, DatasetError> {
        // a refresh that panicked took the spare out and left nothing half done
        let mut spare = self.spare.lock().unwrap_or_else(PoisonError::into_inner);
        let before = self.now();
        if before.state == TableState::Finished {
            return Ok(before.state);
        }
        // before the run is read on: the rows it says are written by then
        let stated = self.stated(store);
        let mut next = match spare.take().and_then(Arc::into_inner) {
            Some(mut now) => {
                if let Some(e) = store.refresh_held(&mut now.run).failed {
                    return Err(e.into());
                }
                now
            }
            None => Now::unread(store.read_run(self.description.run)?),
        };
        next.look(store, &self.description, stated)?;
        next.rows = next.rows.max(before.rows);
        let state = next.state;
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(next);
        // one that is whole is not looked at again
        *spare = (state != TableState::Finished).then_some(before);
        Ok(state)
    }

    /// How many cells of `column`, a column of choices, name none of its list: each reads as a missing cell. It reads
    /// the whole column.
    pub fn unknown_choices(&self, column: ColumnIndex) -> Result<RowCount, DatasetError> {
        let described = self.columns.get(column)?;
        let ColumnKind::Choice(choices) = &described.kind else {
            return Err(DatasetError::Kind {
                column: described.name.clone(),
                holds: described.kind.holds(),
                asked: "choices",
            });
        };
        let now = self.now();
        let rows = now.rows;
        let reads = now.events(self.track(column)?, &self.cache)?;
        let mut unknown = 0;
        for from in (0..rows).step_by(SCAN_ROWS.get() as usize) {
            let part = from..from.saturating_add(SCAN_ROWS.get()).min(rows);
            unknown += events::unknown_choices(&reads, &described.name, choices.len(), part)?;
        }
        Ok(RowCount::new(unknown))
    }

    /// The last look, to read without a lock.
    fn now(&self) -> Arc<Now> {
        Arc::clone(&self.now.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The rows that the description at its path says now, while that is still this table's.
    fn stated(&self, store: &Store) -> Option<u64> {
        let value = store.path_value(self.path.as_ref()?)?;
        let PathContentOwned::Typed(item) = &value.content else {
            return None;
        };
        match DatasetOwned::from_item(item) {
            Ok(DatasetOwned::Table(t)) if t.run == self.description.run && tracks(&t).eq(tracks(&self.description)) => t.rows,
            _ => None,
        }
    }

    /// The track of `column`.
    fn track(&self, column: ColumnIndex) -> Result<TrackId, DatasetError> {
        let stored = self.description.columns.get(column.get() as usize);
        stored.map(|c| c.track).ok_or(DatasetError::NoColumnAt(column))
    }

    /// The rows to keep of each bucket of `rows_each` of `rows`, through the summaries of the columns of numbers
    /// `columns`.
    fn kept_by_summaries(&self, columns: &[ColumnIndex], rows: Range<u64>, rows_each: u64) -> Result<RowSet, DatasetError> {
        let now = self.now();
        let searches = columns.iter().map(|at| {
            let name = &self.columns.get(*at)?.name;
            let track = self.track(*at)?;
            let (def, _) = track_of(&now.run, track, name)?;
            Search::new(now.numbers_of(track, name)?, def)
        });
        let mut searches = searches.collect::<Result<Vec<_>, DatasetError>>()?;
        let mut kept = RowSet::new();
        let mut from = rows.start;
        while from < rows.end {
            let to = from.saturating_add(rows_each).min(rows.end);
            let mut bucket = Bucket::new(from, searches.len());
            bucket.last = to - 1;
            for (seen, search) in bucket.seen.iter_mut().zip(&mut searches) {
                *seen = search.extremes(from..to)?;
            }
            bucket.keep(&mut kept);
            from = to;
        }
        Ok(kept)
    }

    /// The rows to keep of each bucket of `rows_each` of `rows`, each number of `columns` looked at.
    fn kept_by_scan(&self, columns: &[ColumnIndex], rows: Range<u64>, rows_each: u64) -> Result<RowSet, DatasetError> {
        let mut kept = RowSet::new();
        let mut bucket = Bucket::new(rows.start, columns.len());
        scan(self, columns, RowIndex::new(rows.start)..RowIndex::new(rows.end), |page| {
            for (at, row) in page.rows().iter().enumerate() {
                let row = row.get();
                if row - bucket.first >= rows_each {
                    bucket.keep(&mut kept);
                    bucket.restart(row);
                }
                bucket.last = row;
                for (seen, (_, values)) in bucket.seen.iter_mut().zip(page.columns()) {
                    if let Some(v) = values.numbers().and_then(|v| v.get(at)) {
                        seen.see(row, *v);
                    }
                }
            }
            ControlFlow::Continue(())
        })?;
        bucket.keep(&mut kept);
        Ok(kept)
    }
}

impl TableSource for StoredRows {
    fn columns(&self) -> &Columns {
        &self.columns
    }

    fn conditions(&self) -> &Conditions {
        &self.conditions
    }

    fn row_count(&self) -> RowCount {
        RowCount::new(self.now().rows)
    }

    fn state(&self) -> TableState {
        self.now().state
    }

    fn rows(&self, columns: &[ColumnIndex], rows: Range<RowIndex>) -> Result<Page, DatasetError> {
        let now = self.now();
        let rows = held(&rows, RowCount::new(now.rows));
        let count = rows.end - rows.start;
        // the numbers of the rows cost memory too
        check_cells(count, columns.len().max(1))?;
        let mut bufs = NumberBufs::default();
        let room = Cell::new(READ_BYTES_MAX.get());
        let cells = columns.iter().map(|at| {
            let column = self.columns.get(*at)?;
            let track = self.track(*at)?;
            if count == 0 {
                return Ok((*at, Values::of(&column.kind)));
            }
            let values = if column.is_number() {
                let mut numbers = Vec::with_capacity(count as usize);
                now.numbers_of(track, &column.name)?.read(rows.clone(), &mut bufs, &mut numbers)?;
                Values::Numbers(numbers)
            } else {
                events::values(&now.events(track, &self.cache)?, (&column.name, &column.kind), rows.clone(), &room)?
            };
            Ok((*at, values))
        });
        let cells = cells.collect::<Result<Vec<_>, DatasetError>>()?;
        Page::new(rows.map(RowIndex::new).collect(), cells)
    }

    fn every_nth(&self, columns: &[ColumnIndex], rows: Range<RowIndex>, step: NonZeroU64) -> Result<Page, DatasetError> {
        let rows = held(&rows, self.row_count());
        let count = (rows.end - rows.start).div_ceil(step.get());
        check_cells(count, columns.len().max(1))?;
        // picked reads only the parts that hold one of them
        let nth = (0..count).map(|i| RowIndex::new(rows.start + i * step.get()));
        self.picked(columns, &nth.collect())
    }

    fn reduced(&self, columns: &[ColumnIndex], rows: Range<RowIndex>, buckets: NonZeroU32) -> Result<Page, DatasetError> {
        let rows = held(&rows, self.row_count());
        let count = rows.end - rows.start;
        let rows_each = count.div_ceil(u64::from(buckets.get())).max(1);
        if rows_each == 1 {
            return self.rows(columns, RowIndex::new(rows.start)..RowIndex::new(rows.end));
        }
        // each bucket keeps its first and its last row at least
        check_cells(2 * (count / rows_each), columns.len().max(1))?;
        let is_number = |at: &ColumnIndex| self.columns.get(*at).is_ok_and(crate::Column::is_number);
        let numbers = columns.iter().copied().filter(is_number).collect::<Vec<_>>();
        let kept = if rows_each <= SCAN_ROWS.get() {
            self.kept_by_scan(&numbers, rows, rows_each)?
        } else {
            self.kept_by_summaries(&numbers, rows, rows_each)?
        };
        self.picked(columns, &kept)
    }
}

/// What a reduced read keeps of one stretch of rows.
struct Bucket {
    first: u64,
    last: u64,
    /// The extremes of each column of numbers
    seen: Vec<Extremes<u64>>,
}

impl Bucket {
    fn new(first: u64, columns: usize) -> Self {
        Self { first, last: first, seen: vec![Extremes::default(); columns] }
    }

    fn restart(&mut self, first: u64) {
        (self.first, self.last) = (first, first);
        self.seen.fill(Extremes::default());
    }

    fn keep(&self, kept: &mut RowSet) {
        let extremes = self.seen.iter().flat_map(Extremes::places);
        kept.extend([self.first, self.last].into_iter().chain(extremes).map(RowIndex::new));
    }
}

impl Now {
    /// `run` before the first look at it.
    fn unread(run: HeldRun) -> Self {
        Self {
            rows: 0,
            state: TableState::Growing,
            run,
            live: BTreeMap::new(),
            numbers: BTreeMap::new(),
        }
    }

    /// Finds how many rows the table has and whether more may come, its run read by the caller just before. `stated` is
    /// what its description says of its rows.
    fn look(&mut self, store: &Store, table: &StoredTableOwned, stated: Option<u64>) -> Result<(), DatasetError> {
        self.measure(table)?;
        // after the numbers: whoever writes a row gives its numbers last, so the rows counted have their other cells here
        let writing = store.snapshot()?.runs.remove(&table.run);
        let growing = writing.is_some();
        self.live = writing.map(|run| run.tracks).unwrap_or_default();
        if !growing {
            // it may have closed since it was read: its last items are in the files now
            if let Some(e) = store.refresh_held(&mut self.run).failed {
                return Err(e.into());
            }
            self.measure(table)?;
        }
        let numbers = self.numbers.values().map(Numbers::rows).min();
        let (least, most) = match numbers {
            Some(rows) => (rows, rows),
            None => self.last_cells(table, store.cache())?,
        };
        let Some(rows) = stated else {
            (self.rows, self.state) = if growing {
                (least, TableState::Growing)
            } else {
                (most, TableState::EndedEarly)
            };
            return Ok(());
        };
        let backed = if numbers.is_some() {
            most
        } else {
            // no byte of the file stands for the rows after the last cell
            most.saturating_add(ROWS_WITHOUT_CELL_MAX.get())
        };
        if rows > backed {
            return Err(DatasetError::Damaged(format!("it says that it has {rows} rows, but its columns hold {most}")));
        }
        (self.rows, self.state) = (rows, TableState::Finished);
        Ok(())
    }

    /// Takes in where the samples of each track of numbers are.
    fn measure(&mut self, table: &StoredTableOwned) -> Result<(), DatasetError> {
        for column in table.columns.iter().filter(|c| c.kind == StoredKindOwned::Number) {
            let numbers = Numbers::of(&self.run, column.track, &column.name)?;
            self.numbers.insert(column.track, numbers);
        }
        Ok(())
    }

    /// The rows up to the last cell of a column of items: of the column that ends first, and of the one that ends last.
    /// Refused: more rows than so few cells stand for.
    fn last_cells(&self, table: &StoredTableOwned, cache: &Arc<ChunkCache>) -> Result<(u64, u64), DatasetError> {
        let mut ends = Vec::with_capacity(table.columns.len());
        let mut cells = 0u64;
        for column in &table.columns {
            let reads = self.events(column.track, cache)?;
            cells = cells.saturating_add(reads.len());
            let last = reads.extent().map(|(_, last)| last);
            ends.push(last.and_then(|last| u64::try_from(last).ok()).map_or(0, |last| last + 1));
        }
        let most = ends.iter().copied().max().unwrap_or(0);
        // a writer takes that many empty rows after the last cell, and as many again before the first of the next block
        if most > cells.saturating_mul(2 * ROWS_WITHOUT_CELL_MAX.get() + 1) {
            return Err(DatasetError::Damaged(format!("it has {cells} cells, the last in row {most}")));
        }
        Ok((ends.iter().copied().min().unwrap_or(0), ends.iter().copied().max().unwrap_or(0)))
    }

    /// The items of the events track `track`, those that no chunk holds yet among them.
    fn events(&self, track: TrackId, cache: &Arc<ChunkCache>) -> Result<EventReads<'_>, DatasetError> {
        Ok(match self.live.get(&track) {
            Some(live) => live.reads(Arc::clone(cache))?,
            None => self.run.chain_of(track).event_reads(track)?,
        })
    }

    /// The column `name` of numbers on `track`.
    fn numbers_of<'r>(&'r self, track: TrackId, name: &'r str) -> Result<NumberColumn<'r>, DatasetError> {
        let numbers = self
            .numbers
            .get(&track)
            .ok_or_else(|| DatasetError::Damaged(format!("column {name:?}: its track holds no numbers")))?;
        Ok(NumberColumn { chain: self.run.chain_of(track), track, name, numbers })
    }
}

/// The track of each column, in their order.
fn tracks(table: &StoredTableOwned) -> impl Iterator<Item = TrackId> + '_ {
    table.columns.iter().map(|c| c.track)
}

/// Refuses a table whose columns are not on tracks of `run` of their kind, all on one clock that counts places.
fn check_tracks(run: &RunReader, table: &StoredTableOwned) -> Result<(), DatasetError> {
    let mut clock = None;
    for column in &table.columns {
        let (def, on) = track_of(run, column.track, &column.name)?;
        check_clock(&mut clock, on)?;
        if column.kind == StoredKindOwned::Number {
            element_of(def, &column.name)?;
        } else if !matches!(def.kind, TrackKindOwned::Events(_)) {
            return Err(DatasetError::Damaged(format!("column {:?}: its track holds numbers, not items", column.name)));
        }
    }
    Ok(())
}
