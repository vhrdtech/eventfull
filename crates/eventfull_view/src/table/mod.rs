//! The instance table's model (AX-1): one row per event of an events track, its start, duration, gap to the event
//! before and each field its decoder gives ([Cells]) as a column, sorted by any column.
//!
//! It works on any events track: bursts, decoded protocol frames, GPIO edges, log lines. A decoder that gives no cells
//! leaves one text column, the item's longest label. [read_table] reads a run's track through its decoder;
//! [EventTableBuilder] builds a table from rows a host has at hand. The view that draws it, its pointer and its link to
//! the timeline through a [ViewContext](crate::ViewContext) is `eventfull_timeline::table`.
//!
//! A table holds every row in a few columns of numbers, about 30 bytes a row and 16 a field cell, so a frame shows any
//! stretch of 100 000 rows by position ([EventTable::row]) and writes the texts of those alone ([EventTable::cell]).

mod read;

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};

use crate::decode::{CellValue, Cells};
use crate::series::{Digits, LaneDigits};
use crate::time_text::{clock_time, duration};

pub use read::{TableError, read_table};

/// The most rows a table holds: a track's later events are counted ([EventTable::events]), not read.
pub const ROWS_MAX: usize = 1_000_000;
/// The most field columns a table holds: a field first seen after them is left out.
pub const FIELDS_MAX: usize = 64;

/// One column of an [EventTable].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Column {
    /// The event's start, a clock time.
    Start,
    /// From its start to its end: zero for an instant.
    Duration,
    /// From the end of the event before, in time order, to its start; negative where they overlap, none for the first.
    Gap,
    /// The `k`th field its decoder gives, in the order fields were first seen.
    Field(usize),
}

/// The order of a table's rows: by one column, up or down. Rows equal in it keep time order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sort {
    /// The column sorted by.
    pub column: Column,
    /// Largest first.
    pub descending: bool,
}

impl Sort {
    /// Time order: by start, earliest first.
    pub const TIME: Self = Self { column: Column::Start, descending: false };
}

/// A field cell as a table keeps it: 16 bytes, a text by its index among the column's texts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Missing,
    Int(i64),
    Number(f64),
    Flag(bool),
    Text(u32),
}

/// One field's column: its name, the unit of its first number, its cells by row and its texts, each kept once.
#[derive(Debug, Clone, PartialEq)]
struct Field {
    name: String,
    unit: String,
    values: Vec<Value>,
    texts: Vec<Box<str>>,
    known: BTreeMap<Box<str>, u32>,
}

impl Field {
    fn new(name: &str, rows: usize) -> Self {
        Self {
            name: name.to_owned(),
            unit: String::new(),
            values: vec![Value::Missing; rows],
            texts: Vec::new(),
            known: BTreeMap::new(),
        }
    }

    fn text(&mut self, s: &str) -> u32 {
        if let Some(&k) = self.known.get(s) {
            return k;
        }
        // a column holds at most a text per row
        let k = row_u32(self.texts.len());
        self.texts.push(s.into());
        self.known.insert(s.into(), k);
        k
    }
}

/// One row of an [EventTable]: the event it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// The event.
    pub item: ItemRef,
    /// Its start and end on the table's clock.
    pub span: TickSpan,
}

/// The name and unit over a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnHead<'a> {
    /// Its name: `start`, `peak`.
    pub name: &'a str,
    /// The unit its numbers are in; empty for none or a time, which writes its own.
    pub unit: &'a str,
}

/// The rows of one events track, a column per field, in a sort order.
#[derive(Debug, Clone, PartialEq)]
pub struct EventTable {
    run: RunId,
    track: TrackId,
    label: String,
    clock: Clock,
    /// Seconds per tick of the clock.
    per_tick: f64,
    /// By row, in time order.
    ordinals: Vec<u64>,
    starts: Vec<i64>,
    ends: Vec<i64>,
    fields: Vec<Field>,
    /// Fields first seen past [FIELDS_MAX], left out.
    fields_dropped: usize,
    /// The events of the track, rows or not.
    events: u64,
    /// Rows by position: `order[p]` is the row at position `p`.
    order: Vec<u32>,
    /// Positions by row, the inverse of `order`.
    rank: Vec<u32>,
    sort: Sort,
    digits: Digits,
}

