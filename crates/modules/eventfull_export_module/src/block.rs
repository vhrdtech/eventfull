//! The checks every block passes before its writer sees it.

use eventfull_export_api::{
    BLOCK_BYTES_MAX, BlockOwned, CanFramesOwned, CellState, CellsOwned, ColumnOwned, DataOwned, IntType, Kind, Level, LevelsOwned,
    RequestOwned, ShapeOwned, Stored, ValuesOwned,
};

use crate::{Result, bad_block};

/// The longest data of a CAN frame: CAN FD.
const CAN_BYTES_MAX: u8 = 64;
const ID_BITS: u32 = 11;
const ID_BITS_EXTENDED: u32 = 29;

/// Where the blocks of an export are.
pub(crate) struct Blocks {
    tracks: Vec<Track>,
    /// The track the last block was of.
    at: usize,
}

/// A track and what has come of it.
struct Track {
    shape: ShapeOwned,
    /// Rows, frames, changes or steps so far, frames not recorded included.
    length: u64,
    /// The time of the last frame, change or step.
    tick: Option<i64>,
}

impl Blocks {
    pub(crate) fn new(request: &RequestOwned) -> Self {
        let of = |track: &eventfull_export_api::TrackOwned| Track { shape: track.shape.clone(), length: 0, tick: None };
        Self { tracks: request.tracks.iter().map(of).collect(), at: 0 }
    }

    /// Whether `block` is what the request said.
    pub(crate) fn check(&mut self, block: &BlockOwned) -> Result<()> {
        let n = usize::from(block.track);
        if n < self.at {
            return Err(bad_block(format!("A block of track {n} after track {} has begun.", self.at)));
        }
        let size = block.data.size();
        if size > BLOCK_BYTES_MAX {
            return Err(bad_block(format!("A block of {size} bytes, more than {BLOCK_BYTES_MAX}.")));
        }
        for track in self.at..n {
            self.whole(track)?;
        }
        self.at = n;
        let Some(track) = self.tracks.get_mut(n) else {
            return Err(bad_block(format!("A block of track {n}, which the request does not have.")));
        };
        track.check(&block.data)
    }

    /// Whether every track is whole.
    pub(crate) fn end(&self) -> Result<()> {
        (self.at..self.tracks.len()).try_for_each(|track| self.whole(track))
    }

    /// Whether as much of track `n` came as the request said.
    fn whole(&self, n: usize) -> Result<()> {
        let Some(track) = self.tracks.get(n) else { return Ok(()) };
        match track.shape.length() {
            Some(said) if said != track.length => Err(bad_block(format!(
                "Track {n} ends after {} of {said} rows, frames, changes or steps.",
                track.length
            ))),
            _ => Ok(()),
        }
    }
}

impl Track {
    fn check(&mut self, data: &DataOwned) -> Result<()> {
        let rows = match (&self.shape, data) {
            (ShapeOwned::Table { columns, .. }, DataOwned::Table(cells)) => table(columns, cells)? as u64,
            (ShapeOwned::Samples { channels, stored, .. }, DataOwned::Samples { missing, values }) => {
                let frames = samples(channels.len(), *stored, values)? as u64;
                missing.checked_add(frames).ok_or_else(too_many)?
            }
            (ShapeOwned::CanFrames { buses, .. }, DataOwned::CanFrames(frames)) => {
                can_frames(buses.len(), frames)?;
                in_order(&frames.ticks, &mut self.tick)?;
                frames.ticks.len() as u64
            }
            (ShapeOwned::Levels { signals, end, .. }, DataOwned::Levels(levels)) => {
                check_levels(signals.len(), levels)?;
                in_order(&levels.ticks, &mut self.tick)?;
                if self.tick.is_some_and(|tick| tick > *end) {
                    return Err(bad_block("A change after the end of its track."));
                }
                levels.ticks.len() as u64
            }
            (ShapeOwned::Grid { axis, stored, .. }, DataOwned::Grid(steps)) => {
                let places = usize::try_from(axis.places).map_err(|_over| too_many())?;
                let held = samples(places, *stored, &steps.values)?;
                ensure(held == steps.ticks.len(), "Another number of steps than of their times.")?;
                in_order(&steps.ticks, &mut self.tick)?;
                held as u64
            }
            _ => return Err(bad_block("The block is of another kind than its track.")),
        };
        self.length = self.length.checked_add(rows).ok_or_else(too_many)?;
        if self.shape.length().is_some_and(|said| self.length > said) {
            return Err(bad_block("More rows, frames, changes or steps than the request said."));
        }
        Ok(())
    }
}

