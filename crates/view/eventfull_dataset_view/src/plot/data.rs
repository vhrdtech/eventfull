//! What a plot needs of its tables, read and reduced.

use std::num::NonZeroU32;

use eventfull_dataset::{ColumnFacts, ColumnIndex, Columns, Page, RowCount, RowIndex, TableSource, Unit, Values};

use super::range::{self, AcrossColumn, Shown};
use super::spec::check_range;
use super::{Across, PlotSpec, Side};
use crate::{ValueRange, ViewError};

/// A table to draw, with the name a legend gives it.
#[derive(Clone, Copy)]
pub struct Table<'a> {
    /// Its name, or what sets it apart from the others: `85 °C`.
    pub name: &'a str,
    /// Its rows.
    pub source: &'a dyn TableSource,
}

/// What a plot needs of its tables: the rows that show each peak and gap at its width, and what each column holds.
#[derive(Debug, Clone, PartialEq)]
pub struct PlotData {
    /// The tables in the order given
    pub(super) tables: Vec<TableData>,
    /// The name and the unit of what lies across; both empty for the rows
    pub(super) across: (String, Unit),
    /// The units of the axes at the left and the right
    pub(super) units: [Unit; 2],
    /// What it was read for: what lies across, and each curve's column and side
    read_for: (Across, Vec<(String, Side)>),
    /// The range of the axis across that was read; None for all
    range: Option<ValueRange>,
}

/// What a plot needs of one table: its rows as they were read, for a painter that places them itself.
#[derive(Debug, Clone, PartialEq)]
pub struct TableData {
    pub(super) name: String,
    /// The rows read, and how many the table had
    pub(super) rows: Vec<RowIndex>,
    /// The places among them, rising, where a line begins anew
    pub(super) starts: Vec<usize>,
    pub(super) count: RowCount,
    /// What lies across, per row read, in the unit of the axis
    pub(super) across: Vec<f64>,
    pub(super) across_facts: ColumnFacts,
    pub(super) curves: Vec<CurveData>,
    /// The label of each row read, where the rows lie across and a column names them
    pub(super) labels: Vec<Option<String>>,
}

/// One curve of one table, in the unit of its axis.
#[derive(Debug, Clone, PartialEq)]
pub struct CurveData {
    pub(super) numbers: Vec<f64>,
    /// How far each may be off, plus and minus; empty without a column that says it
    pub(super) errors: Vec<f64>,
    pub(super) facts: ColumnFacts,
    /// From the column's unit to the axis'
    pub(super) factor: f64,
}

impl TableData {
    /// The name a legend gives it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The rows that were read, rising.
    pub fn rows(&self) -> &[RowIndex] {
        &self.rows
    }

    /// The places among [Self::rows], rising, where a line begins anew: rows between were left out.
    pub fn starts(&self) -> &[usize] {
        &self.starts
    }

    /// What lies across, per row read, in the unit of the axis; the rows' own places where the rows do.
    pub fn across(&self) -> &[f64] {
        &self.across
    }

    /// Its curves, in the plot's order.
    pub fn curves(&self) -> &[CurveData] {
        &self.curves
    }

    /// The label of each row read, where the rows lie across and a column names them; else empty.
    pub fn labels(&self) -> &[Option<String>] {
        &self.labels
    }
}

impl CurveData {
    /// The value of each row read; not a number where the table has none.
    pub fn numbers(&self) -> &[f64] {
        &self.numbers
    }

    /// How far each may be off, plus and minus; empty without a column that says it.
    pub fn errors(&self) -> &[f64] {
        &self.errors
    }
}

impl PlotData {
    /// The tables that were read, in the order given.
    pub fn tables(&self) -> &[TableData] {
        &self.tables
    }

    /// The name and the unit of what lies across; both empty for the rows.
    pub fn across_named(&self) -> (&str, &Unit) {
        (&self.across.0, &self.across.1)
    }