/// Builds an [EventTable] a row at a time, in time order.
#[derive(Debug)]
pub struct EventTableBuilder {
    table: EventTable,
}

impl EventTableBuilder {
    /// An empty table of `track` labelled `label` in `run`, its ticks on `clock`.
    pub fn new(run: RunId, track: TrackId, label: &str, clock: Clock) -> Self {
        let (num, den) = clock.ticks_per_second().parts();
        #[expect(clippy::cast_precision_loss, reason = "seconds of a tick, for durations shown")]
        let per_tick = den as f64 / num as f64;
        Self {
            table: EventTable {
                run,
                track,
                label: label.to_owned(),
                clock,
                per_tick,
                ordinals: Vec::new(),
                starts: Vec::new(),
                ends: Vec::new(),
                fields: Vec::new(),
                fields_dropped: 0,
                events: 0,
                order: Vec::new(),
                rank: Vec::new(),
                sort: Sort::TIME,
                digits: Digits::DEFAULT,
            },
        }
    }

    /// Adds event `ordinal` from `start` to `end` with fields `cells`; false, adding nothing, once it holds
    /// [ROWS_MAX] rows. Events come in time order: by start, as a track holds them.
    pub fn push(&mut self, ordinal: u64, (start, end): (Tick, Tick), cells: &Cells) -> bool {
        let t = &mut self.table;
        t.events += 1;
        if t.ordinals.len() >= ROWS_MAX {
            return false;
        }
        let row = t.ordinals.len();
        t.ordinals.push(ordinal);
        t.starts.push(start.0);
        t.ends.push(end.0.max(start.0));
        for f in &mut t.fields {
            f.values.push(Value::Missing);
        }
        for c in cells.iter() {
            let k = match t.fields.iter().position(|f| f.name == c.name) {
                Some(k) => k,
                None if t.fields.len() < FIELDS_MAX => {
                    t.fields.push(Field::new(c.name, row + 1));
                    t.fields.len() - 1
                }
                None => {
                    t.fields_dropped += 1;
                    continue;
                }
            };
            let Some(f) = t.fields.get_mut(k) else { continue };
            if f.unit.is_empty() && matches!(c.value, CellValue::Number(_)) {
                c.unit.clone_into(&mut f.unit);
            }
            let value = match c.value {
                CellValue::Int(x) => Value::Int(x),
                CellValue::Number(x) => Value::Number(x),
                CellValue::Flag(b) => Value::Flag(b),
                CellValue::Text(s) => Value::Text(f.text(s)),
            };
            if let Some(v) = f.values.get_mut(row) {
                *v = value;
            }
        }
        true
    }

    /// Counts `n` events of the track not read: past the rows, or not held.
    pub fn skipped(&mut self, n: u64) {
        self.table.events += n;
    }

    /// The table, in time order.
    pub fn finish(self) -> EventTable {
        let mut t = self.table;
        // rows stay under ROWS_MAX, which fits a u32
        t.order = (0..row_u32(t.ordinals.len())).collect();
        t.rank.clone_from(&t.order);
        t
    }
}

impl EventTable {
    /// The run of its track.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// Its track.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// Its track's label.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The clock its ticks count.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Its rows.
    pub fn len(&self) -> usize {
        self.ordinals.len()
    }

    /// Whether it has no rows.
    pub fn is_empty(&self) -> bool {
        self.ordinals.is_empty()
    }

    /// The events of the track when it was read, rows or not: more than [Self::len] past [ROWS_MAX] or where items
    /// were not held.
    pub fn events(&self) -> u64 {
        self.events
    }

    /// Fields first seen past [FIELDS_MAX], left out.
    pub fn fields_dropped(&self) -> usize {
        self.fields_dropped
    }

