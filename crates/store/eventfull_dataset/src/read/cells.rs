//! A grid kept in a project: a grid track for each quantity, with one time step at tick 0.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_store::{GridIndex, GridShape, GridValue, GridValues, HeldRun, Store};
use ww_tape::samples::Scalar;
use ww_tape::{AxisCoordsOwned, FixedAxisOwned};

use super::{check_clock, check_note, scaled, track_of};
use crate::model::check_name;
use crate::stored::StoredGridOwned;
use crate::{
    AXES_MAX, Axis, COLUMNS_MAX, CellBox, Conditions, DatasetError, GridSource, NAME_BYTES_MAX, Parts, Places, Quantity, ReadPart, Unit,
};

/// One quantity of a grid kept in a project, open to read. The quantities of a grid share its run.
#[derive(Clone)]
pub struct StoredCells {
    run: Arc<HeldRun>,
    track: TrackId,
    index: Arc<GridIndex>,
    axes: Arc<[Axis]>,
    quantity: Quantity,
    parts: Parts,
    conditions: Conditions,
}

impl std::fmt::Debug for StoredCells {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCells")
            .field("quantity", &self.quantity)
            .field("axes", &self.axes)
            .finish_non_exhaustive()
    }
}

/// The quantities of the grid that `grid` describes.
pub(super) fn open(store: &Store, grid: &StoredGridOwned) -> Result<Vec<StoredCells>, DatasetError> {
    let has = grid.quantities.len();
    if has > COLUMNS_MAX {
        return Err(DatasetError::TooWide { has, max: COLUMNS_MAX });
    }
    if has == 0 {
        return Err(DatasetError::Damaged("it is a grid of nothing".to_owned()));
    }
    check_note(&grid.note)?;
    let conditions = grid.conditions()?;
    let run = Arc::new(store.read_run(grid.run)?);
    let (mut names, mut tracks) = (BTreeSet::new(), BTreeSet::new());
    let mut clock = None;
    let mut opened: Vec<StoredCells> = Vec::with_capacity(has);
    for q in &grid.quantities {
        check_name(&q.name)?;
        if !q.unit.is_empty() {
            check_name(&q.unit)?;
        }
        if !names.insert(&q.name) {
            return Err(DatasetError::Twice(q.name.clone()));
        }
        if !tracks.insert(q.track) {
            return Err(DatasetError::Damaged(format!("two quantities have the cells of {:?}", q.name)));
        }
        let (def, on) = track_of(&run, q.track, &q.name)?;
        check_clock(&mut clock, on)?;
        let damaged = |how: &str| DatasetError::Damaged(format!("quantity {:?}: {how}", q.name));
        let shape = GridShape::of(def).ok_or_else(|| damaged("its track is no grid of numbers"))?;
        // a complex number is two values, the real part first, whether as channels or as an element of two parts
        let parts = match shape.lanes {
            1 => Parts::One,
            2 => Parts::Complex,
            _ => return Err(damaged("its cells hold more than a complex number")),
        };
        // its numbers count from 0, and none of them is a bit
        if shape.shape.element.zero.is_some() || shape.shape.element.scalar() == Scalar::Bool {
            return Err(damaged("its numbers are of a type no grid has"));
        }
        if scaled(shape.scale, 1.0).is_none() {
            return Err(damaged("the scale of its numbers is no number"));
        }
        let axes = axes_of(&shape.axes)?;
        if let Some(first) = opened.first()
            && *first.axes != *axes
        {
            return Err(damaged("its axes are not those of the first quantity"));
        }
        let index = run.chain_of(q.track).grid_index(q.track)?;
        if (index.items(), index.ticks()) != (0..1, Some((0, 0))) {
            return Err(damaged("it has not one number for each place, at the first tick"));
        }
        opened.push(StoredCells {
            run: Arc::clone(&run),
            track: q.track,
            index,
            axes,
            quantity: Quantity { name: q.name.clone(), unit: Unit::from(q.unit.as_str()) },
            parts,
            conditions: conditions.clone(),
        });
    }
    Ok(opened)
}

/// The axes of a grid track, checked as [Axis::new] checks them.
fn axes_of(fixed: &[FixedAxisOwned]) -> Result<Arc<[Axis]>, DatasetError> {
    if fixed.len() > AXES_MAX {
        return Err(DatasetError::TooWide { has: fixed.len(), max: AXES_MAX });
    }
    let mut names = BTreeSet::new();
    let axes = fixed.iter().map(|axis| {
        if !names.insert(axis.name.as_str()) {
            return Err(DatasetError::Twice(axis.name.clone()));
        }
        // the symbol of the unit stands as the path of its type
        let unit = axis.unit.as_ref().map_or("", |unit| unit.path.as_str());
        if unit.len() > NAME_BYTES_MAX {
            return Err(DatasetError::Axis {
                axis: axis.name.clone(),
                why: "its unit is longer than 255 bytes",
            });
        }
        let place = |at: i64| {
            let why = "the scale of its places is no number";
            scaled(axis.scale, at as f64).ok_or_else(|| DatasetError::Axis { axis: axis.name.clone(), why })
        };
        let places = match &axis.coords {
            AxisCoordsOwned::Regular { origin, step } => Places::Regular {
                first: place(*origin)?,
                step: place(*step)?,
                count: axis.extent.0,
            },
            AxisCoordsOwned::Listed(places) if places.len() == axis.extent.0 as usize => {
                Places::Listed(places.iter().map(|at| place(*at)).collect::<Result<_, _>>()?)
            }
            AxisCoordsOwned::Listed(_) => {
                return Err(DatasetError::Axis {
                    axis: axis.name.clone(),
                    why: "it has not a value for each place",
                });
            }
            AxisCoordsOwned::Unknown(_) => {
                return Err(DatasetError::Axis { axis: axis.name.clone(), why: "a newer version wrote its places" });
            }
        };
        Axis::new(&axis.name, Unit::from(unit), places)
    });
    axes.collect()
}

