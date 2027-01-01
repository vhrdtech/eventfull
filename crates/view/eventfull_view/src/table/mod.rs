//! The instance table's model (AX-1): one row per event of an events track, its start, duration, gap to the event
//! before and each field its decoder gives ([Cells]) as a column, sorted by any column.
//!
//! It works on any events track: bursts, decoded protocol frames, GPIO edges, log lines. A decoder that gives no cells
//! leaves one text column, the item's longest label. [read_table] reads a run's track through its decoder;
//! [EventTableBuilder] builds a table from rows a host has at hand. The view that draws it, its pointer and its link to
//! the timeline through a [ViewContext](crate::ViewContext) is `eventfull_table`.
//!
//! A table holds every row in time order in a few columns of numbers, about 20 bytes a row and 16 a field cell, so a
//! frame shows any stretch of 100 000 rows by index ([EventTable::row]) and writes the texts of those alone
//! ([EventTable::cell]). [EventTable::sorted] gives the rows' order by any column.

mod form;
mod read;

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};

use crate::decode::{CellValue, Cells};
use crate::series::Digits;
use crate::time_text::{clock_time, duration_on};
use crate::{FIT_MARGIN_DEFAULT, LateLeft, Window};
use form::Form;

pub use read::{TableError, read_table};

/// The most rows a table holds: a track's later events are counted ([EventTable::events]), not read.
pub const ROWS_MAX: usize = 1_000_000;
/// The most field columns a table holds: a field first seen after them is left out.
pub const FIELDS_MAX: usize = 64;
/// The most bytes of values in full ([EventTable::whole]) a table holds; later ones are counted as cut.
pub const WHOLE_BYTES_MAX: usize = 256 << 20;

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

/// An order of a table's rows: by one column, up or down. Rows equal in it keep time order.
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

/// One field's column in one unit: its name, the unit of its numbers, its cells by row and its texts, each kept once.
#[derive(Debug, Clone, PartialEq)]
struct Field {
    /// The name its decoder gives.
    name: String,
    /// The name over the column: with the unit where an earlier column has the name in another one.
    label: String,
    /// The unit of its numbers; None before the first number.
    unit: Option<String>,
    /// The values in full by row, as indices of `texts`, where a cell rounds or cuts its value.
    whole: BTreeMap<u32, u32>,
    /// What it measures, in words; empty for not described.
    about: String,
    values: Vec<Value>,
    texts: Vec<Box<str>>,
    known: BTreeMap<Box<str>, u32>,
    /// How its numbers are written, set once every row is in.
    form: Form,
}

impl Field {
    fn new(name: &str, rows: usize) -> Self {
        Self {
            name: name.to_owned(),
            label: name.to_owned(),
            unit: None,
            whole: BTreeMap::new(),
            about: String::new(),
            values: vec![Value::Missing; rows],
            texts: Vec::new(),
            known: BTreeMap::new(),
            form: Form::EMPTY,
        }
    }

