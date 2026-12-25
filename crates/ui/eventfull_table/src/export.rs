//! The table as shown, as a source of an export: its columns in the view's order without the skipped ones, its rows in
//! the view's sort and filter (AX-42).
//!
//! Times are the rows' own ticks: a start and an end column, and a duration and a gap as exact fractions of a second.
//! A field of numbers keeps its type; any other field is written as text, in full where the screen rounds or cuts it.
//! A field named as another column is renamed.

use std::collections::HashSet;
use std::fmt::Write as _;

use egui_tabular::TableModel as _;
use eventfull_export_host::api::{Clock, ColumnOwned, DataOwned, Kind, LossKind, LossOwned, Place, Ratio, Role, ShapeOwned, TrackOwned};
use eventfull_export_host::{Cell, Rows, Source, SourceError};
use eventfull_time::ClockOrigin;
use eventfull_view::decode::CellValue;
use eventfull_view::table::{Column, EventTable};

use crate::EventTableView;

/// The largest integer up to which every one is a double-precision number.
const DOUBLE_EXACT_MAX: u64 = 1 << 53;

impl EventTableView {
    /// The table as shown, to export: the columns and rows of the last frame, so none before this table's first one.
    ///
    /// `wall_zero` is the nanoseconds from the Unix epoch to tick 0 of the table's clock, where the host knows it; a clock
    /// that counts from the Unix epoch needs none. None without a table shown.
    pub fn export_source(&self, wall_zero: Option<i64>) -> Option<impl Source + use<>> {
        // before its first frame the view still holds the rows and columns of the table before
        let rows = self.rows.as_ref().filter(|_| self.drawn)?;
        let columns: Vec<Column> = self
            .view
            .visible_columns()
            .iter()
            .filter(|&&uid| !rows.column(uid).is_some_and(|c| c.is_skipped))
            .filter_map(|&uid| rows.column_of(uid))
            .collect();
        Some(Self::source_of(rows.table().clone(), &columns, self.order(), wall_zero))
    }

    /// The `columns` and `rows` of `table` to export, in the order given; rows by index in time order. A column the table
    /// does not have is left out. `wall_zero` as for [Self::export_source].
    pub fn source_of(table: EventTable, columns: &[Column], rows: Vec<usize>, wall_zero: Option<i64>) -> impl Source + use<> {
        TableSource::new(table, columns, rows, wall_zero)
    }
}

/// What one column of the export holds.
#[derive(Debug, Clone, Copy)]
enum Part {
    Start,
    End,
    Duration,
    Gap,
    Int(Column),
    Float(Column),
    Text(Column),
}

struct TableSource {
    table: EventTable,
    track: TrackOwned,
    parts: Vec<Part>,
    rows: Vec<usize>,
    /// Whether a column has another name than in the table.
    renamed: bool,
    /// The first of `rows` not given yet.
    next: usize,
}

impl TableSource {
    fn new(table: EventTable, columns: &[Column], rows: Vec<usize>, wall_zero: Option<i64>) -> Self {
        // times on a clock that counts places are left empty, so the unit of their column does not matter
        let (num, den) = table.clock().ticks_per_second().map_or((1, 1), |rate| rate.parts());
        let epoch = (table.clock().origin() == ClockOrigin::UnixEpoch).then_some(0);
        // an epoch clock's relative times count from its first event, not from 1970, where a double has no nanoseconds
        let start = epoch.and_then(|_| table.row(0)).map_or(0, |r| r.span.start().0);
        let mut parts = Vec::new();
        let mut owned = Vec::new();
        for &column in columns {
            describe(&table, column, &rows, num, &mut parts, &mut owned);
        }
        let renamed = unique_names(&parts, &mut owned);
        let track = TrackOwned {
            name: table.label().to_owned(),
            source: String::new(),
            clock: Clock {
                ticks_per_second: Ratio { num, den },
                start,
                wall_zero: wall_zero.or(epoch),
            },
            facts: Vec::new(),
            shape: ShapeOwned::Table { columns: owned, rows: Some(rows.len() as u64) },
        };
        Self { table, track, parts, rows, renamed, next: 0 }
    }

