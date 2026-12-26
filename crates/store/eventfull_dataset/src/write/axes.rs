//! A grid's axes as a grid track keeps them: places as integers at an exact scale, and the tiles.

use std::ops::Range;

use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::grid::{AXIS_NAME_LEN_MAX, GRID_LISTED_MAX};
use ww_tape::{AxisCoordsOwned, FixedAxisOwned};

use super::columns::unit_ref;
use crate::{Axis, DatasetError, Places};

/// The most cells of a tile: what [write_grid](super::write_grid) asks for at once, and a read decodes at least.
const TILE_CELLS_MAX: u64 = 1 << 16;

/// The most decimals of places that are kept as decimals: 10^15 is the last power of ten under 2^53, up to which a read
/// divides exactly.
const DECIMALS_MAX: i8 = 15;

/// How far a place may move, as a part of itself, where no scale holds all of an axis exactly.
const ROUNDING_MAX: f64 = 1e-9;

/// 2^62: a place stays under it, so that a step more is an `i64` too.
const NUMBER_MAX: f64 = 4_611_686_018_427_388_000.0;

/// `axis` as a grid track keeps it, in tiles of `tile` places.
///
/// The places are exact where one scale holds all: tenths, thousandths, or a power of two. Where none does, as for a
/// sweep over many decades, each is the nearest number of the finest power of two, off by a billionth of itself at most.
/// Refused: a name or a list that is longer than a grid track keeps, and places too far apart for that.
pub(super) fn fixed(axis: &Axis, tile: u32) -> Result<FixedAxisOwned, DatasetError> {
    let refuse = |why| DatasetError::Axis { axis: axis.name().to_owned(), why };
    if axis.name().len() > AXIS_NAME_LEN_MAX {
        return Err(refuse("its name is longer than 64 bytes"));
    }
    let too_wide = "its places are too far apart for one scale";
    let (scale, coords) = match axis.places() {
        Places::Regular { first, step, .. } => {
            let (scale, numbers) = scaled(&[*first, *step]).ok_or_else(|| refuse(too_wide))?;
            let [origin, step] = numbers[..] else {
                return Err(refuse(too_wide));
            };
            (scale, AxisCoordsOwned::Regular { origin, step })
        }
        Places::Listed(places) => {
            if places.len() > GRID_LISTED_MAX as usize {
                return Err(refuse("it lists more than 65536 places"));
            }
            let (scale, numbers) = scaled(places).ok_or_else(|| refuse(too_wide))?;
            if !(numbers.is_sorted_by(|a, b| a < b) || numbers.is_sorted_by(|a, b| a > b)) {
                return Err(refuse(too_wide));
            }
            (scale, AxisCoordsOwned::Listed(numbers))
        }
    };
    Ok(FixedAxisOwned {
        name: axis.name().to_owned(),
        extent: UNib32(axis.count()),
        tile_extent: UNib32(tile),
        unit: unit_ref(axis.unit()),
        scale,
        coords,
        downsample: false,
    })
}

/// `places` as integers at one scale.
fn scaled(places: &[f64]) -> Option<(Magnitude, Vec<i64>)> {
    let decimal = (0..=DECIMALS_MAX).find_map(|decimals| {
        let parts = Magnitude::pow10(decimals).to_f64();
        numbers(places, Magnitude::pow10(-decimals), 0.0, |v| v * parts)
    });
    decimal.or_else(|| {
        // from the finest scale on: the first that the largest place fits
        let scales = (-64..=63).filter_map(|e| Magnitude::checked_pow2(e).ok());
        let fits = |scale: &Magnitude| places.iter().all(|v| (v / scale.to_f64()).abs() < NUMBER_MAX);
        let scale = scales.into_iter().find(fits)?;
        numbers(places, scale, ROUNDING_MAX, |v| v / scale.to_f64())
    })
}

/// The number nearest to each place as `number` gives it; None where one reads back further from its place than `off`, a
/// part of the place.
fn numbers(places: &[f64], scale: Magnitude, off: f64, number: impl Fn(f64) -> f64) -> Option<(Magnitude, Vec<i64>)> {
    let each = places.iter().map(|v| {
        let n = number(*v).round();
        let is_near = n.abs() < NUMBER_MAX && (scale.apply_f64(n)? - v).abs() <= v.abs() * off;
        is_near.then_some(n as i64)
    });
    Some((scale, each.collect::<Option<_>>()?))
}

/// The places a tile holds along each axis: the whole axis, or a power of two, the longest side halved until a tile has
/// at most [TILE_CELLS_MAX] cells.
pub(super) fn tiles(axes: &[Axis]) -> Vec<u32> {
    let mut sides: Vec<u32> = axes.iter().map(Axis::count).collect();
    while sides.iter().fold(1u64, |n, side| n.saturating_mul(u64::from(*side))) > TILE_CELLS_MAX {
        let Some(longest) = sides.iter_mut().max_by_key(|side| **side) else {
            break;
        };
        // the greatest power of two under it
        *longest = 1 << (*longest - 1).max(1).ilog2();
    }
    sides
}

/// The boxes of the tiles of `sides` on `axes`, the last axis fastest.
pub(super) struct Boxes<'a> {
    axes: &'a [Axis],
    sides: &'a [u32],
    /// Where the next box starts; none after the last
    next: Option<Vec<u32>>,
}

impl<'a> Boxes<'a> {
    pub(super) fn new(axes: &'a [Axis], sides: &'a [u32]) -> Self {
        Self { axes, sides, next: Some(vec![0; axes.len()]) }
    }
}

impl Iterator for Boxes<'_> {
    type Item = Vec<Range<u32>>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut starts = self.next.take()?;
        let ends = starts.iter().zip(self.sides).zip(self.axes);
        let cells = ends.map(|((start, side), axis)| *start..start.saturating_add(*side).min(axis.count())).collect();
        for ((start, side), axis) in starts.iter_mut().zip(self.sides).zip(self.axes).rev() {
            *start = start.saturating_add(*side);
            if *start < axis.count() {
                self.next = Some(starts);
                break;
            }
            *start = 0;
        }
        Some(cells)
    }
}
