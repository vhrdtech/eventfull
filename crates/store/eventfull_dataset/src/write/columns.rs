//! A table's columns as tracks of its run: their definitions, and their cells pushed.

use std::sync::Arc;

use eventfull_core::Element;
use eventfull_store::{EventsWriter, RunWriter, SeriesChain, SeriesWriter, StoreError};
use eventfull_time::Tick;
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    ClockNum, ElementDesc, EventsDef, FixedAxisOwned, GridDefOwned, ItemsOwned, Sample, Segment, TrackDefOwned, TrackKindOwned, TrackNum,
    TrackRepeat, TypeRefOwned,
};
use ww_version::{FullVersionOwned, VersionOwned};

use super::WriteError;
use crate::{Column, ColumnKind, Columns, RowIndex, Unit, Values};

/// The flag of a sample whose cell is missing, in a column of integers. In a column of floats a missing cell is NaN.
pub const MISSING_FLAG: u32 = 1;

/// The most bytes of one text.
pub const TEXT_BYTES_MAX: usize = 1 << 20;

/// The name space of the tracks' keys.
const KEYS: u64 = ww_tape::api_root_id("eventfull_dataset");

/// A level-0 summary node holds 2^this rows.
const BASE_SHIFT: u8 = 6;

/// 2^63: the first number past an `i64`, and exact in `f64`.
const PAST_I64: f64 = 9_223_372_036_854_775_808.0;
/// 2^64.
const PAST_U64: f64 = 18_446_744_073_709_551_616.0;

/// The unit as a track says it: none, or its symbol as the path of a type reference without a bundle.
pub(super) fn unit_ref(unit: &Unit) -> Option<TypeRefOwned> {
    (!unit.is_none()).then(|| TypeRefOwned {
        bundle: Vec::new(),
        krate: FullVersionOwned::new("exact_units".into(), VersionOwned::new(0, 0, 0)),
        path: unit.symbol().to_owned(),
        wire: None,
    })
}

/// The definition of the track number `place` + 1 named `name`, which is a `what` of the dataset. Its clock is the run's
/// first until told otherwise.
pub(super) fn track(what: &str, place: u32, name: &str, items: ItemsOwned, kind: TrackKindOwned) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(place + 1),
        key: ww_tape::track_key(KEYS, &[Segment::Name(what), Segment::Index(place), Segment::Name(name)]),
        clock: ClockNum::MIN,
        dimensions: Vec::new(),
        items,
        label: name.to_owned(),
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Numbers of `element` with `channels` a cell, one sample or time step a tick; a grid with `axes`.
pub(super) fn numbers(channels: u32, summaries: Option<SeriesSummarySpec>, axes: Vec<FixedAxisOwned>) -> TrackKindOwned {
    TrackKindOwned::Series(GridDefOwned {
        channels: UNib32(channels),
        period: Ratio64::ONE,
        scale: Magnitude::ONE,
        summaries,
        media: None,
        axes,
    })
}

/// The definition of each column's track, in order.
pub(super) fn definitions(columns: &Columns) -> Vec<TrackDefOwned> {
    let plain = |element| ItemsOwned::Numbers { element: ElementDesc::of(element), unit: None };
    let events = TrackKindOwned::Events(EventsDef::INSTANTS);
    let each = columns.iter().zip(0..).map(|(column, place)| {
        let (items, kind) = match &column.kind {
            ColumnKind::Number { stored } => {
                let element = ElementDesc::of(*stored);
                let summaries = SeriesSummarySpec {
                    base_shift: BASE_SHIFT,
                    stats: SeriesStats::all(element),
                    clip: None,
                };
                (
                    ItemsOwned::Numbers { element, unit: unit_ref(&column.unit) },
                    numbers(1, Some(summaries), Vec::new()),
                )
            }
            ColumnKind::Date | ColumnKind::Time(_) => (plain(Element::I64), events.clone()),
            ColumnKind::Choice(_) => (plain(Element::U32), events.clone()),
            ColumnKind::Text => (ItemsOwned::RawBytes, events.clone()),
        };
        track("column", place, &column.name, items, kind)
    });
    each.collect()
}

