//! Blocks counted and split.

use eventfull_export_api::{BLOCK_BYTES_MAX, CellsOwned, DataOwned, ShapeOwned, ValuesOwned};

/// How many rows, frames, changes or steps `data` of a track of `shape` holds, frames not recorded left out.
pub fn held(shape: &ShapeOwned, data: &DataOwned) -> usize {
    match data {
        DataOwned::Table(cells) => cells.first().map_or(0, |cells| cells.values.len()),
        DataOwned::Samples { values, .. } => values.len() / shape.parts().max(1),
        DataOwned::CanFrames(frames) => frames.ticks.len(),
        DataOwned::Levels(levels) => levels.ticks.len(),
        DataOwned::Grid(steps) => steps.ticks.len(),
        DataOwned::Unknown(_) => 0,
    }
}

/// Takes the first part of a gap in `data` that is too long for one block; the rest comes back.
///
/// A format may write a sample for every missing frame, so a gap counts as if its samples were there.
pub fn split_gap(shape: &ShapeOwned, mut data: DataOwned) -> (DataOwned, Option<DataOwned>) {
    let most = (BLOCK_BYTES_MAX / size_of::<u64>() / shape.parts().max(1)).max(1) as u64;
    let DataOwned::Samples { missing: all, .. } = data else {
        return (data, None);
    };
    if all <= most {
        return (data, None);
    }
    let mut rest = split_off(shape, &mut data, 0);
    if let (DataOwned::Samples { missing: first, .. }, DataOwned::Samples { missing: left, .. }) = (&mut data, &mut rest) {
        (*first, *left) = (most, all - most);
    }
    (data, Some(rest))
}

/// Splits `data` of a track of `shape` behind its first `at` rows, frames, changes or steps: it keeps those, the rest comes back.
pub fn split_off(shape: &ShapeOwned, data: &mut DataOwned, at: usize) -> DataOwned {
    let at = at.min(held(shape, data));
    match data {
        DataOwned::Table(cells) => DataOwned::Table(cells.iter_mut().map(|cells| split_cells(cells, at)).collect()),
        DataOwned::Samples { values, .. } => {
            let values = split_values(values, at * shape.parts().max(1));
            DataOwned::Samples { missing: 0, values }
        }
        DataOwned::CanFrames(frames) => {
            let (ends, bytes) = split_parts(&mut frames.ends, &mut frames.bytes, at);
            DataOwned::CanFrames(eventfull_export_api::CanFramesOwned {
                ticks: rest(&mut frames.ticks, at),
                buses: rest(&mut frames.buses, at),
                ids: rest(&mut frames.ids, at),
                flags: rest(&mut frames.flags, at),
                lens: rest(&mut frames.lens, at),
                ends,
                bytes,
            })
        }
        DataOwned::Levels(levels) => DataOwned::Levels(eventfull_export_api::LevelsOwned {
            ticks: rest(&mut levels.ticks, at),
            signals: rest(&mut levels.signals, at),
            levels: rest(&mut levels.levels, at),
        }),
        DataOwned::Grid(steps) => {
            let places = match shape {
                ShapeOwned::Grid { axis, .. } => usize::try_from(axis.places).unwrap_or(usize::MAX),
                _ => 1,
            };
            DataOwned::Grid(eventfull_export_api::GridStepsOwned {
                ticks: rest(&mut steps.ticks, at),
                values: split_values(&mut steps.values, at.saturating_mul(places)),
            })
        }
        DataOwned::Unknown(n) => DataOwned::Unknown(*n),
    }
}

/// `list` behind its first `at` entries. Lists of a faulty source may differ in length.
fn rest<T>(list: &mut Vec<T>, at: usize) -> Vec<T> {
    list.split_off(at.min(list.len()))
}

fn split_cells(cells: &mut CellsOwned, at: usize) -> CellsOwned {
    CellsOwned {
        states: rest(&mut cells.states, at),
        values: split_values(&mut cells.values, at),
    }
}

fn split_values(values: &mut ValuesOwned, at: usize) -> ValuesOwned {
    match values {
        ValuesOwned::Bool(v) => ValuesOwned::Bool(rest(v, at)),
        ValuesOwned::I8(v) => ValuesOwned::I8(rest(v, at)),
        ValuesOwned::U8(v) => ValuesOwned::U8(rest(v, at)),
        ValuesOwned::I16(v) => ValuesOwned::I16(rest(v, at)),
        ValuesOwned::U16(v) => ValuesOwned::U16(rest(v, at)),
        ValuesOwned::I32(v) => ValuesOwned::I32(rest(v, at)),
        ValuesOwned::U32(v) => ValuesOwned::U32(rest(v, at)),
        ValuesOwned::I64(v) => ValuesOwned::I64(rest(v, at)),
        ValuesOwned::U64(v) => ValuesOwned::U64(rest(v, at)),
        ValuesOwned::I128(v) => ValuesOwned::I128(rest(v, at)),
        ValuesOwned::F32(v) => ValuesOwned::F32(rest(v, at)),
        ValuesOwned::F64(v) => ValuesOwned::F64(rest(v, at)),
        ValuesOwned::Decimal { mantissas, exponents } => {
            ValuesOwned::Decimal { mantissas: rest(mantissas, at), exponents: rest(exponents, at) }
        }
        ValuesOwned::Ratio { nums, dens } => ValuesOwned::Ratio { nums: rest(nums, at), dens: rest(dens, at) },
        ValuesOwned::Bytes { ends, bytes } => {
            let (ends, bytes) = split_parts(ends, bytes, at);
            ValuesOwned::Bytes { ends, bytes }
        }
        ValuesOwned::Unknown(n) => ValuesOwned::Unknown(*n),
    }
}

/// Parts of `bytes` that end at `ends`, split behind the first `at`; the ends of the rest count from its own start.
fn split_parts(ends: &mut Vec<u32>, bytes: &mut Vec<u8>, at: usize) -> (Vec<u32>, Vec<u8>) {
    let mut others = rest(ends, at);
    let start = ends.last().copied().unwrap_or(0);
    for end in &mut others {
        *end = end.saturating_sub(start);
    }
    (others, rest(bytes, usize::try_from(start).unwrap_or(usize::MAX)))
}
