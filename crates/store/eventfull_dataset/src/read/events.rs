//! The columns that hold no numbers: an item at the tick of its row, none where the cell is missing.

use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;

use eventfull_store::EventReads;
use eventfull_time::Tick;

use crate::{ColumnKind, DatasetError, Date, READ_BYTES_MAX, Values};

/// The cells of the rows `rows` of the column `name` of `kind`, which holds no numbers, from the items of `reads`. A
/// choice that is not in its list reads as missing. Texts take of `room`, the bytes left for this read of several columns.
pub(super) fn values(
    reads: &EventReads<'_>,
    (name, kind): (&str, &ColumnKind),
    rows: Range<u64>,
    room: &Cell<u64>,
) -> Result<Values, DatasetError> {
    Ok(match kind {
        ColumnKind::Number { .. } => {
            return Err(DatasetError::Kind { column: name.to_owned(), holds: kind.holds(), asked: "items" });
        }
        ColumnKind::Date => Values::Dates(cells(reads, name, rows, None, |bytes| Some(Some(Date::from_raw(i64_of(bytes)?))))?),
        ColumnKind::Time(_) => Values::Times(cells(reads, name, rows, None, |bytes| Some(Some(Tick(i64_of(bytes)?))))?),
        ColumnKind::Text => Values::Texts(cells(reads, name, rows, Some(room), |bytes| {
            Some(Some(Arc::from(std::str::from_utf8(bytes).ok()?)))
        })?),
        ColumnKind::Choice(choices) => {
            let choice = |bytes: &[u8]| Some(choices.get(place(bytes)?).cloned());
            Values::Texts(cells(reads, name, rows, None, choice)?)
        }
    })
}

/// How many cells of the rows `rows` of the column `name` are a place past the `choices` of its list.
pub(super) fn unknown_choices(reads: &EventReads<'_>, name: &str, choices: usize, rows: Range<u64>) -> Result<u64, DatasetError> {
    let places = cells(reads, name, rows, None, |bytes| Some(Some(place(bytes)?)))?;
    Ok(places.into_iter().flatten().filter(|at| *at >= choices).count() as u64)
}

/// A cell for each of `rows`, as `cell` makes it of an item's bytes: None there for bytes that are none. Items take of
/// `room` where it is given, and more than it has only for a row by itself.
fn cells<T: Clone>(
    reads: &EventReads<'_>,
    name: &str,
    rows: Range<u64>,
    room: Option<&Cell<u64>>,
    cell: impl Fn(&[u8]) -> Option<Option<T>>,
) -> Result<Vec<Option<T>>, DatasetError> {
    let damaged = |how: &str| DatasetError::Damaged(format!("column {name:?}: {how}"));
    let tick = |row: u64| i64::try_from(row).ok().ok_or_else(|| damaged("it has no such rows"));
    let ordinals = reads.lower_bound(tick(rows.start)?)?..reads.lower_bound(tick(rows.end)?)?;
    let items = ordinals.end.saturating_sub(ordinals.start);
    // the caller bounds the rows of one read
    let mut found = vec![None; (rows.end - rows.start) as usize];
    let (mut next, mut read) = (rows.start, 0);
    for item in reads.iter_items(ordinals) {
        let item = item?;
        let row = u64::try_from(item.start).ok().ok_or_else(|| damaged("a cell is before the first row"))?;
        if row < next {
            return Err(damaged("a row has two cells"));
        }
        let at = found
            .get_mut((row - rows.start) as usize)
            .ok_or_else(|| damaged("its items are not in the order of the rows"))?;
        if let Some(room) = room {
            let left = room.get().checked_sub(item.payload.len() as u64);
            if left.is_none() && rows.end - rows.start > 1 {
                return Err(DatasetError::TooLong { max: READ_BYTES_MAX });
            }
            room.set(left.unwrap_or(0));
        }
        *at = cell(&item.payload).ok_or_else(|| damaged("a cell is not of its kind"))?;
        next = row + 1;
        read += 1;
    }
    if read != items {
        return Err(damaged("some of its cells do not read"));
    }
    Ok(found)
}

fn i64_of(bytes: &[u8]) -> Option<i64> {
    bytes.try_into().ok().map(i64::from_le_bytes)
}

/// The place in a list of choices that an item names.
fn place(bytes: &[u8]) -> Option<usize> {
    bytes.try_into().ok().map(u32::from_le_bytes).and_then(|at| usize::try_from(at).ok())
}