/// The numbers of an element: the least, the first past the greatest, and whether they are whole. None for pairs and bits,
/// which no column stores.
fn numbers_of(element: Element) -> Option<(f64, f64, bool)> {
    Some(match element {
        Element::I8 => (-128.0, 128.0, true),
        Element::I16 => (-32_768.0, 32_768.0, true),
        Element::I32 => (-2_147_483_648.0, 2_147_483_648.0, true),
        Element::I64 => (-PAST_I64, PAST_I64, true),
        Element::U8 => (0.0, 256.0, true),
        Element::U16 => (0.0, 65_536.0, true),
        Element::U32 => (0.0, 4_294_967_296.0, true),
        Element::U64 => (0.0, PAST_U64, true),
        Element::F32 | Element::F64 => (f64::NEG_INFINITY, f64::INFINITY, false),
        Element::ComplexI16 | Element::ComplexF32 | Element::Bool => return None,
    })
}

/// Refuses the first cell of `values` that `column` can't store as it is; `first` is the row of the first.
pub(super) fn check_cells(column: &Column, values: &Values, first: u64) -> Result<(), WriteError> {
    let refuse = |at: usize, why| WriteError::Cell {
        column: column.name.clone(),
        row: RowIndex::new(first.saturating_add(at as u64)),
        why,
    };
    match (&column.kind, values) {
        (ColumnKind::Number { stored }, Values::Numbers(cells)) => {
            let (least, past, whole) = numbers_of(*stored).ok_or_else(|| refuse(0, "its column stores no numbers"))?;
            for (at, v) in cells.iter().enumerate().filter(|(_, v)| !v.is_nan()) {
                if whole && !(least..past).contains(v) {
                    return Err(refuse(at, "it is out of the range of the column's type"));
                }
                if whole && v.fract() != 0.0 {
                    return Err(refuse(at, "it is no whole number, which the column's type stores"));
                }
                if *stored == Element::F32 && v.is_finite() && !(*v as f32).is_finite() {
                    return Err(refuse(at, "it is out of the range of the column's type"));
                }
            }
        }
        (ColumnKind::Text, Values::Texts(cells)) => {
            if let Some(at) = cells.iter().position(|c| c.as_ref().is_some_and(|t| t.len() > TEXT_BYTES_MAX)) {
                return Err(refuse(at, "its text is longer than 1 MiB"));
            }
        }
        _ => {}
    }
    Ok(())
}

/// The track of one column being written.
pub(super) enum ColumnTrack {
    /// A series, and the last number that was there
    Numbers {
        to: SeriesWriter,
        stored: Element,
        last: Option<f64>,
    },
    /// Events with an item per cell that is there
    Items(EventsWriter),
    /// The same of a list of choices
    Choices(EventsWriter, Arc<[Arc<str>]>),
}

impl ColumnTrack {
    /// Add the tracks `definitions` of `columns` to `run`, in order: those of items in one step.
    pub(super) fn add_all(run: &mut RunWriter, columns: &Columns, definitions: &[TrackDefOwned]) -> Result<Vec<Self>, StoreError> {
        let of_items = columns.iter().zip(definitions).filter(|(c, _)| !c.is_number());
        let of_items: Vec<TrackDefOwned> = of_items.map(|(_, def)| def.clone()).collect();
        let items = if of_items.is_empty() {
            Vec::new()
        } else {
            run.add_events_tracks(&of_items)?
        };
        let mut items = items.into_iter();
        let mut next = || items.next().expect("a handle for each definition");
        let mut tracks = Vec::with_capacity(columns.len());
        for (column, def) in columns.iter().zip(definitions) {
            tracks.push(match &column.kind {
                ColumnKind::Number { stored } => Self::Numbers {
                    to: run.add_series_track(def, Tick(0), None, SeriesChain::Shared)?,
                    stored: *stored,
                    last: None,
                },
                ColumnKind::Choice(choices) => Self::Choices(next(), Arc::clone(choices)),
                ColumnKind::Date | ColumnKind::Time(_) | ColumnKind::Text => Self::Items(next()),
            });
        }
        Ok(tracks)
    }

    /// Whether every row has a sample here: what a reader counts the rows of an unfinished table by.
    pub(super) fn counts_rows(&self) -> bool {
        matches!(self, Self::Numbers { .. })
    }