    /// The cells of row `r`; `texts` holds those written as text.
    fn row<'a>(&'a self, r: usize, texts: &'a mut [String]) -> Result<Vec<Cell<'a>>, SourceError> {
        let row = self.table.row(r).ok_or_else(|| format!("row {r} is not in the table"))?;
        for (part, text) in self.parts.iter().zip(texts.iter_mut()) {
            if let Part::Text(column) = *part {
                write_text(&self.table, r, column, text)?;
            }
        }
        let (start, end) = (row.span.start().0, row.span.end().0);
        let rate = self.table.clock().ticks_per_second().map(|rate| rate.parts());
        let seconds = |ticks: i128| -> Result<Cell<'a>, SourceError> {
            let Some((num, den)) = rate else { return Ok(Cell::Empty) };
            let ticks = ticks
                .checked_mul(den.into())
                .ok_or_else(|| format!("a time of row {r} is too long for the clock's rate to write exactly"))?;
            Ok(Cell::Ratio { num: ticks, den: num })
        };
        let cells = self.parts.iter().zip(texts.iter()).map(|(part, text)| -> Result<Cell<'a>, SourceError> {
            Ok(match *part {
                Part::Start => Cell::Time(start),
                Part::End => Cell::Time(end),
                Part::Duration => seconds(i128::from(end) - i128::from(start))?,
                Part::Gap => {
                    let before = r.checked_sub(1).and_then(|b| self.table.row(b));
                    match before {
                        Some(b) => seconds(i128::from(start) - i128::from(b.span.end().0))?,
                        None => Cell::Empty,
                    }
                }
                Part::Int(column) => match self.table.value(r, column) {
                    Some(CellValue::Int(x)) => Cell::Int(x.into()),
                    _ => Cell::Empty,
                },
                Part::Float(column) => match self.table.value(r, column) {
                    Some(CellValue::Number(x)) => Cell::F64(x),
                    #[expect(clippy::cast_precision_loss, reason = "a column of floats has no integer past what one holds")]
                    Some(CellValue::Int(x)) => Cell::F64(x as f64),
                    _ => Cell::Empty,
                },
                Part::Text(column) => match self.table.value(r, column) {
                    Some(_) => Cell::Text(text),
                    None => Cell::Empty,
                },
            })
        });
        cells.collect()
    }
}

impl Source for TableSource {
    fn track(&self) -> &TrackOwned {
        &self.track
    }

    fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
        let ShapeOwned::Table { columns, .. } = &self.track.shape else {
            return Err("the track is no table".into());
        };
        let mut block = Rows::new(columns);
        let mut texts = vec![String::new(); self.parts.len()];
        let mut next = self.next;
        while !block.is_full() {
            let Some(&r) = self.rows.get(next) else { break };
            block.push(&self.row(r, &mut texts)?)?;
            next += 1;
        }
        self.next = next;
        Ok(block.take())
    }

    fn losses(&self) -> Vec<LossOwned> {
        let mut losses = Vec::new();
        let (held, events) = (self.table.len(), self.table.events());
        if events > held as u64 {
            losses.push(LossOwned {
                place: Place::Track(0),
                kind: LossKind::Cut,
                text: format!("The table holds {held} of {events} events."),
            });
        }
        let dropped = self.table.fields_dropped();
        if dropped > 0 {
            losses.push(LossOwned {
                place: Place::Track(0),
                kind: LossKind::NotHeld,
                text: format!("The table holds no column for {dropped} values of further fields."),
            });
        }
        let cut = self.table.cells_cut();
        if cut > 0 {
            losses.push(LossOwned {
                place: Place::Track(0),
                kind: LossKind::Cut,
                text: format!("The table holds {cut} long values cut short."),
            });
        }
        if self.renamed {
            losses.push(LossOwned {
                place: Place::Track(0),
                kind: LossKind::Renamed,
                text: "A field named as another column is renamed.".to_owned(),
            });
        }
        losses
    }
}

