//! A drawing whose every number was looked at, the only thing that is drawn.

use std::collections::BTreeMap;

use eventfull_table_api::{Region, Stored, ValuesOwned};

use crate::refused::require;
use crate::{
    Card, ClickOwned, Data, Deed, DrawingOwned, DrawnOwned, FieldValuesOwned, LayerOwned, MarkOwned, Offered, OfferedTable, OnOwned,
    PlaneOwned, Reading, Track, VALUE_MIN, What, Why,
};

/// The tables that an app offered, for the columns that a drawing uses.
pub trait Tables {
    /// The numbers of a column of the table with the key `table`, of the type and as many as were
    /// [offered](crate::Offered). `None`: it is gone.
    fn column(&self, table: u64, column: u16) -> Option<ValuesOwned>;
}

/// No tables.
impl Tables for () {
    fn column(&self, _: u64, _: u16) -> Option<ValuesOwned> {
        None
    }
}

/// A drawing with its numbers, all of it checked. [Filler::finish](crate::Filler::finish) makes it, and nothing else.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub(super) drawing: DrawingOwned,
    pub(super) sent: Vec<ValuesOwned>,
    pub(super) offered: BTreeMap<(u16, u16), ValuesOwned>,
    pub(super) kept: Kept,
}

/// What a drawing was read against. Every place in it counts in these lists, whatever is offered later.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Kept {
    pub(super) tables: Vec<KeptTable>,
    pub(super) tracks: Vec<u64>,
    /// The key of each property, and its least and most.
    pub(super) properties: Vec<(u64, [f64; 2])>,
}

/// An offered table.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct KeptTable {
    pub(super) key: u64,
    pub(super) rows: u32,
    pub(super) columns: Vec<Option<Stored>>,
}

impl Kept {
    pub(super) fn new(offered: &Offered<'_>) -> Self {
        let table = |table: &OfferedTable<'_>| KeptTable {
            key: table.key,
            rows: table.rows,
            columns: table.columns.to_vec(),
        };
        Self {
            tables: offered.tables.iter().map(table).collect(),
            tracks: offered.tracks.to_vec(),
            properties: offered.properties.iter().map(|of| (of.key, [of.min, of.max])).collect(),
        }
    }
}

/// The numbers of a [Data](crate::Data).
#[derive(Debug, Clone, Copy)]
pub enum Numbers<'a> {
    /// A start and a step.
    Even {
        /// The first.
        start: f64,
        /// From one to the next.
        step: f64,
        /// How many.
        rows: usize,
    },
    /// Stored ones.
    Stored(&'a ValuesOwned),
}

impl Numbers<'_> {
    /// How many there are.
    pub const fn len(&self) -> usize {
        match self {
            Self::Even { rows, .. } => *rows,
            Self::Stored(values) => values.len(),
        }
    }

    /// Whether there is none.
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The number of `row`; NaN past the last. A whole number of 64 bits is the nearest float, and a number closer to 0
    /// than [VALUE_MIN] is 0.
    pub fn at(&self, row: usize) -> f64 {
        let value = self.stored(row);
        if value.abs() < VALUE_MIN { 0.0 } else { value }
    }

    fn stored(&self, row: usize) -> f64 {
        fn of<T: Copy>(values: &[T], row: usize, float: impl Fn(T) -> f64) -> f64 {
            values.get(row).map_or(f64::NAN, |v| float(*v))
        }
        match self {
            Self::Even { start, step, rows } if row < *rows => start + step * row as f64,
            Self::Even { .. } => f64::NAN,
            Self::Stored(values) => match values {
                ValuesOwned::I8(v) => of(v, row, f64::from),
                ValuesOwned::U8(v) => of(v, row, f64::from),
                ValuesOwned::I16(v) => of(v, row, f64::from),
                ValuesOwned::U16(v) => of(v, row, f64::from),
                ValuesOwned::I32(v) => of(v, row, f64::from),
                ValuesOwned::U32(v) => of(v, row, f64::from),
                ValuesOwned::I64(v) => of(v, row, |v| v as f64),
                ValuesOwned::U64(v) => of(v, row, |v| v as f64),
                ValuesOwned::F32(v) => of(v, row, f64::from),
                ValuesOwned::F64(v) => of(v, row, |v| v),
                _ => f64::NAN,
            },
        }
    }

    /// The whole number of `row`, exact; `None` past the last, and for a column of floats.
    pub fn whole(&self, row: usize) -> Option<i128> {
        fn of<T: Copy + Into<i128>>(values: &[T], row: usize) -> Option<i128> {
            values.get(row).map(|v| (*v).into())
        }
        match self {
            Self::Even { rows, .. } => {
                let v = self.at(row);
                (row < *rows && v % 1.0 == 0.0).then_some(v as i128)
            }
            Self::Stored(values) => match values {
                ValuesOwned::I8(v) => of(v, row),
                ValuesOwned::U8(v) => of(v, row),
                ValuesOwned::I16(v) => of(v, row),
                ValuesOwned::U16(v) => of(v, row),
                ValuesOwned::I32(v) => of(v, row),
                ValuesOwned::U32(v) => of(v, row),
                ValuesOwned::I64(v) => of(v, row),
                ValuesOwned::U64(v) => of(v, row),
                _ => None,
            },
        }
    }

    /// All of them.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = f64> + '_ {
        (0..self.len()).map(|row| self.at(row))
    }
}

