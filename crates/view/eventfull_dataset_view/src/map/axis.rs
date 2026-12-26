//! One axis of a map: its cells at their true width, and cells too narrow to see put together.

use std::ops::Range;

use eventfull_dataset::{Axis, CellCount, PlaceIndex, Unit};
use eventfull_view::histogram::Lies;

use crate::place::ticks_of;
use crate::{Scale, Tick, ValueAxis, ValueRange, ViewError};

/// The most places along one axis that a map shows.
const PLACES_MAX: u32 = 1 << 24;

/// One axis of a map.
#[derive(Debug, Clone, PartialEq)]
pub struct MapAxis {
    /// Its name with the unit: `load current (A)`.
    pub title: String,
    /// The unit of its places.
    pub unit: Unit,
    /// Its scale and range: as the spec sets it, else from the outer edge of its lowest place to that of its highest.
    pub values: ValueAxis,
    /// Its ticks.
    pub ticks: Vec<Tick>,
    /// The edges of its cells in points from its low end, rising, one more than there are cells: an uneven axis has
    /// cells of uneven width. A cell that reaches past an end of the axis is cut there.
    pub edges: Vec<f64>,
    /// The places each cell covers, from the low end: one, or several too narrow to tell apart.
    pub cells: Vec<CellPlaces>,
}

/// The places along an axis that one cell of a map covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellPlaces {
    /// The place of the lowest value.
    pub low: PlaceIndex,
    /// The place of the highest value: below [Self::low] in the grid's order where the axis falls.
    pub high: PlaceIndex,
    /// The lowest and the highest value, in the axis' unit. Between uneven places neither is the middle of the cell.
    pub values: (f64, f64),
}

impl CellPlaces {
    /// How many places it covers.
    pub fn count(&self) -> u32 {
        self.low.get().abs_diff(self.high.get()) + 1
    }
}

/// The places of an axis by their value, from the lowest, with the edges between them on a scale.
///
/// An edge lies half way between two places on the scale, and as far beyond the outer ones. Nothing is listed: an axis
/// may have more places than a map takes.
struct Edges<'a> {
    axis: &'a Axis,
    scale: Scale,
    falls: bool,
}

impl<'a> Edges<'a> {
    fn new(axis: &'a Axis, scale: Scale) -> Result<Self, ViewError> {
        let ends = axis.at(PlaceIndex::new(0)).zip(axis.at(PlaceIndex::new(axis.count().saturating_sub(1))));
        let (first, last) = ends.ok_or(ViewError::Nothing)?;
        if scale == Scale::Log && first.min(last) <= 0.0 {
            return Err(ViewError::Value("a log axis has no place for 0 and below"));
        }
        Ok(Self { axis, scale, falls: first > last })
    }

    /// The place of the value `rank`, 0 the lowest.
    fn place(&self, rank: u32) -> PlaceIndex {
        PlaceIndex::new(if self.falls { self.axis.count() - 1 - rank } else { rank })
    }

    fn value(&self, rank: u32) -> f64 {
        self.axis.at(self.place(rank)).unwrap_or(f64::NAN)
    }

    /// The lower edge of the cell `rank`, in values; the upper one of the last for the count of places.
    fn edge(&self, rank: u32) -> f64 {
        let along = |v: f64| if self.scale == Scale::Log { v.ln() } else { v };
        let at = |rank: u32| along(self.value(rank));
        let last = self.axis.count() - 1;
        let edge = match rank {
            // one place alone is a cell of width 1, or of a tenth of a large value
            0 | 1 if last == 0 => {
                let half = at(0).abs().max(5.0) * 0.1;
                if rank == 0 { at(0) - half } else { at(0) + half }
            }
            0 => at(0) - (at(0).midpoint(at(1)) - at(0)),
            _ if rank > last => at(last) + (at(last) - at(last - 1).midpoint(at(last))),
            _ => at(rank - 1).midpoint(at(rank)),
        };
        if self.scale == Scale::Log { edge.exp() } else { edge }
    }

    /// The first of all edges that is not `early`, where the early ones come first; one past the last where all are.
    fn first_not(&self, early: impl Fn(f64) -> bool) -> u32 {
        let (mut from, mut to) = (0, self.axis.count());
        while from < to {
            let middle = from + (to - from) / 2;
            if early(self.edge(middle)) {
                from = middle + 1;
            } else {
                to = middle;
            }
        }
        from
    }