/// Gives each field's column a name no other column has, the time columns keeping theirs; true where one changed.
fn unique_names(parts: &[Part], columns: &mut [ColumnOwned]) -> bool {
    let time = |p: &Part| matches!(p, Part::Start | Part::End | Part::Duration | Part::Gap);
    let mut taken: HashSet<String> = parts.iter().zip(columns.iter()).filter(|(p, _)| time(p)).map(|(_, c)| c.name.clone()).collect();
    let all: HashSet<String> = columns.iter().map(|c| c.name.clone()).collect();
    let mut renamed = false;
    for (_, column) in parts.iter().zip(columns.iter_mut()).filter(|(p, _)| !time(p)) {
        if !taken.insert(column.name.clone()) {
            let mut n = 2u32;
            let mut name = format!("{} {n}", column.name);
            while all.contains(&name) || taken.contains(&name) {
                n += 1;
                name = format!("{} {n}", column.name);
            }
            taken.insert(name.clone());
            column.name = name;
            renamed = true;
        }
    }
    renamed
}

/// Adds what `column` of `table` becomes in an export of `rows`: a part and its head; nothing for a column it does not
/// have. `ticks` is the clock's ticks per second, the numerator of its rate.
fn describe(table: &EventTable, column: Column, rows: &[usize], ticks: u64, parts: &mut Vec<Part>, columns: &mut Vec<ColumnOwned>) {
    let Some(head) = table.head(column) else { return };
    let mut add = |part, name: &str, unit: &str, description: &str, role, kind| {
        parts.push(part);
        columns.push(ColumnOwned {
            name: name.to_owned(),
            unit: unit.to_owned(),
            description: description.to_owned(),
            role,
            kind,
        });
    };
    let seconds = Kind::Ratio { den: ticks };
    match column {
        Column::Start => add(Part::Start, head.name, "", head.about, Role::Start, Kind::Time),
        // the end holds what the duration says, and a format with a time axis takes it
        Column::Duration => {
            add(Part::End, "end", "", "When the event ends, on the timeline's clock.", Role::End, Kind::Time);
            add(Part::Duration, head.name, "s", head.about, Role::Value, seconds);
        }
        Column::Gap => add(Part::Gap, head.name, "s", head.about, Role::Value, seconds),
        Column::Field(_) => {
            let (part, kind) = field(table, column, rows);
            add(part, head.name, head.unit, head.about, Role::Value, kind);
        }
    }
}

/// The type of a field's column over `rows`: integers from the smallest to the largest of them, numbers, or text where
/// its cells are anything else, where the table rounds or cuts one, or where an integer among floats is too large.
fn field(table: &EventTable, column: Column, rows: &[usize]) -> (Part, Kind) {
    let (mut float, mut large) = (false, false);
    let mut ints: Option<(i64, i64)> = None;
    for &r in rows {
        if table.whole(r, column).is_some() {
            return (Part::Text(column), Kind::Text { chars_max: None });
        }
        match table.value(r, column) {
            None => {}
            Some(CellValue::Int(x)) => {
                ints = Some(ints.map_or((x, x), |(a, b)| (a.min(x), b.max(x))));
                large |= x.unsigned_abs() > DOUBLE_EXACT_MAX;
            }
            Some(CellValue::Number(_)) => float = true,
            Some(CellValue::Flag(_) | CellValue::Text(_)) => return (Part::Text(column), Kind::Text { chars_max: None }),
        }
    }
    match (ints, float) {
        (Some((min, max)), false) => (Part::Int(column), Kind::Int { min: min.into(), max: max.into() }),
        (_, true) if !large => (Part::Float(column), Kind::F64),
        _ => (Part::Text(column), Kind::Text { chars_max: None }),
    }
}

/// Writes the text of a cell of a text column into `out`: a number in full, anything else as the table shows it.
fn write_text(table: &EventTable, r: usize, column: Column, out: &mut String) -> Result<(), SourceError> {
    out.clear();
    if let Some(whole) = table.whole(r, column) {
        out.push_str(whole);
        return Ok(());
    }
    match table.value(r, column) {
        Some(CellValue::Int(x)) => write!(out, "{x}")?,
        Some(CellValue::Number(x)) => write!(out, "{x}")?,
        _ => table.cell(r, column, out),
    }
    Ok(())
}
