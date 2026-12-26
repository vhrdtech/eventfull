//! A table written row by row.

use core::fmt;
use std::ops::Range;
use std::time::Duration;

use eventfull_core::{Actor, ClockKey, ClockRef, EntryRef, PathValueOwned, RunId, RunRecordOwned};
use eventfull_store::{ClockNames, Store, StoreError, WallClock};
use eventfull_time::{Clock, Tick};
use ww_tape::ClockNum;

use super::columns::{Tracks, check_cells, definitions, longest_gap, rows_with_cells};
use super::place::{OpenRun, Place, ROWS_CLOCK, check_note, put_all, value_of};
use super::{ROWS_WITHOUT_CELL_MAX, WriteError};
use crate::stored::{DatasetOwned, StoredKindOwned, StoredTableOwned};
use crate::{CellCount, Column, ColumnKind, Columns, Conditions, DatasetError, HeldTable, RowCount, Values};

/// The longest rows wait in memory while more come: the next [TableWriter::append] after it hands them to the file.
const SEAL_AFTER: Duration = Duration::from_secs(1);

/// The run id of a description that is measured before its run is begun.
const NO_RUN: RunId = RunId { record: [0; 16], nonce: 0 };

/// A table to write.
#[derive(Debug, Clone, PartialEq)]
pub struct NewTable {
    /// Where it is put: `data/bench/efficiency`.
    pub path: String,
    /// Take the place of what is at the path, which stays as an older version; without it a path in use is refused.
    pub replace: bool,
    /// Its columns.
    pub columns: Columns,
    /// What holds for all of it.
    pub conditions: Conditions,
    /// A remark, at most [NOTE_BYTES_MAX](crate::stored::NOTE_BYTES_MAX) bytes.
    pub note: String,
    /// Who writes it: the entries at the path are theirs, and so is the undo.
    pub by: Actor,
    /// What produced it, and from what.
    pub record: RunRecordOwned,
}

/// A table being written: its rows go to the end, one at a time or a block at a time.
///
/// The table is at its path from [Self::create] on, without a number of rows; [Self::finish] says it is whole. A writer that
/// is dropped before, or killed, leaves the rows it wrote and no number: the table ended early.
///
/// ```no_run
/// # fn example(store: &eventfull_store::Store, new: eventfull_dataset::NewTable) -> Result<(), eventfull_dataset::DatasetError> {
/// use eventfull_dataset::{TableWriter, Values};
///
/// // the columns of `new`: a load current and a loss, both numbers
/// let mut table = TableWriter::create(store, new)?;
/// table.append(vec![Values::Numbers(vec![0.5]), Values::Numbers(vec![0.21])])?;
/// table.append(vec![Values::Numbers(vec![1.0]), Values::Numbers(vec![f64::NAN])])?;
/// table.finish()?;
/// # Ok(())
/// # }
/// ```
///
/// # What a kill leaves
///
/// The first rows, each whole: none is there without a cell that it had. A table without a column of numbers is told by its
/// cells alone: rows after the last one do not show until it is finished.
///
/// Rows wait in memory for a chunk to fill. An append more than a second after the last hand-over hands all of them to the
/// file, so a slow table loses at most the rows since. [Self::flush] hands them over now and returns once the disk holds
/// them.
///
/// # Undo
///
/// Creating a table and finishing it are two entries at the path: the first undo brings back the table without its number
/// of rows, the second what was at the path before. No undo removes the run.
pub struct TableWriter {
    // dropped before the run, which then closes with nothing left open
    tracks: Tracks,
    run: OpenRun,
    place: Place,
    columns: Columns,
    /// The description at the path, without rows
    stored: StoredTableOwned,
    /// The runs the path keeps: its own, and those of the clocks of times
    runs: Vec<RunId>,
    clock: Clock,
    rows: u64,
    /// The rows up to the last cell that is there
    with_cells: u64,
    wall: WallClock,
    /// When the rows were last handed to the file
    sealed: Tick,
    /// The error that left the columns unlike each other
    failed: Option<DatasetError>,
}