    fn unit(&self) -> &str {
        self.unit.as_deref().unwrap_or_default()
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

/// The name and unit over a column, and what it measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnHead<'a> {
    /// Its name: `start`, `peak`.
    pub name: &'a str,
    /// The unit its numbers are in; empty for none or a time, which writes its own.
    pub unit: &'a str,
    /// What it measures, in plain words; empty for a field its decoder does not describe.
    pub about: &'a str,
}

/// The rows of one events track in time order, a column per field.
#[derive(Debug, Clone, PartialEq)]
pub struct EventTable {
    run: RunId,
    track: TrackId,
    label: String,
    clock: Clock,
    /// Seconds per tick of the clock.
    per_tick: Option<f64>,
    /// By row, in time order: the event's number in its run.
    ordinals: Vec<u64>,
    /// The rows of late events, and the backfill run that holds each.
    late: BTreeMap<u32, RunId>,
    /// Those rows by event; empty as [Self::own_rows] without late ones.
    late_rows: BTreeMap<(RunId, u64), u32>,
    /// The rows of the run's own events, ascending.
    own_rows: Vec<u32>,
    /// Late events of the track that are no rows, and why.
    late_left: Option<LateLeft>,
    starts: Vec<i64>,
    ends: Vec<i64>,
    fields: Vec<Field>,
    /// Fields first seen past [FIELDS_MAX], left out.
    fields_dropped: usize,
    /// The bytes of the values in full kept so far.
    whole_bytes: usize,
    /// Cells whose value is not held in full.
    cells_cut: usize,
    /// The events of the track, rows or not.
    events: u64,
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
        #[expect(clippy::cast_precision_loss, reason = "seconds of a tick, for durations shown")]
        let per_tick = clock.ticks_per_second().map(|rate| {
            let (num, den) = rate.parts();
            den as f64 / num as f64
        });
        Self {
            table: EventTable {
                run,
                track,
                label: label.to_owned(),
                clock,
                per_tick,
                ordinals: Vec::new(),
                late: BTreeMap::new(),
                late_rows: BTreeMap::new(),
                own_rows: Vec::new(),
                late_left: None,
                starts: Vec::new(),
                ends: Vec::new(),
                fields: Vec::new(),
                fields_dropped: 0,
                whole_bytes: 0,
                cells_cut: 0,
                events: 0,
                digits: Digits::DEFAULT,
            },
        }
    }

    /// Adds event `ordinal` from `start` to `end` with fields `cells`; false, adding nothing, once it holds
    /// [ROWS_MAX] rows. Events come in time order: by start, as a track holds them.
    pub fn push(&mut self, ordinal: u64, span: (Tick, Tick), cells: &Cells) -> bool {
        self.push_item((self.table.run, ordinal), span, cells)
    }

    /// Adds event `ordinal` of `run`, the table's or one of its backfill runs for an event that came late, as
    /// [Self::push] does.
    pub fn push_item(&mut self, (run, ordinal): (RunId, u64), (start, end): (Tick, Tick), cells: &Cells) -> bool {
        let t = &mut self.table;
        t.events += 1;
        if t.ordinals.len() >= ROWS_MAX {
            return false;
        }
        let row = t.ordinals.len();
        t.ordinals.push(ordinal);
        if run != t.run {
            t.late.insert(row_u32(row), run);
            t.late_rows.insert((run, ordinal), row_u32(row));
        }
        t.starts.push(start.0);
        t.ends.push(end.0.max(start.0));
        for f in &mut t.fields {
            f.values.push(Value::Missing);
        }
        t.fields_dropped += cells.dropped();
        for c in cells.iter() {
            // a number goes to the column of its name in its unit: one column never mixes units
            let measured = matches!(c.value, CellValue::Int(_) | CellValue::Number(_));
            let fits = |f: &Field| f.name == c.name && (!measured || f.unit.as_deref().is_none_or(|u| u == c.unit));
            let k = match t.fields.iter().position(fits) {
                Some(k) => k,
                None if t.fields.len() < FIELDS_MAX => {
                    let mut field = Field::new(c.name, row + 1);
                    if t.fields.iter().any(|f| f.name == c.name) {
                        let unit = if c.unit.is_empty() { "no unit" } else { c.unit };
                        field.label = format!("{} ({unit})", c.name);
                    }
                    t.fields.push(field);
                    t.fields.len() - 1
                }
                None => {
                    t.fields_dropped += 1;
                    continue;
                }
            };
            let Some(f) = t.fields.get_mut(k) else { continue };
            if measured && f.unit.is_none() {
                f.unit = Some(c.unit.to_owned());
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
            let mut cut = c.cut;
            if let Some(whole) = c.whole {
                if t.whole_bytes.saturating_add(whole.len()) <= WHOLE_BYTES_MAX {
                    t.whole_bytes += whole.len();
                    let text = f.text(whole);
                    f.whole.insert(row_u32(row), text);
                } else {
                    cut = true;
                }
            }
            t.cells_cut += usize::from(cut);
        }
        true
    }

    /// Counts `n` events of the track not read: past the rows, or not held.
    pub fn skipped(&mut self, n: u64) {
        self.table.events += n;
    }

    /// Says which late events of the track are no rows, and why.
    pub fn late_left(&mut self, left: Option<LateLeft>) {
        self.table.late_left = left;
    }

    /// Says what each field measures: `about` of its name, a [Decoder::about](crate::decode::Decoder::about).
    pub fn describe<'d>(&mut self, about: impl Fn(&str) -> Option<&'d str>) {
        for f in &mut self.table.fields {
            about(&f.name).unwrap_or_default().clone_into(&mut f.about);
        }
    }