    /// Push the cells `values`, checked before ([check_cells]), from row `first` on.
    pub(super) fn push(&mut self, values: &Values, first: i64) -> Result<(), StoreError> {
        match (self, values) {
            (Self::Numbers { to, stored, last }, Values::Numbers(cells)) => push_numbers(to, *stored, last, cells),
            (Self::Items(to), Values::Dates(cells)) => push_items(to, first, cells, |d| Some(d.raw().to_le_bytes())),
            (Self::Items(to), Values::Times(cells)) => push_items(to, first, cells, |t| Some(t.0.to_le_bytes())),
            (Self::Items(to), Values::Texts(cells)) => push_items(to, first, cells, |t| Some(t.as_bytes().to_vec())),
            (Self::Choices(to, choices), Values::Texts(cells)) => push_items(to, first, cells, |t| {
                let place = choices.iter().position(|c| c == t)?;
                Some((place as u32).to_le_bytes())
            }),
            _ => unreachable!("the cells of each column were checked to be of its kind"),
        }
    }

    /// Seal what is open, so the file gets it.
    pub(super) fn seal(&mut self) -> Result<(), StoreError> {
        match self {
            Self::Numbers { to, .. } => to.seal(),
            Self::Items(to) | Self::Choices(to, _) => to.seal(),
        }
    }
}

/// Push an item at the row of each cell that is there, its payload as `bytes` gives it.
fn push_items<C, B: AsRef<[u8]>>(
    to: &mut EventsWriter,
    first: i64,
    cells: &[Option<C>],
    bytes: impl Fn(&C) -> Option<B>,
) -> Result<(), StoreError> {
    for (row, cell) in (first..).zip(cells) {
        if let Some(cell) = cell {
            let payload = bytes(cell).expect("a choice was checked to be in its list");
            to.push(Tick(row), Tick(row), 0, payload.as_ref())?;
        }
    }
    Ok(())
}

fn push_numbers(to: &mut SeriesWriter, stored: Element, last: &mut Option<f64>, cells: &[f64]) -> Result<(), StoreError> {
    match stored {
        Element::I8 => push_whole(to, last, cells, |v| v as i8),
        Element::I16 => push_whole(to, last, cells, |v| v as i16),
        Element::I32 => push_whole(to, last, cells, |v| v as i32),
        Element::I64 => push_whole(to, last, cells, |v| v as i64),
        Element::U8 => push_whole(to, last, cells, |v| v as u8),
        Element::U16 => push_whole(to, last, cells, |v| v as u16),
        Element::U32 => push_whole(to, last, cells, |v| v as u32),
        Element::U64 => push_whole(to, last, cells, |v| v as u64),
        // one NaN for every missing cell, whatever bits the caller's has
        Element::F32 => to.push_samples(&cells.iter().map(|v| if v.is_nan() { f32::NAN } else { *v as f32 }).collect::<Vec<_>>()),
        Element::F64 => to.push_samples(&cells.iter().map(|v| if v.is_nan() { f64::NAN } else { *v }).collect::<Vec<_>>()),
        Element::ComplexI16 | Element::ComplexF32 | Element::Bool => unreachable!("Columns::new refuses pairs and bits"),
    }
}

/// Push whole numbers, each stretch of missing ones flagged. Under the flag stands the last number of the column before
/// it, at its start the first one of these cells.
fn push_whole<T: Sample + Send + Sync + 'static>(
    to: &mut SeriesWriter,
    last: &mut Option<f64>,
    cells: &[f64],
    number: impl Fn(f64) -> T,
) -> Result<(), StoreError> {
    let mut stand_in = last.or_else(|| cells.iter().copied().find(|v| !v.is_nan())).unwrap_or(0.0);
    let mut samples = Vec::with_capacity(cells.len());
    for stretch in cells.chunk_by(|a, b| a.is_nan() == b.is_nan()) {
        samples.clear();
        let there = stretch.last().copied().filter(|v| !v.is_nan());
        if let Some(newest) = there {
            samples.extend(stretch.iter().map(|v| number(*v)));
            to.push_flagged(&samples, 0)?;
            stand_in = newest;
            *last = Some(newest);
        } else {
            samples.extend(stretch.iter().map(|_| number(stand_in)));
            to.push_flagged(&samples, MISSING_FLAG)?;
        }
    }
    Ok(())
}