impl fmt::Debug for TableWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TableWriter")
            .field("run", &self.run())
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

impl TableWriter {
    /// Begin the table `new`: a run for its cells, and its description at the path, so it is listed from now on.
    ///
    /// Refused: a path that is not under `data/`, that another writer writes now ([WriteError::Writing]) or that has
    /// something at it which `new` does not replace ([WriteError::Taken]); a note or
    /// columns longer than a project keeps; a column of times on a clock no run of the project defines, or one that counts
    /// places. A refusal leaves the path as it was.
    pub fn create(store: &Store, new: NewTable) -> Result<Self, DatasetError> {
        let table = Self::begin(store, new)?;
        table
            .place
            .put(&table.run, value_of(&DatasetOwned::Table(table.stored.clone()), table.runs.clone())?)?;
        Ok(table)
    }

    /// The table `new` with its run, and nothing at its path.
    fn begin(store: &Store, new: NewTable) -> Result<Self, DatasetError> {
        let NewTable { path, replace, columns, conditions, note, by, record } = new;
        let place = Place::new(store, (path, replace), &note, by)?;
        let clocks = clocks_of_times(&store.clock_names(), &columns)?;
        let mut defs = definitions(&columns);
        let tracks: Vec<_> = defs.iter().map(eventfull_store::describe::track_def_id).collect();
        let mut stored = StoredTableOwned::new(NO_RUN, &columns, &tracks, &conditions)?;
        stored.note = note;
        for (column, clock) in stored.columns.iter_mut().zip(&clocks) {
            if let Some(clock) = clock {
                column.kind = StoredKindOwned::Time(*clock);
            }
        }
        // refused now rather than at the finish: with the rows it is longest
        value_of(&with_rows(&stored, u64::MAX), Vec::new())?;

        let mut run = place.begin(store, &record)?;
        stored.run = run.writer.id();
        let mut runs = vec![stored.run];
        for named in clocks.iter().flatten().filter_map(|c| c.run) {
            if !runs.contains(&named) {
                runs.push(named);
            }
        }
        let clock = Clock::places(ROWS_CLOCK, "rows".to_owned());
        let number = ClockNum::new(run.writer.add_clock(&clock)?);
        for def in &mut defs {
            def.clock = number;
        }
        let options = store.run_options();
        let tracks = Tracks::add(&mut run.writer, &columns, &defs, options.chunk_bytes)?;
        let wall = options.wall;
        let sealed = wall.now();
        Ok(Self {
            tracks,
            run,
            place,
            columns,
            stored,
            runs,
            clock,
            rows: 0,
            with_cells: 0,
            wall,
            sealed,
            failed: None,
        })
    }

    /// The run with its cells.
    pub fn run(&self) -> RunId {
        self.stored.run
    }

    /// The rows it has now.
    pub fn rows(&self) -> RowCount {
        RowCount::new(self.rows)
    }

    /// Add rows at the end: a list of cells per column in the columns' order, all of one length. The rows it has now.
    ///
    /// All rows or none. Refused, and nothing written: lists that differ in number or length, cells of another kind than
    /// their column, a choice that is not in the column's list, a number the column's type does not hold
    /// ([WriteError::Cell]), a text longer than [TEXT_BYTES_MAX](crate::TEXT_BYTES_MAX), 2^20 rows without a cell at the end
    /// of a table that has no numbers ([WriteError::NoCells]). After an error of the store no row
    /// is taken any more: every later call returns that error.
    pub fn append(&mut self, cells: Vec<Values>) -> Result<RowCount, DatasetError> {
        self.check_whole()?;
        // the checks of a table held in memory are those of its cells
        let block = HeldTable::new(self.columns.clone(), Conditions::default(), cells)?;
        let all: Vec<&Values> = self.columns.places().into_iter().map(|at| block.cells(at)).collect::<Result<_, _>>()?;
        let added = all.first().map_or(0, |values| values.len());
        let ticks = self.ticks_of(added as u64)?;
        for (column, values) in self.columns.iter().zip(&all) {
            check_cells(column, values, self.rows)?;
        }
        let with_cells = self.with_cells(&all, added)?;
        let pushed = self.tracks.push(&all, added, ticks.start);
        self.keep(pushed)?;
        self.rows += added as u64;
        self.with_cells = with_cells;
        if self.rows > 0 {
            // every column is written up to its last row, an item missing there too
            self.run.writer.cover_to(&self.clock, Tick(ticks.end - 1));
        }
        let waited = self.wall.now().0.saturating_sub(self.sealed.0);
        if u128::try_from(waited).is_ok_and(|waited| waited >= SEAL_AFTER.as_nanos()) {
            self.seal()?;
        }
        Ok(self.rows())
    }

