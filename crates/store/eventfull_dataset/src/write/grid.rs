//! A grid written a tile at a time.

use eventfull_core::{Actor, Element, EntryRef, RunRecordOwned};
use eventfull_store::Store;
use eventfull_time::{Clock, Tick};
use ww_tape::{ClockNum, ElementDesc, FixedAxisOwned, ItemsOwned, TrackDefOwned};

use super::WriteError;
use super::axes::{Boxes, fixed, tiles};
use super::columns::{numbers, track, unit_ref};
use super::place::{OpenRun, Place, ROWS_CLOCK, value_of};
use crate::model::check_name;
use crate::stored::{DatasetOwned, StoredGridOwned};
use crate::{AXES_MAX, Axis, COLUMNS_MAX, CellBox, CellCount, Conditions, DatasetError, Parts, Quantity};

/// The most cells a grid is written with, of each quantity: 2^32.
pub const GRID_CELLS_MAX: CellCount = CellCount::new(1 << 32);

/// A grid to write.
#[derive(Debug, Clone, PartialEq)]
pub struct NewGrid {
    /// Where it is put: `data/bench/efficiency map`.
    pub path: String,
    /// Take the place of what is at the path, which stays as an older version; without it a path in use is refused.
    pub replace: bool,
    /// Its axes, 1 to [AXES_MAX], their names unlike each other.
    pub axes: Vec<Axis>,
    /// What its cells say, one number or a complex one each.
    pub quantities: Vec<(Quantity, Parts)>,
    /// What holds for all of it.
    pub conditions: Conditions,
    /// A remark, at most [NOTE_BYTES_MAX](crate::stored::NOTE_BYTES_MAX) bytes.
    pub note: String,
    /// Who writes it: the entry at the path is theirs, and so is the undo.
    pub by: Actor,
    /// What produced it, and from what.
    pub record: RunRecordOwned,
}

/// Write the grid `new`, its cells as `cells` gives them, and put it at its path once it is whole: one entry, one undo.
///
/// `cells` is asked for one box of one quantity at a time, the quantity by its place in [NewGrid::quantities], and memory
/// holds one box, of 2^16 cells at most. The boxes of a quantity cover the grid once, in an order of this function's
/// choice. It gives a number per cell, the last axis fastest, NaN where a cell is missing; for a complex quantity two
/// per cell, the real part and then the imaginary one.
///
/// Refused: what [TableWriter::create](crate::TableWriter::create) refuses of a path and a note; no axes, or more than
/// [AXES_MAX]; two axes or two quantities of one name; more than [GRID_CELLS_MAX] cells; an axis whose places no grid track
/// holds, or another number of cells than a box has. An error of `cells` is returned as it is. With every error the path
/// stays as it was.
pub fn write_grid(
    store: &Store,
    new: NewGrid,
    mut cells: impl FnMut(usize, &CellBox) -> Result<Vec<f64>, DatasetError>,
) -> Result<EntryRef, DatasetError> {
    let NewGrid { path, replace, axes, quantities, conditions, note, by, record } = new;
    let place = Place::new(store, (path, replace), &note, by)?;
    check(&axes, &quantities)?;
    let sides = tiles(&axes);
    let fixed = axes.iter().zip(&sides).map(|(axis, side)| fixed(axis, *side)).collect::<Result<Vec<_>, _>>()?;
    let mut defs: Vec<TrackDefOwned> = quantities.iter().zip(0..).map(|((q, parts), at)| definition(q, *parts, at, &fixed)).collect();
    let tracks: Vec<_> = quantities
        .iter()
        .zip(&defs)
        .map(|((q, _), def)| (q.clone(), eventfull_store::describe::track_def_id(def)))
        .collect();

    let mut run = place.begin(store, &record)?;
    let mut stored = StoredGridOwned::new(run.writer.id(), &tracks, &conditions);
    stored.note = note;
    // refused before the cells are asked for
    let value = value_of(&DatasetOwned::Grid(stored), vec![run.writer.id()])?;
    let number = ClockNum::new(run.writer.add_clock(&Clock::places(ROWS_CLOCK, "rows".to_owned()))?);
    for (at, (def, (_, parts))) in defs.iter_mut().zip(&quantities).enumerate() {
        def.clock = number;
        write_quantity(&mut run, def, &axes, &sides, *parts, |cells_of| cells(at, cells_of))?;
    }
    run.close()?;
    place.put(&run, value)
}

/// Write one quantity as grid track `def`, a tile at a time.
fn write_quantity(
    run: &mut OpenRun,
    def: &TrackDefOwned,
    axes: &[Axis],
    sides: &[u32],
    parts: Parts,
    mut cells: impl FnMut(&CellBox) -> Result<Vec<f64>, DatasetError>,
) -> Result<(), DatasetError> {
    let mut tiles = run.writer.add_grid_tiles::<f64>(def, Tick(0), None)?;
    for at in Boxes::new(axes, sides) {
        let asked = CellBox::new(at.clone());
        let mut values = cells(&asked)?;
        let has = values.len() as u64;
        let numbers = asked.count().get() * u64::from(channels(parts));
        if has != numbers {
            return Err(DatasetError::Damaged(format!("{has} numbers for a box of {numbers}")));
        }
        // one NaN for every missing cell, whatever bits the caller's has
        for v in values.iter_mut().filter(|v| v.is_nan()) {
            *v = f64::NAN;
        }
        tiles.write(&at, &values)?;
    }
    Ok(tiles.finish()?)
}

/// Refuses axes and quantities that are no grid's.
fn check(axes: &[Axis], quantities: &[(Quantity, Parts)]) -> Result<(), DatasetError> {
    if axes.is_empty() || axes.len() > AXES_MAX {
        return Err(DatasetError::TooWide { has: axes.len(), max: AXES_MAX });
    }
    if quantities.is_empty() {
        return Err(WriteError::NoQuantity.into());
    }
    if quantities.len() > COLUMNS_MAX {
        return Err(DatasetError::TooWide { has: quantities.len(), max: COLUMNS_MAX });
    }
    for (quantity, _) in quantities {
        check_name(&quantity.name)?;
        if !quantity.unit.is_none() {
            check_name(quantity.unit.symbol())?;
        }
    }
    check_once(axes.iter().map(Axis::name))?;
    check_once(quantities.iter().map(|(q, _)| q.name.as_str()))?;
    let asked = CellBox::all(axes).count();
    if asked > GRID_CELLS_MAX {
        return Err(DatasetError::TooMany { asked, max: GRID_CELLS_MAX });
    }
    Ok(())
}

fn check_once<'a>(names: impl Iterator<Item = &'a str>) -> Result<(), DatasetError> {
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        if !seen.insert(name) {
            return Err(DatasetError::Twice(name.to_owned()));
        }
    }
    Ok(())
}

fn channels(parts: Parts) -> u32 {
    match parts {
        Parts::One => 1,
        Parts::Complex => 2,
    }
}

fn definition(quantity: &Quantity, parts: Parts, at: u32, axes: &[FixedAxisOwned]) -> TrackDefOwned {
    let items = ItemsOwned::Numbers {
        element: ElementDesc::of(Element::F64),
        unit: unit_ref(&quantity.unit),
    };
    track(super::columns::QUANTITY, at, &quantity.name, items, numbers(channels(parts), None, axes.to_vec()))
}