    /// Its columns, left to right: start, duration, gap, then each field.
    pub fn columns(&self) -> impl ExactSizeIterator<Item = Column> + '_ {
        (0..3 + self.fields.len()).map(|k| match k {
            0 => Column::Start,
            1 => Column::Duration,
            2 => Column::Gap,
            k => Column::Field(k - 3),
        })
    }

    /// The name and unit over `column`; None for a field it does not have.
    pub fn head(&self, column: Column) -> Option<ColumnHead<'_>> {
        let plain = |name| Some(ColumnHead { name, unit: "" });
        match column {
            Column::Start => plain("start"),
            Column::Duration => plain("duration"),
            Column::Gap => plain("gap"),
            Column::Field(k) => self.fields.get(k).map(|f| ColumnHead { name: &f.name, unit: &f.unit }),
        }
    }

    /// The column of the field named `name`.
    pub fn field(&self, name: &str) -> Option<Column> {
        self.fields.iter().position(|f| f.name == name).map(Column::Field)
    }

    /// Whether `column` holds numbers or times, written aligned to the right: every cell of it that is not missing.
    pub fn numeric(&self, column: Column) -> bool {
        match column {
            Column::Start | Column::Duration | Column::Gap => true,
            Column::Field(k) => self
                .fields
                .get(k)
                .is_some_and(|f| f.values.iter().all(|v| matches!(v, Value::Missing | Value::Int(_) | Value::Number(_)))),
        }
    }

    /// The order its rows are in.
    pub fn sort(&self) -> Sort {
        self.sort
    }

    /// Puts its rows in order `sort`: rows equal in its column, and missing cells, which go last either way, keep time
    /// order. A field column it does not have leaves the order as it is.
    pub fn sort_by(&mut self, sort: Sort) {
        if let Column::Field(k) = sort.column
            && k >= self.fields.len()
        {
            return;
        }
        self.sort = sort;
        let mut order = std::mem::take(&mut self.order);
        order.sort_unstable_by(|&a, &b| self.compare(sort, a as usize, b as usize).then(a.cmp(&b)));
        for (p, &r) in order.iter().enumerate() {
            if let Some(k) = self.rank.get_mut(r as usize) {
                *k = row_u32(p);
            }
        }
        self.order = order;
    }

    /// Sorts by `column`: the column it is sorted by turns the other way, another sorts up.
    pub fn toggle(&mut self, column: Column) {
        let descending = self.sort.column == column && !self.sort.descending;
        self.sort_by(Sort { column, descending });
    }

    /// Rows `a` and `b` in `sort`, a missing cell after any other either way.
    fn compare(&self, sort: Sort, a: usize, b: usize) -> Ordering {
        let key = |r| self.key(sort.column, r);
        match (key(a), key(b)) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(x), Some(y)) => {
                let o = x.cmp(&y);
                if sort.descending { o.reverse() } else { o }
            }
        }
    }

    /// What row `r` sorts by in `column`; None for a missing cell.
    fn key(&self, column: Column, r: usize) -> Option<Key<'_>> {
        match column {
            Column::Start => self.starts.get(r).map(|&s| Key::Int(i128::from(s))),
            Column::Duration => self.duration_ticks(r).map(|d| Key::Int(i128::from(d))),
            Column::Gap => self.gap_ticks(r).map(|g| Key::Int(i128::from(g))),
            Column::Field(k) => {
                let f = self.fields.get(k)?;
                match *f.values.get(r)? {
                    Value::Missing => None,
                    Value::Int(x) => Some(Key::Int(i128::from(x))),
                    Value::Number(x) => Some(Key::Number(x)),
                    Value::Flag(b) => Some(Key::Flag(b)),
                    Value::Text(t) => f.texts.get(t as usize).map(|s| Key::Text(s)),
                }
            }
        }
    }

    fn duration_ticks(&self, r: usize) -> Option<i64> {
        Some(self.ends.get(r)?.saturating_sub(*self.starts.get(r)?))
    }

    /// From the end of the row before `r`, in time order, to its start.
    fn gap_ticks(&self, r: usize) -> Option<i64> {
        let before = self.ends.get(r.checked_sub(1)?)?;
        Some(self.starts.get(r)?.saturating_sub(*before))
    }

    /// The row at `position` in the sort order.
    pub fn row(&self, position: usize) -> Option<Row> {
        let r = *self.order.get(position)? as usize;
        let span = TickSpan::new(Tick(*self.starts.get(r)?), Tick(*self.ends.get(r)?))?;
        Some(Row {
            item: ItemRef {
                run: self.run,
                track: self.track,
                ordinal: *self.ordinals.get(r)?,
            },
            span,
        })
    }

    /// The position of event `item` in the sort order; None when it is not a row of this table.
    pub fn position_of(&self, item: &ItemRef) -> Option<usize> {
        if item.run != self.run || item.track != self.track {
            return None;
        }
        let r = self.ordinals.binary_search(&item.ordinal).ok()?;
        self.rank.get(r).map(|&p| p as usize)
    }

    /// The number in `column` of the row at `position`: a field's integer or number, a time column's seconds; None
    /// for a missing cell, a flag or a text.
    pub fn number(&self, position: usize, column: Column) -> Option<f64> {
        let r = *self.order.get(position)? as usize;
        #[expect(clippy::cast_precision_loss, reason = "a value to compare or show")]
        let secs = |t: i64| t as f64 * self.per_tick;
        match self.key(column, r)? {
            Key::Int(x) if matches!(column, Column::Field(_)) =>
            {
                #[expect(clippy::cast_precision_loss, reason = "a value to compare or show")]
                Some(x as f64)
            }
            Key::Int(x) => Some(secs(i64::try_from(x).ok()?)),
            Key::Number(x) => Some(x),
            Key::Flag(_) | Key::Text(_) => None,
        }
    }

    /// Writes the cell in `column` of the row at `position` into `out`, cleared: a start as a clock time, a duration
    /// and a gap as durations, a number to the table's digits with its unit; empty for a missing cell.
    pub fn cell(&self, position: usize, column: Column, out: &mut String) {
        out.clear();
        let Some(r) = self.order.get(position).map(|&r| r as usize) else {
            return;
        };
        // a String takes every write
        let _infallible = match column {
            Column::Start => match self.starts.get(r) {
                Some(&s) => write!(out, "{}", clock_time(&self.clock, Tick(s), None)),
                None => Ok(()),
            },
            Column::Duration => self.write_duration(self.duration_ticks(r), out),
            Column::Gap => self.write_duration(self.gap_ticks(r), out),
            Column::Field(k) => self.write_field(k, r, out),
        };
    }

    fn write_duration(&self, ticks: Option<i64>, out: &mut String) -> fmt::Result {
        let Some(t) = ticks else { return Ok(()) };
        if t == 0 {
            return out.write_str("0 s");
        }
        #[expect(clippy::cast_precision_loss, reason = "a duration shown")]
        let s = t as f64 * self.per_tick;
        write!(out, "{}", duration(FloatSecs::of(s)))
    }

    fn write_field(&self, k: usize, r: usize, out: &mut String) -> fmt::Result {
        let Some(f) = self.fields.get(k) else { return Ok(()) };
        let digits = self.digits.readout();
        match f.values.get(r) {
            None | Some(Value::Missing) => Ok(()),
            Some(Value::Int(x)) => write!(out, "{x}"),
            Some(Value::Number(x)) => {
                let unit = f.unit.as_str();
                write!(out, "{}", LaneDigits::of_value(*x, digits, unit).value_shown(*x, unit))
            }
            Some(Value::Flag(b)) => write!(out, "{}", if *b { "yes" } else { "no" }),
            Some(Value::Text(t)) => out.write_str(f.texts.get(*t as usize).map_or("", |s| s)),
        }
    }
}