impl GridSource for StoredCells {
    fn axes(&self) -> &[Axis] {
        &self.axes
    }

    fn quantity(&self) -> &Quantity {
        &self.quantity
    }

    fn parts(&self) -> Parts {
        self.parts
    }

    fn conditions(&self) -> &Conditions {
        &self.conditions
    }

    fn cells(&self, cells: &CellBox, part: ReadPart) -> Result<Vec<f64>, DatasetError> {
        cells.check(&self.axes)?;
        let part = match (part, self.parts) {
            (ReadPart::First, _) => 0,
            (ReadPart::Imaginary, Parts::Complex) => 1,
            (ReadPart::Imaginary, Parts::One) => return Err(DatasetError::Damaged("the grid has no imaginary part".into())),
        };
        let asked = (0..self.axes.len())
            .filter_map(|at| cells.at(at))
            .map(|r| r.start.get()..r.end.get())
            .collect::<Vec<_>>();
        match self.index.shape().shape.element.scalar() {
            Scalar::I8 => self.read::<i8>(&asked, part, f64::from),
            Scalar::I16 => self.read::<i16>(&asked, part, f64::from),
            Scalar::I32 => self.read::<i32>(&asked, part, f64::from),
            Scalar::I64 => self.read::<i64>(&asked, part, |v| v as f64),
            Scalar::U8 => self.read::<u8>(&asked, part, f64::from),
            Scalar::U16 => self.read::<u16>(&asked, part, f64::from),
            Scalar::U32 => self.read::<u32>(&asked, part, f64::from),
            Scalar::U64 => self.read::<u64>(&asked, part, |v| v as f64),
            Scalar::F32 => self.read::<f32>(&asked, part, f64::from),
            Scalar::F64 => self.read::<f64>(&asked, part, |v| v),
            Scalar::Bool => Err(DatasetError::Damaged("its numbers are of a type no grid has".to_owned())),
        }
    }
}

impl StoredCells {
    /// The number `part` of each cell of the box `asked`, stored as `T`. Only the tiles that meet the box are read.
    fn read<T: GridValue + Default>(&self, asked: &[Range<u32>], part: usize, number: impl Fn(T) -> f64) -> Result<Vec<f64>, DatasetError> {
        let shape = self.index.shape();
        let count = asked.iter().map(|r| (r.end - r.start) as usize).product();
        // the box was checked: no more cells than one read gives
        let mut out = vec![f64::NAN; count];
        // told by cell, not by number: a tile read twice stands for no other
        let mut seen = vec![false; count];
        let visit = self.run.chain_of(self.track).grid_cells::<T>(&self.index, 0..1, asked, 0, |tile| {
            let GridValues::Cells(values) = tile.values else { return };
            for (from, to, len) in overlap(tile.cells, asked) {
                let from = values.get(from * shape.lanes..(from + len) * shape.lanes).unwrap_or_default();
                let cells = from.chunks_exact(shape.lanes).filter_map(|cell| cell.get(part));
                for ((cell, seen), v) in out.iter_mut().zip(&mut seen).skip(to).take(len).zip(cells) {
                    if let Some(v) = scaled(shape.scale, number(*v)) {
                        *cell = v;
                        *seen = true;
                    }
                }
            }
        })?;
        if let Some(e) = visit.first_unread {
            return Err(e.into());
        }
        let filled = seen.iter().filter(|seen| **seen).count();
        if filled != count {
            return Err(DatasetError::Damaged(format!(
                "quantity {:?}: {filled} of {count} cells are there",
                self.quantity.name
            )));
        }
        Ok(out)
    }
}

/// The cells that the boxes `tile` and `asked` share, as runs along the last axis: where each begins among the cells of
/// `tile` and of `asked`, both with the last axis fastest, and its length.
fn overlap(tile: &[Range<u32>], asked: &[Range<u32>]) -> Vec<(usize, usize, usize)> {
    let side = |r: &Range<u32>| r.end.saturating_sub(r.start) as usize;
    let mut runs = vec![(0, 0, 1)];
    let last = asked.len().saturating_sub(1);
    for (axis, (t, a)) in tile.iter().zip(asked).enumerate() {
        let both = t.start.max(a.start)..t.end.min(a.end);
        if both.is_empty() {
            return Vec::new();
        }
        let (in_tile, in_asked) = ((both.start - t.start) as usize, (both.start - a.start) as usize);
        let (steps, len) = if axis == last { (1, side(&both)) } else { (side(&both), 1) };
        let next = runs
            .iter()
            .flat_map(|(from, to, _)| (0..steps).map(move |i| (from * side(t) + in_tile + i, to * side(a) + in_asked + i, len)));
        runs = next.collect();
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::overlap;

    #[test]
    fn a_box_and_a_tile_share_runs_along_the_last_axis() {
        // a tile of rows 2..4 and columns 4..8, and a box of rows 3..5 and columns 1..6
        assert_eq!(overlap(&[2..4, 4..8], &[3..5, 1..6]), [(4, 3, 2)]);
        assert_eq!(overlap(&[0..2, 0..2], &[0..2, 0..2]), [(0, 0, 2), (2, 2, 2)]);
        assert_eq!(overlap(&[0..2, 0..2], &[2..3, 0..2]), Vec::new());
    }
}