    /// Reads what `spec` draws of `tables`, the first the plot's own, those of [PlotSpec::overlay] after it, for a
    /// plot `width` points wide. It may wait for a disk.
    ///
    /// The units of the axes are the first table's; a column of another in a relative of the unit is converted.
    ///
    /// An error where a table can't be drawn so ([PlotSpec::check]), names a unit that does not go with the first
    /// table's, or can't be read.
    pub fn read(tables: &[Table<'_>], spec: &PlotSpec, width: u32) -> Result<Self, ViewError> {
        Self::open(tables, spec)?.read_rows(tables, spec, None, width)
    }

    /// As [Self::read], but only the rows that `range` of the axis across shows, in the axis' unit: a plot whose range is
    /// set from the start. For rows across the range is of their places, the first at 0.
    ///
    /// The rows just outside come too, so a line reaches the edge. Where the column across rises or falls they are found
    /// by a search; else all of that column is read, and the rows inside may be anywhere in the table.
    ///
    /// Each peak and gap inside is kept, and so is every value of the columns for an axis that fits them
    /// ([Plot::layout](super::Plot::layout)): zooming in along the axis across leaves the others as they are.
    ///
    /// An error also for a range without two ends, or one at or below 0 on a log axis.
    pub fn read_range(tables: &[Table<'_>], spec: &PlotSpec, range: ValueRange, width: u32) -> Result<Self, ViewError> {
        Self::open(tables, spec)?.read_rows(tables, spec, Some(range), width)
    }

    /// What [Self::read_range] gives, for `tables` and `spec` as this was read for: a zoom. What this knows of the
    /// columns is not read again, so in a column that rises or falls only the rows shown are.
    ///
    /// A table that grew since is read to the row it had then. An error also for other tables or columns.
    pub fn zoomed(&self, tables: &[Table<'_>], spec: &PlotSpec, range: ValueRange, width: u32) -> Result<Self, ViewError> {
        if self.read_for != read_for(spec) || self.tables.len() != tables.len() {
            return Err(ViewError::Value("the plot was read for other columns"));
        }
        self.read_rows(tables, spec, Some(range), width)
    }

    /// The range of the axis across that was read, in its unit; None for all of it. Outside it a plot of this data has
    /// no rows but the one beside each end.
    pub fn range(&self) -> Option<ValueRange> {
        self.range
    }

    /// What the columns of `tables` hold, without a row.
    fn open(tables: &[Table<'_>], spec: &PlotSpec) -> Result<Self, ViewError> {
        let first = tables.first().ok_or(ViewError::Nothing)?.source.columns();
        spec.check(first)?;
        let across = match &spec.across {
            Across::Rows => (String::new(), Unit::none()),
            Across::Column(name) => (name.clone(), first.get(first.find_number(name)?)?.unit.clone()),
        };
        let units = [spec.unit_of(Side::Left, first)?, spec.unit_of(Side::Right, first)?];
        let mut data = Self {
            tables: Vec::with_capacity(tables.len()),
            across,
            units,
            read_for: read_for(spec),
            range: None,
        };
        for table in tables {
            let opened = data.open_table(table, spec)?;
            data.tables.push(opened);
        }
        Ok(data)
    }

    fn open_table(&self, table: &Table<'_>, spec: &PlotSpec) -> Result<TableData, ViewError> {
        let (source, columns) = (table.source, table.source.columns());
        spec.check(columns)?;
        // first, so that the facts of a growing table are of these rows at least
        let count = source.row_count();
        let across_facts = match &spec.across {
            Across::Rows => ColumnFacts::default(),
            Across::Column(name) => {
                let at = columns.find_number(name)?;
                scaled(source.facts(at)?, factor(columns, at, &self.across.1)?)
            }
        };
        let curves = spec.curves.iter().map(|c| {
            let at = columns.find_number(&c.column)?;
            let by = factor(columns, at, self.unit(c.side))?;
            Ok(CurveData {
                numbers: Vec::new(),
                errors: Vec::new(),
                facts: scaled(source.facts(at)?, by),
                factor: by,
            })
        });
        Ok(TableData {
            name: table.name.to_owned(),
            rows: Vec::new(),
            starts: Vec::new(),
            count,
            across: Vec::new(),
            across_facts,
            curves: curves.collect::<Result<_, ViewError>>()?,
            labels: Vec::new(),
        })
    }

    /// This with the rows that `range` shows in place of its own.
    fn read_rows(&self, tables: &[Table<'_>], spec: &PlotSpec, range: Option<ValueRange>, width: u32) -> Result<Self, ViewError> {
        let buckets = NonZeroU32::new(width).ok_or(ViewError::NoRoom)?;
        range.map_or(Ok(()), |range| check_range(spec.bottom.scale, range))?;
        let read = tables.iter().zip(&self.tables);
        let read = read.map(|(table, known)| self.read_table(table, known, spec, range, buckets));
        Ok(Self {
            tables: read.collect::<Result<_, _>>()?,
            across: self.across.clone(),
            units: self.units.clone(),
            read_for: self.read_for.clone(),
            range,
        })
    }

    fn read_table(
        &self,
        table: &Table<'_>,
        known: &TableData,
        spec: &PlotSpec,
        range: Option<ValueRange>,
        buckets: NonZeroU32,
    ) -> Result<TableData, ViewError> {
        let (source, columns) = (table.source, table.source.columns());
        spec.check(columns)?;
        let across = match &spec.across {
            Across::Rows => None,
            Across::Column(name) => Some(columns.find_number(name)?),
        };
        let label = match across {
            Some(_) => None,
            None => columns.places().into_iter().find(|at| columns.get(*at).is_ok_and(is_label)),
        };
        // each column once, whatever it is read for
        let curves = spec
            .curves
            .iter()
            .map(|c| Ok((columns.find_number(&c.column)?, columns.error_of(&c.column), c.side)));
        let curves = curves.collect::<Result<Vec<_>, ViewError>>()?;
        let mut asked: Vec<ColumnIndex> = across.into_iter().chain(label).collect();
        asked.extend(curves.iter().flat_map(|(at, error, _)| [Some(*at), *error]).flatten());
        asked.sort_unstable();
        asked.dedup();
        let across = match across {
            None => None,
            Some(at) => Some(AcrossColumn {
                at,
                by: factor(columns, at, &self.across.1)?,
                facts: known.across_facts,
            }),
        };
        let Shown { pages, starts } = range::read(source, &asked, (across, known.count), range, buckets)?;
        let numbers = |at: ColumnIndex, by: f64| -> Vec<f64> {
            pages.iter().flat_map(|page| page.numbers(at).unwrap_or_default()).map(|v| v * by).collect()
        };
        let rows: Vec<RowIndex> = pages.iter().flat_map(Page::rows).copied().collect();
        let curves = curves.into_iter().zip(&known.curves).map(|((at, error, side), known)| {
            let errors = match error {
                Some(error) => numbers(error, factor(columns, error, self.unit(side))?),
                None => Vec::new(),
            };
            Ok(CurveData {
                numbers: numbers(at, known.factor),
                errors,
                facts: known.facts,
                factor: known.factor,
            })
        });
        let labels = pages.iter().filter_map(|page| match page.column(label?) {
            Some(Values::Texts(texts)) => Some(texts),
            _ => None,
        });
        Ok(TableData {
            name: table.name.to_owned(),
            starts,
            count: known.count,
            across: across.map_or_else(|| rows.iter().map(|row| row.get() as f64).collect(), |across| numbers(across.at, across.by)),
            across_facts: known.across_facts,
            curves: curves.collect::<Result<_, ViewError>>()?,
            labels: labels.flatten().map(|text| text.as_deref().map(str::to_owned)).collect(),
            rows,
        })
    }

    /// The unit of the axis at `side`.
    pub fn unit(&self, side: Side) -> &Unit {
        let [left, right] = &self.units;
        match side {
            Side::Left => left,
            Side::Right => right,
        }
    }
}

/// The columns `spec` reads, by name.
fn read_for(spec: &PlotSpec) -> (Across, Vec<(String, Side)>) {
    (spec.across.clone(), spec.curves.iter().map(|c| (c.column.clone(), c.side)).collect())
}

/// Whether a column names its rows.
fn is_label(column: &eventfull_dataset::Column) -> bool {
    column.role == eventfull_dataset::Role::Label && !column.is_number()
}

/// What the numbers of the column at `at` are multiplied by to be in `unit`.
pub(super) fn factor(columns: &Columns, at: ColumnIndex, unit: &Unit) -> Result<f64, ViewError> {
    let column = columns.get(at)?;
    column.unit.factor_to(unit).ok_or_else(|| ViewError::Units {
        column: column.name.clone(),
        unit: column.unit.symbol().to_owned(),
        with: unit.symbol().to_owned(),
    })
}

/// `facts` of numbers multiplied by `by`, above 0.
fn scaled(facts: ColumnFacts, by: f64) -> ColumnFacts {
    let times = |v: Option<f64>| v.map(|v| v * by);
    ColumnFacts {
        least: times(facts.least),
        most: times(facts.most),
        least_positive: times(facts.least_positive),
        last: times(facts.last),
        ..facts
    }
}