/// Row or position `r`, under [ROWS_MAX], as a u32.
fn row_u32(r: usize) -> u32 {
    const { assert!(ROWS_MAX < u32::MAX as usize) };
    #[expect(clippy::cast_possible_truncation, reason = "rows stay under ROWS_MAX, which fits a u32")]
    let r = r as u32;
    r
}

/// What a row sorts by in one column: integers and ticks exact, numbers by their total order (NaN after every other),
/// then flags, then texts, where a column holds several kinds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Key<'a> {
    Int(i128),
    Number(f64),
    Flag(bool),
    Text(&'a str),
}

impl Key<'_> {
    fn rank(&self) -> u8 {
        match self {
            Self::Int(_) | Self::Number(_) => 0,
            Self::Flag(_) => 1,
            Self::Text(_) => 2,
        }
    }

    fn cmp(&self, other: &Self) -> Ordering {
        match (*self, *other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(&b),
            #[expect(clippy::cast_precision_loss, reason = "an integer against a float compares as floats")]
            (Self::Int(a), Self::Number(b)) => (a as f64).total_cmp(&b),
            #[expect(clippy::cast_precision_loss, reason = "an integer against a float compares as floats")]
            (Self::Number(a), Self::Int(b)) => a.total_cmp(&(b as f64)),
            (Self::Number(a), Self::Number(b)) => a.total_cmp(&b),
            (Self::Flag(a), Self::Flag(b)) => a.cmp(&b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (a, b) => a.rank().cmp(&b.rank()),
        }
    }
}