    /// The ticks of `added` more rows. Refused past the last tick of a clock.
    fn ticks_of(&self, added: u64) -> Result<Range<i64>, DatasetError> {
        let end = self.rows.checked_add(added).and_then(|end| i64::try_from(end).ok());
        if let (Ok(first), Some(end)) = (i64::try_from(self.rows), end) {
            return Ok(first..end);
        }
        let (asked, max) = (CellCount::new(added), CellCount::new((i64::MAX as u64).saturating_sub(self.rows)));
        Err(DatasetError::TooMany { asked, max })
    }

    /// The rows up to the last cell once the `added` rows of `cells` are. Refused: too many one after the other without a
    /// cell, in a table without numbers.
    fn with_cells(&self, cells: &[&Values], added: usize) -> Result<u64, WriteError> {
        let in_block = cells.iter().map(|values| rows_with_cells(values)).max().unwrap_or(0) as u64;
        let with_cells = if in_block > 0 { self.rows + in_block } else { self.with_cells };
        if self.columns.iter().any(Column::is_number) {
            return Ok(with_cells);
        }
        let max = ROWS_WITHOUT_CELL_MAX.get();
        let after = self.rows + added as u64 - with_cells;
        // a shorter block is told by the rows after its last cell
        let within = if added as u64 > max { longest_gap(cells, added) } else { 0 };
        let rows = RowCount::new(after.max(within));
        if rows > ROWS_WITHOUT_CELL_MAX {
            return Err(WriteError::NoCells { rows, max: ROWS_WITHOUT_CELL_MAX });
        }
        Ok(with_cells)
    }

    /// Hand every row to the project file.
    fn seal(&mut self) -> Result<(), DatasetError> {
        let sealed = self.tracks.seal();
        self.sealed = self.wall.now();
        self.keep(sealed)
    }

    /// Hand every row to the project file and wait until the disk holds it: these rows outlast a kill and a power failure.
    /// Every flush ends a chunk of each column, so one per row costs far more than the row.
    pub fn flush(&mut self) -> Result<(), DatasetError> {
        self.check_whole()?;
        self.seal()?;
        let synced = self.run.writer.sync_project();
        self.keep(synced)
    }

    fn check_whole(&self) -> Result<(), DatasetError> {
        self.failed.clone().map_or(Ok(()), Err)
    }

    /// `done`, its error kept for every later call.
    fn keep(&mut self, done: Result<(), StoreError>) -> Result<(), DatasetError> {
        done.map_err(|e| {
            let e = DatasetError::from(e);
            self.failed = Some(e.clone());
            e
        })
    }

    /// Close the run and put the table at its path again, with its rows: it is whole. A table moved meanwhile stays where it
    /// was moved to, with the note and the conditions it has by now. The entry of that.
    ///
    /// It does not wait for the disk, as [Self::flush] does: until the system writes the file back, a power failure can take
    /// the last rows, and then the number of rows too.
    ///
    /// [WriteError::Gone] where the path was removed or replaced meanwhile. With every error the rows stay in the run, and
    /// a table that is still at its path reads as one that ended early.
    pub fn finish(mut self) -> Result<EntryRef, DatasetError> {
        self.check_whole()?;
        self.seal()?;
        let Self { tracks, mut run, place, rows, .. } = self;
        // a run closes once no handle of a track is out
        drop(tracks);
        run.close()?;
        place.put_whole(&run, rows)
    }
}