    /// The table.
    pub fn finish(self) -> EventTable {
        let mut table = self.table;
        let digits = table.digits.readout();
        for f in &mut table.fields {
            f.form = Form::of(&f.values, f.unit.as_deref().unwrap_or_default(), digits);
        }
        if !table.late.is_empty() {
            table.own_rows = (0..row_u32(table.ordinals.len())).filter(|r| !table.late.contains_key(r)).collect();
        }
        table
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

    /// Late events of the track that are no rows, and why: [Self::events] does not count them. None where every late
    /// event is one.
    pub fn late_left(&self) -> Option<LateLeft> {
        self.late_left
    }

    /// Fields first seen past [FIELDS_MAX], left out.
    pub fn fields_dropped(&self) -> usize {
        self.fields_dropped
    }

    /// Cells whose value is not held in full, cut at [WHOLE_CHARS_MAX](crate::decode::WHOLE_CHARS_MAX) or past
    /// [WHOLE_BYTES_MAX].
    pub fn cells_cut(&self) -> usize {
        self.cells_cut
    }

    /// The value in `column` of row `r` in full, where [Self::value] rounds or cuts it; None where it does not.
    pub fn whole(&self, r: usize, column: Column) -> Option<&str> {
        let Column::Field(k) = column else { return None };
        let f = self.fields.get(k)?;
        let text = f.whole.get(&u32::try_from(r).ok()?)?;
        f.texts.get(*text as usize).map(|s| &**s)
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
        let time = |name, about| Some(ColumnHead { name, unit: "", about });
        match column {
            Column::Start => time(
                "start",
                "When the event starts, on the timeline's clock: hours:minutes:seconds, with the date where the clock has one.",
            ),
            Column::Duration => time("duration", "How long the event lasts: from its start to its end. 0 s for an instant."),
            Column::Gap => time(
                "gap",
                "How long it was quiet before the event: from the end of the event before to this one's start. Negative \
                 where the two overlap, empty for the first.",
            ),
            Column::Field(k) => self.fields.get(k).map(|f| ColumnHead { name: &f.label, unit: f.unit(), about: &f.about }),
        }
    }

    /// The column of the field named `name`.
    pub fn field(&self, name: &str) -> Option<Column> {
        self.fields.iter().position(|f| f.label == name).map(Column::Field)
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

    /// Its rows, by index, in order `sort`: rows equal in its column, and missing cells, which go last either way, keep
    /// time order. None for a field column it does not have.
    pub fn sorted(&self, sort: Sort) -> Option<Vec<usize>> {
        if let Column::Field(k) = sort.column
            && k >= self.fields.len()
        {
            return None;
        }
        let mut order: Vec<usize> = (0..self.len()).collect();
        order.sort_by(|&a, &b| self.compare(sort, a, b));
        Some(order)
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

    /// Row `r`, in time order.
    pub fn row(&self, r: usize) -> Option<Row> {
        let span = TickSpan::new(Tick(*self.starts.get(r)?), Tick(*self.ends.get(r)?))?;
        Some(Row {
            item: ItemRef {
                run: u32::try_from(r).ok().and_then(|r| self.late.get(&r)).copied().unwrap_or(self.run),
                track: self.track,
                ordinal: *self.ordinals.get(r)?,
            },
            span,
        })
    }

    /// The row of event `item`; None when it is not a row of this table.
    pub fn index_of(&self, item: &ItemRef) -> Option<usize> {
        if item.track != self.track {
            return None;
        }
        if item.run != self.run {
            return self.late_rows.get(&(item.run, item.ordinal)).map(|&r| r as usize);
        }
        if self.late.is_empty() {
            return self.ordinals.binary_search(&item.ordinal).ok();
        }
        let ordinal = |r: &u32| self.ordinals.get(*r as usize).copied().unwrap_or(u64::MAX);
        let at = self.own_rows.binary_search_by_key(&item.ordinal, ordinal).ok()?;
        self.own_rows.get(at).map(|&r| r as usize)
    }

    /// The value in `column` of row `r`: a time column's seconds as a number, a field's cell as its decoder gave it;
    /// None for a missing cell, and for a time on a clock that counts places.
    pub fn value(&self, r: usize, column: Column) -> Option<CellValue<'_>> {
        #[expect(clippy::cast_precision_loss, reason = "a value to show or export")]
        let secs = |t: i64| self.per_tick.map(|s| CellValue::Number(t as f64 * s));
        match column {
            Column::Start => self.starts.get(r).and_then(|&s| secs(s)),
            Column::Duration => self.duration_ticks(r).and_then(secs),
            Column::Gap => self.gap_ticks(r).and_then(secs),
            Column::Field(k) => {
                let f = self.fields.get(k)?;
                match *f.values.get(r)? {
                    Value::Missing => None,
                    Value::Int(x) => Some(CellValue::Int(x)),
                    Value::Number(x) => Some(CellValue::Number(x)),
                    Value::Flag(b) => Some(CellValue::Flag(b)),
                    Value::Text(t) => f.texts.get(t as usize).map(|s| CellValue::Text(s)),
                }
            }
        }
    }

    /// Writes the cell in `column` of row `r` into `out`, cleared: a start as a clock time, a duration and a gap as
    /// durations, a number to the table's digits with its unit; empty for a missing cell. The numbers of a field share a
    /// prefix and a width, spaces filling it, so their decimal marks stand under each other in a font of one width; a
    /// `~` stands before a rounded one.
    pub fn cell(&self, r: usize, column: Column, out: &mut String) {
        out.clear();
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
        write!(out, "{}", duration_on(&self.clock, i128::from(t)))
    }

    fn write_field(&self, k: usize, r: usize, out: &mut String) -> fmt::Result {
        let Some(f) = self.fields.get(k) else { return Ok(()) };
        match f.values.get(r) {
            None | Some(Value::Missing) => Ok(()),
            Some(Value::Int(x)) => f.form.write_int(*x, out),
            Some(Value::Number(x)) => f.form.write_number(*x, f.unit(), out),
            Some(Value::Flag(b)) => write!(out, "{}", if *b { "yes" } else { "no" }),
            Some(Value::Text(t)) => out.write_str(f.texts.get(*t as usize).map_or("", |s| s)),
        }
    }
}

/// Index `r`, under [ROWS_MAX], as a u32.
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

/// The window a double-click on a row zooms to.
///
/// It shows `span` of `clock` with [FIT_MARGIN_DEFAULT] of it on either side, an instant centred in `current` at its
/// zoom; None for an instant without a window, or a span the window cannot hold.
pub fn zoom_window(clock: &Clock, span: TickSpan, current: Option<Window>) -> Option<Window> {
    if span.is_instant() {
        let w = current?;
        return w.centred(w.offset_of(clock, span.start()).ok()?).ok();
    }
    let w = Window::of_ticks(clock, span).ok()?;
    let margin = w.span() * FIT_MARGIN_DEFAULT;
    Window::new(w.anchor(), FloatSecs::of(0.0) - margin, w.span() + margin * 2.0).ok()
}