    /// The cells that `range` shows a part of.
    fn shown(&self, range: ValueRange) -> Range<u32> {
        // the cell before the first edge above the low end holds that end
        let from = self.first_not(|edge| edge <= range.lo).saturating_sub(1);
        let to = self.first_not(|edge| edge < range.hi);
        if self.edge(self.axis.count()) <= range.lo {
            to..to
        } else {
            from..to.max(from)
        }
    }
}

/// The cells of one axis as they were read: kept in values, so they can be placed on an axis of any length and range.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AxisData {
    title: String,
    unit: Unit,
    scale: Scale,
    /// From the outer edge of the lowest place to that of the highest
    whole: ValueRange,
    /// The edges of the cells, in values, one more than there are cells; none without a cell
    edges: Vec<f64>,
    pub(super) cells: Vec<CellPlaces>,
}

impl AxisData {
    /// The cells of `axis` that `range` shows, or all, for a drawing `len_px` long. Where there are more than points,
    /// neighbours are put together as long as they are no wider than a point together. So at most two cells come to a
    /// point, and one wider than a point stands alone.
    pub(super) fn read(axis: &Axis, scale: Scale, range: Option<ValueRange>, len_px: f64) -> Result<Self, ViewError> {
        let by_rank = Edges::new(axis, scale)?;
        let whole = ValueRange { lo: by_rank.edge(0), hi: by_rank.edge(axis.count()) };
        let shown = range.map_or(0..axis.count(), |range| by_rank.shown(range));
        if shown.end - shown.start > PLACES_MAX {
            return Err(ViewError::TooManyCells {
                asked: CellCount::new(u64::from(shown.end - shown.start)),
                max: CellCount::new(u64::from(PLACES_MAX)),
                to: "show along one axis",
            });
        }
        let values = ValueAxis::new(scale, range.unwrap_or(whole), len_px).ok_or(ViewError::NoRoom)?;
        let merges = f64::from(shown.end - shown.start) > len_px;
        let (mut edges, mut cells) = (Vec::new(), Vec::<CellPlaces>::new());
        let mut begun = f64::NEG_INFINITY;
        for rank in shown.clone() {
            let (place, value) = (by_rank.place(rank), by_rank.value(rank));
            let end = values.px(by_rank.edge(rank + 1)).unwrap_or(f64::INFINITY);
            if let Some(cell) = cells.last_mut().filter(|_| merges && end - begun <= 1.0) {
                cell.high = place;
                cell.values.1 = value;
            } else {
                let edge = by_rank.edge(rank);
                begun = values.px(edge).unwrap_or(f64::NEG_INFINITY);
                edges.push(edge);
                cells.push(CellPlaces { low: place, high: place, values: (value, value) });
            }
        }
        if !cells.is_empty() {
            edges.push(by_rank.edge(shown.end));
        }
        let title = if axis.unit().is_none() {
            axis.name().to_owned()
        } else {
            format!("{} ({})", axis.name(), axis.unit())
        };
        Ok(Self { title, unit: axis.unit().clone(), scale, whole, edges, cells })
    }

    /// The places to read, in the grid's order; None without a cell.
    pub(super) fn places(&self) -> Option<Range<u32>> {
        let ends = [self.cells.first()?.low.get(), self.cells.last()?.high.get()];
        Some(*ends.iter().min()?..ends.iter().max()? + 1)
    }

    /// The cell of each of [Self::places], in their order.
    pub(super) fn cell_of_place(&self) -> Vec<u32> {
        let mut cells: Vec<_> = self.cells.iter().enumerate().collect();
        cells.sort_unstable_by_key(|(_, cell)| cell.low);
        cells.iter().flat_map(|(at, cell)| std::iter::repeat_n(*at as u32, cell.count() as usize)).collect()
    }

    /// The axis `len_px` long over `range`, or over all of the grid's places.
    pub(super) fn place(&self, range: Option<ValueRange>, len_px: f64, lies: Lies) -> Result<MapAxis, ViewError> {
        let values = ValueAxis::new(self.scale, range.unwrap_or(self.whole), len_px).ok_or(ViewError::NoRoom)?;
        Ok(MapAxis {
            title: self.title.clone(),
            unit: self.unit.clone(),
            ticks: ticks_of(&values, &self.unit, lies).main,
            edges: self.edges.iter().map(|e| values.px(*e).unwrap_or(0.0).clamp(0.0, len_px)).collect(),
            values,
            cells: self.cells.clone(),
        })
    }
}

impl MapAxis {
    /// The cell at `at` points from the low end.
    pub(super) fn cell_at(&self, at: f64) -> Option<usize> {
        let after = self.edges.partition_point(|edge| *edge <= at);
        after.checked_sub(1).filter(|cell| *cell < self.cells.len())
    }
}