/// A table being written that is listed nowhere: an import, whose file may turn out to be damaged at its last line.
///
/// Dropped before [list_tables] lists it, its run is hidden: it is never shown, and
/// [Store::compact](eventfull_store::Store::compact) frees its bytes. Of a project whose process is killed the run stays, closed by
/// the next open, and no path names it.
#[derive(Debug)]
pub struct TableDraft(TableWriter);

impl TableDraft {
    /// Begin the table `new`. Refused as [TableWriter::create] refuses; [list_tables] asks again whether the path is free.
    pub fn begin(store: &Store, new: NewTable) -> Result<Self, DatasetError> {
        let mut table = TableWriter::begin(store, new)?;
        table.run.hold_for(table.place.path())?;
        Ok(Self(table))
    }

    /// The run with its cells.
    pub fn run(&self) -> RunId {
        self.0.run()
    }

    /// The rows it has now.
    pub fn rows(&self) -> RowCount {
        self.0.rows()
    }

    /// Add rows at the end, as [TableWriter::append] does.
    pub fn append(&mut self, cells: Vec<Values>) -> Result<RowCount, DatasetError> {
        self.0.append(cells)
    }

    /// Say that all rows are there, and what the note is by now. The disk holds them once this returns.
    pub fn whole(mut self, note: String) -> Result<WholeTable, DatasetError> {
        check_note(&note)?;
        self.0.flush()?;
        let TableWriter { tracks, mut run, place, mut stored, runs, rows, .. } = self.0;
        stored.note = note;
        let value = value_of(&with_rows(&stored, rows), runs)?;
        // a run closes once no handle of a track is out
        drop(tracks);
        run.close()?;
        Ok(WholeTable { run, place, value })
    }
}

/// A table with all its rows that is not listed yet, see [TableDraft].
pub struct WholeTable {
    run: OpenRun,
    place: Place,
    value: PathValueOwned,
}

impl fmt::Debug for WholeTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WholeTable").field("run", &self.run()).finish_non_exhaustive()
    }
}

impl WholeTable {
    /// The run with its cells.
    pub fn run(&self) -> RunId {
        self.run.writer.id()
    }
}

/// List `tables`, each at its path, by one entry of the first one's actor: all of them or none, and one undo. They are of one
/// store. The entry; none for no table.
///
/// Refused where a path is written or taken by now, as [TableWriter::create] refuses, and for two tables of one path. Then
/// their runs are hidden.
pub fn list_tables(mut tables: Vec<WholeTable>) -> Result<Option<EntryRef>, DatasetError> {
    let all: Vec<_> = tables.iter().map(|table| (&table.place, &table.run, &table.value)).collect();
    let listed = put_all(&all)?;
    for table in &mut tables {
        table.run.set_listed();
    }
    Ok(listed)
}

fn with_rows(stored: &StoredTableOwned, rows: u64) -> DatasetOwned {
    DatasetOwned::Table(StoredTableOwned { rows: Some(rows), ..stored.clone() })
}

/// For each column of times, its clock as a file names it: with a run that defines it.
fn clocks_of_times(names: &ClockNames, columns: &Columns) -> Result<Vec<Option<ClockRef>>, WriteError> {
    let clocks = columns.iter().map(|column| match &column.kind {
        ColumnKind::Time(clock) => {
            let saved = saved_clock(names, *clock);
            saved.map(Some).map_err(|why| WriteError::Clock { column: column.name.clone(), why })
        }
        _ => Ok(None),
    });
    clocks.collect()
}

fn saved_clock(names: &ClockNames, clock: ClockKey) -> Result<ClockRef, &'static str> {
    let saved = names.saved(clock);
    if saved.run.is_none() || names.resolve(saved) != Some(clock) {
        return Err("no run of the project defines it");
    }
    match names.said(saved) {
        Some((Some(_), _)) => Ok(saved),
        Some((None, _)) => Err("it counts places and no time"),
        None => Err("no run of the project defines it"),
    }
}