fn too_many() -> eventfull_export_api::ExportErrorOwned {
    bad_block("More rows, frames, changes or steps than can be counted.")
}

fn ensure(right: bool, reason: &str) -> Result<()> {
    if right { Ok(()) } else { Err(bad_block(reason)) }
}

/// Whether times only go on, also from the block before.
fn in_order(ticks: &[i64], last: &mut Option<i64>) -> Result<()> {
    let from = last.or_else(|| ticks.first().copied());
    let right = ticks.is_sorted() && from.zip(ticks.first().copied()).is_none_or(|(last, first)| last <= first);
    *last = ticks.last().copied().or(*last);
    ensure(right, "Times that go back.")
}

/// Whether `cells` are of `columns`; the rows.
fn table(columns: &[ColumnOwned], cells: &[CellsOwned]) -> Result<usize> {
    ensure(columns.len() == cells.len(), "Another number of columns than the request said.")?;
    let rows = cells.first().map_or(0, |cells| cells.values.len());
    for (column, cells) in columns.iter().zip(cells) {
        let right = cells.values.len() == rows && (cells.states.is_empty() || cells.states.len() == rows);
        ensure(right, "Columns of different lengths.")?;
        ensure(
            !cells.states.iter().any(|state| matches!(state, CellState::Unknown(_))),
            "A cell in an unknown state.",
        )?;
        if !fits(column.kind, cells) {
            return Err(bad_block(format!("The values of column {:?} are not of its kind.", column.name)));
        }
    }
    Ok(rows)
}

/// Whether the values of `cells` are of `kind`: their type, and the bounds of those that have a value.
fn fits(kind: Kind, cells: &CellsOwned) -> bool {
    let states = &cells.states;
    match (kind, &cells.values) {
        (Kind::Bool, ValuesOwned::Bool(_))
        | (Kind::F32, ValuesOwned::F32(_))
        | (Kind::F64, ValuesOwned::F64(_))
        | (Kind::Time, ValuesOwned::I64(_)) => true,
        (Kind::Int { min, max }, values) => ints(IntType::of(min, max), min, max, values, states),
        (Kind::Decimal { digits_max }, ValuesOwned::Decimal { mantissas, exponents }) => {
            let bound = 10_u128.checked_pow(digits_max.into());
            mantissas.len() == exponents.len() && every(mantissas, states, |m| bound.is_none_or(|bound| m.unsigned_abs() < bound))
        }
        (Kind::Ratio { den }, ValuesOwned::Ratio { nums, dens }) => {
            nums.len() == dens.len() && dens.iter().all(|d| *d != 0) && every(dens, states, |d| den.is_multiple_of(d))
        }
        (Kind::Text { chars_max }, ValuesOwned::Bytes { ends, bytes }) => {
            let fits = |text: &[u8]| str::from_utf8(text).is_ok_and(|text| within(chars_max, || text.chars().count()));
            parts(ends, bytes, fits)
        }
        (Kind::Bytes { bytes_max }, ValuesOwned::Bytes { ends, bytes }) => parts(ends, bytes, |part| within(bytes_max, || part.len())),
        _ => false,
    }
}

fn within(max: Option<u32>, len: impl Fn() -> usize) -> bool {
    max.is_none_or(|max| usize::try_from(max).is_ok_and(|max| len() <= max))
}

/// Whether `right` holds for every value; those of cells without one don't count.
fn every<T: Copy>(values: &[T], states: &[CellState], right: impl Fn(T) -> bool) -> bool {
    if states.is_empty() {
        return values.iter().all(|value| right(*value));
    }
    values.iter().zip(states).all(|(value, state)| *state != CellState::Value || right(*value))
}