impl Checked {
    /// What is drawn.
    pub const fn drawing(&self) -> &DrawingOwned {
        &self.drawing
    }

    /// The numbers of `data`, which is one of this drawing. None at all for one of another drawing that is not here.
    pub fn numbers(&self, data: &Data) -> Numbers<'_> {
        const NONE: Numbers<'static> = Numbers::Even { start: 0.0, step: 0.0, rows: 0 };
        match data {
            Data::Even { start, step, rows } => Numbers::Even { start: *start, step: *step, rows: *rows as usize },
            Data::Sent(column) => self.sent.get(usize::from(*column)).map_or(NONE, Numbers::Stored),
            Data::Offered(at) => self.offered.get(&(at.table, at.column)).map_or(NONE, Numbers::Stored),
            Data::Unknown(_) => NONE,
        }
    }

    /// The layers of the pane at `pane`; on an overlay, those of its entry at `pane`.
    pub fn layers(&self, pane: usize) -> &[LayerOwned] {
        let layers = match &self.drawing.drawn {
            DrawnOwned::Chart(chart) => chart.panes.get(pane).map(|pane| &pane.layers),
            DrawnOwned::Overlay(overlay) => overlay.over.get(pane).map(|over| &over.layers),
            DrawnOwned::Unknown(_) => None,
        };
        layers.map_or(&[], Vec::as_slice)
    }

    /// How many panes there are, or panes with something over them.
    pub const fn panes(&self) -> usize {
        match &self.drawing.drawn {
            DrawnOwned::Chart(chart) => chart.panes.len(),
            DrawnOwned::Overlay(overlay) => overlay.over.len(),
            DrawnOwned::Unknown(_) => 0,
        }
    }

    /// Whether the pane, or the one under an entry, has two axes at a right angle.
    pub(super) fn is_xy(&self, pane: usize) -> bool {
        match &self.drawing.drawn {
            DrawnOwned::Chart(chart) => chart.panes.get(pane).is_some_and(|pane| matches!(pane.plane, PlaneOwned::Xy(_))),
            DrawnOwned::Overlay(overlay) => overlay.over.get(pane).is_some_and(|over| matches!(over.on, OnOwned::Xy { .. })),
            DrawnOwned::Unknown(_) => false,
        }
    }

    /// How many rows the marks of `layer` have, each with a line on its card and a click.
    pub fn rows(&self, layer: &LayerOwned) -> usize {
        let data = match &layer.mark {
            MarkOwned::Line(s) | MarkOwned::Points(s) | MarkOwned::Sticks(s) | MarkOwned::Area(s) | MarkOwned::Outline(s) => &s.x,
            MarkOwned::Bars(bars) => &bars.heights,
            MarkOwned::Band(band) => &band.x,
            MarkOwned::Cells(cells) => &cells.values,
            MarkOwned::Circles(circles) => &circles.x,
            MarkOwned::Arrows(arrows) => &arrows.from_x,
            MarkOwned::Names(names) => &names.x,
            MarkOwned::Boxes(boxes) => &boxes.from_x,
            MarkOwned::Region(_) | MarkOwned::Rule(_) | MarkOwned::Contours(_) => return 1,
            MarkOwned::Unknown(_) => return 0,
        };
        self.numbers(data).len()
    }

    /// Which thing a mark is; `None` where its layer has no ids.
    pub fn id(&self, layer: &LayerOwned, row: usize) -> Option<u64> {
        self.numbers(layer.ids.as_ref()?).whole(row)?.try_into().ok()
    }

    /// The card at a mark: the module's lines, and what a click does. `offered` is as for [Self::deed]. Past the last
    /// row it is empty.
    pub fn card<'a>(&'a self, layer: &'a LayerOwned, row: usize, offered: &Offered<'_>) -> Card<'a> {
        let is_there = row < self.rows(layer);
        let lines = layer.card.iter().filter(|_| is_there).filter_map(|field| {
            let name = field.name.as_str();
            Some(match &field.values {
                FieldValuesOwned::Number { unit, values } => Reading::Number { name, unit, value: self.numbers(values).at(row) },
                FieldValuesOwned::Text { texts, which } => {
                    let which = usize::try_from(self.numbers(which).whole(row)?).ok()?;
                    Reading::Text { name, text: texts.get(which)? }
                }
                FieldValuesOwned::Unknown(_) => return None,
            })
        });
        Card { lines: lines.collect(), click: self.deed(layer, row, offered) }
    }

    /// What a click on a mark does now. `None`: nothing.
    ///
    /// `offered` is what the app offers now. A thing is found by its key, wherever it stands by then. A right that was
    /// taken back, a thing that is gone, a table that lost its rows or a property with other bounds ends here.
    ///
    /// # Errors
    ///
    /// What the click names is no longer there, or no longer allowed.
    pub fn deed(&self, layer: &LayerOwned, row: usize, offered: &Offered<'_>) -> Result<Option<Deed>, Why> {
        let Some(click) = layer.click.as_ref().filter(|_| row < self.rows(layer)) else {
            return Ok(None);
        };
        Ok(Some(match click {
            ClickOwned::Show { track, at } => {
                let track = match track {
                    Track::Same(track) => *track,
                    Track::Each(tracks) => self.place(tracks, row, What::Track)?,
                    Track::Unknown(_) => return Err(Why::Newer(What::Track)),
                };
                let track = *self.kept.tracks.get(track as usize).ok_or(Why::NoPlace(What::Track))?;
                require(offered.tracks.contains(&track), Why::NoPlace(What::Track))?;
                let tick = |at| self.numbers(at).whole(row).and_then(|tick| i64::try_from(tick).ok());
                let at = at.as_ref().map(|at| tick(at).ok_or(Why::Number(What::Tick))).transpose()?;
                Deed::Show { track, at }
            }
            ClickOwned::Select { table, rows } => {
                let row = self.place(rows, row, What::Row)?;
                let of = self.table(*table, offered)?;
                require(row < of.rows, Why::NoPlace(What::Row))?;
                Deed::Select { table: of.key, row }
            }
            ClickOwned::Filter { table, column, from, to } => {
                let within = Region { from: self.numbers(from).at(row), to: self.numbers(to).at(row) };
                if within.from.is_nan() || within.to.is_nan() {
                    return Ok(None);
                }
                let of = self.table(*table, offered)?;
                let has_numbers = of.columns.get(usize::from(*column)).is_some_and(Option::is_some);
                require(has_numbers, Why::NoPlace(What::Table))?;
                Deed::Filter { table: of.key, column: *column, within }
            }
            ClickOwned::Copy { field } => Deed::Copy { field: *field },
            ClickOwned::Set { property, unit, values } => {
                require(offered.may_set, Why::NotAllowed(What::Click))?;
                let gone = Why::NoPlace(What::Property);
                let (key, _) = *self.kept.properties.get(usize::from(*property)).ok_or(gone)?;
                let of = offered.properties.iter().find(|of| of.key == key).ok_or(gone)?;
                require(of.unit == unit, Why::Unfit(What::Unit))?;
                let value = self.numbers(values).at(row);
                require(of.min <= value && value <= of.max, Why::Number(What::Property))?;
                Deed::Set { property: key, value }
            }
            ClickOwned::Unknown(_) => return Err(Why::Newer(What::Click)),
        }))
    }

    /// The table that stood at `place` when the drawing was read, as it is offered now.
    fn table<'o>(&self, place: u16, offered: &Offered<'o>) -> Result<&'o OfferedTable<'o>, Why> {
        let gone = Why::NoPlace(What::Table);
        let key = self.kept.tables.get(usize::from(place)).ok_or(gone)?.key;
        offered.tables.iter().find(|table| table.key == key).ok_or(gone)
    }

    fn place(&self, data: &Data, row: usize, what: What) -> Result<u32, Why> {
        let place = self.numbers(data).whole(row).and_then(|place| u32::try_from(place).ok());
        place.ok_or(Why::NoPlace(what))
    }
}
