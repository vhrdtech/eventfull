//! Tables and grids read out of a store (DATA-1).
//!
//! [open] takes what a path under `data/` describes and finds its cells in the run it names: a series track for each
//! column of numbers, one sample a row, and an events track for each other column, one item at the tick of its row and
//! none where the cell is missing. A read takes the chunks that hold the rows asked for and no others.
//!
//! A project file comes from anyone. What a description says is checked against the run when it is opened, and what
//! contradicts it is an error of that table or grid alone.

mod cells;
mod events;
mod numbers;
mod rows;
mod unlisted;

use eventfull_core::{ClockKey, PathContentOwned, PathValueOwned, TrackId};
use eventfull_store::{RunReader, Store};
use exact_units::Magnitude;
use ww_tape::TrackDefOwned;

pub use self::cells::StoredCells;
pub use self::rows::StoredRows;
use crate::DatasetError;
use crate::stored::{DatasetOwned, NOTE_BYTES_MAX};
pub use unlisted::unlisted_runs;

/// What a path under `data/` holds, open to read.
#[derive(Debug)]
pub enum OpenDataset {
    /// Rows and columns.
    Table(Box<StoredRows>),
    /// Cells along axes: one source for each quantity, their axes the same.
    Grid(Vec<StoredCells>),
}

/// Opens the table or the grid at `path`. No cell is read yet.
///
/// An error is of this dataset alone: nothing at the path, a value that describes no dataset, a run that is not in the
/// project, a description its tracks contradict.
pub fn open(store: &Store, path: &str) -> Result<OpenDataset, DatasetError> {
    let value = store
        .path_value(path)
        .ok_or_else(|| DatasetError::Damaged("nothing is kept at its path".to_owned()))?;
    let mut opened = open_version(store, &value)?;
    if let OpenDataset::Table(rows) = &mut opened {
        rows.follow_path(path);
    }
    Ok(opened)
}

/// Opens what `value`, the value of a path now or before, describes; see [open].
///
/// A table described while it was written has the rows its run holds now. It reads as ended early once nobody writes
/// the run, as this value never said that the table is whole.
pub fn open_version(store: &Store, value: &PathValueOwned) -> Result<OpenDataset, DatasetError> {
    let PathContentOwned::Typed(item) = &value.content else {
        return Err(DatasetError::Damaged("the value at its path describes no table and no grid".to_owned()));
    };
    let dataset = DatasetOwned::from_item(item)?;
    // a path keeps the data of the first run it names alone: the cells of another could go while the table is shown
    if dataset.run().is_some_and(|run| value.runs.first() != Some(&run)) {
        return Err(DatasetError::Damaged("the value at its path does not name the run of its cells first".to_owned()));
    }
    match dataset {
        DatasetOwned::Table(table) => StoredRows::open(store, table).map(|rows| OpenDataset::Table(Box::new(rows))),
        DatasetOwned::Grid(grid) => cells::open(store, &grid).map(OpenDataset::Grid),
        DatasetOwned::Unknown(_) => Err(DatasetError::Damaged("a newer version wrote it".to_owned())),
    }
}

/// Refuses a note longer than one may be.
fn check_note(note: &str) -> Result<(), DatasetError> {
    if note.len() > NOTE_BYTES_MAX {
        return Err(DatasetError::Damaged(format!("its note has {} bytes, {NOTE_BYTES_MAX} at most", note.len())));
    }
    Ok(())
}

/// The definition of track `track` of `run`, which has the cells of `name`, and the key of its clock. Refused: no such
/// track, and one on a clock that counts time, whose ticks are no rows.
fn track_of<'r>(run: &'r RunReader, track: TrackId, name: &str) -> Result<(&'r TrackDefOwned, ClockKey), DatasetError> {
    let described = run.chain_of(track).described();
    let def = described
        .track_by_id(track)
        .ok_or_else(|| DatasetError::Damaged(format!("its run has no track with the cells of {name:?}")))?;
    let clock = described
        .clocks
        .get(&def.clock.get())
        .ok_or_else(|| DatasetError::Damaged(format!("the track of {name:?} names a clock that is not there")))?;
    if clock.counts_time() {
        return Err(DatasetError::Damaged(format!("the cells of {name:?} are on a clock that counts time, not places")));
    }
    Ok((def, clock.key()))
}

/// The stored number `v` in the unit of its track or axis, exact where a float can be: 3 at a scale of 1/10 is 0.3.
/// None at a scale that is no plain number.
fn scaled(scale: Magnitude, v: f64) -> Option<f64> {
    if scale == Magnitude::ONE { Some(v) } else { scale.apply_f64(v) }
}

/// Refuses tracks on several clocks: the places of one are not those of another.
fn check_clock(seen: &mut Option<ClockKey>, clock: ClockKey) -> Result<(), DatasetError> {
    if *seen.get_or_insert(clock) == clock {
        Ok(())
    } else {
        Err(DatasetError::Damaged("its tracks count their places on several clocks".to_owned()))
    }
}