/// Whether whole numbers travel in `int` and lie from `min` to `max`.
fn ints(int: IntType, min: i128, max: i128, values: &ValuesOwned, states: &[CellState]) -> bool {
    // the bounds fit the type, which was chosen from them
    macro_rules! within {
        ($v:expr, $t:ty) => {{
            let (Some(min), Some(max)) = (<$t>::try_from(min).ok(), <$t>::try_from(max).ok()) else {
                return false;
            };
            every($v, states, |v| (min..=max).contains(&v))
        }};
    }
    match (int, values) {
        (IntType::U8, ValuesOwned::U8(v)) => within!(v, u8),
        (IntType::I8, ValuesOwned::I8(v)) => within!(v, i8),
        (IntType::U16, ValuesOwned::U16(v)) => within!(v, u16),
        (IntType::I16, ValuesOwned::I16(v)) => within!(v, i16),
        (IntType::U32, ValuesOwned::U32(v)) => within!(v, u32),
        (IntType::I32, ValuesOwned::I32(v)) => within!(v, i32),
        (IntType::U64, ValuesOwned::U64(v)) => within!(v, u64),
        (IntType::I64, ValuesOwned::I64(v)) => within!(v, i64),
        (IntType::I128, ValuesOwned::I128(v)) => within!(v, i128),
        _ => false,
    }
}

/// Whether `ends` divide all of `bytes` into parts that are each `right`.
fn parts(ends: &[u32], bytes: &[u8], right: impl Fn(&[u8]) -> bool) -> bool {
    let mut start = 0;
    for end in ends {
        let Ok(end) = usize::try_from(*end) else { return false };
        let Some(part) = bytes.get(start..end) else { return false };
        if !right(part) {
            return false;
        }
        start = end;
    }
    start == bytes.len()
}

/// Whether `values` are samples of `channels` channels stored as `stored`; the frames.
fn samples(channels: usize, stored: Stored, values: &ValuesOwned) -> Result<usize> {
    let right = match (stored, values) {
        (Stored::I24, ValuesOwned::I32(v)) => v.iter().all(|v| (-(1 << 23)..1 << 23).contains(v)),
        (Stored::I8, ValuesOwned::I8(_))
        | (Stored::U8, ValuesOwned::U8(_))
        | (Stored::I16, ValuesOwned::I16(_))
        | (Stored::U16, ValuesOwned::U16(_))
        | (Stored::I32, ValuesOwned::I32(_))
        | (Stored::U32, ValuesOwned::U32(_))
        | (Stored::I64, ValuesOwned::I64(_))
        | (Stored::U64, ValuesOwned::U64(_))
        | (Stored::F32, ValuesOwned::F32(_))
        | (Stored::F64, ValuesOwned::F64(_)) => true,
        _ => false,
    };
    ensure(right, "Samples of another type than the request said.")?;
    ensure(values.len().is_multiple_of(channels), "A frame without all of its channels.")?;
    Ok(values.len() / channels)
}

fn can_frames(buses: usize, frames: &CanFramesOwned) -> Result<()> {
    let CanFramesOwned { ticks, buses: of, ids, flags, lens, ends, bytes } = frames;
    let rows = ticks.len();
    let same = [of.len(), ids.len(), flags.len(), lens.len(), ends.len()].iter().all(|len| *len == rows);
    ensure(same, "Lists of frames of different lengths.")?;
    ensure(of.iter().all(|bus| usize::from(*bus) < buses), "A frame of a bus the request does not have.")?;
    let mut start = 0;
    for (((id, flags), len), end) in ids.iter().zip(flags).zip(lens).zip(ends) {
        let bits = if flags.extended { ID_BITS_EXTENDED } else { ID_BITS };
        ensure(id >> bits == 0, "A frame with an identifier of too many bits.")?;
        ensure(*len <= CAN_BYTES_MAX, "A frame that states more than 64 bytes.")?;
        let held = end.checked_sub(start);
        let right = held == Some(if flags.remote { 0 } else { u32::from(*len) });
        ensure(right, "A frame with another length than it states.")?;
        start = *end;
    }
    ensure(usize::try_from(start).is_ok_and(|start| start == bytes.len()), "Data that belongs to no frame.")
}

fn check_levels(signals: usize, levels: &LevelsOwned) -> Result<()> {
    let LevelsOwned { ticks, signals: of, levels } = levels;
    ensure(of.len() == ticks.len() && levels.len() == ticks.len(), "Lists of changes of different lengths.")?;
    ensure(
        of.iter().all(|signal| usize::from(*signal) < signals),
        "A change of a signal the request does not have.",
    )?;
    ensure(!levels.iter().any(|level| matches!(level, Level::Unknown(_))), "An unknown level.")
}
