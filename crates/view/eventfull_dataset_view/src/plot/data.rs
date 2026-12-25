//! What a plot needs of its tables, read and reduced.

use std::num::NonZeroU32;

use eventfull_dataset::{ColumnFacts, ColumnIndex, Columns, RowCount, RowIndex, TableSource, Unit, Values};

use super::{Across, PlotSpec, Side};
use crate::ViewError;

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
}

/// What a plot needs of one table.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TableData {
    pub(super) name: String,
    /// The rows read, and how many the table had
    pub(super) rows: Vec<RowIndex>,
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
pub(super) struct CurveData {
    pub(super) numbers: Vec<f64>,
    /// How far each may be off, plus and minus; empty without a column that says it
    pub(super) errors: Vec<f64>,
    pub(super) facts: ColumnFacts,
    /// From the column's unit to the axis'
    pub(super) factor: f64,
}

impl PlotData {
    /// Reads what `spec` draws of `tables`, the first the plot's own, those of [PlotSpec::overlay] after it, for a
    /// plot `width` points wide. It may wait for a disk.
    ///
    /// The units of the axes are the first table's; a column of another in a relative of the unit is converted.
    ///
    /// An error where a table can't be drawn so ([PlotSpec::check]), names a unit that does not go with the first
    /// table's, or can't be read.
    pub fn read(tables: &[Table<'_>], spec: &PlotSpec, width: u32) -> Result<Self, ViewError> {
        let first = tables.first().ok_or(ViewError::Nothing)?.source.columns();
        spec.check(first)?;
        let across = match &spec.across {
            Across::Rows => (String::new(), Unit::none()),
            Across::Column(name) => (name.clone(), first.get(first.find_number(name)?)?.unit.clone()),
        };
        let units = [spec.unit_of(Side::Left, first)?, spec.unit_of(Side::Right, first)?];
        let mut data = Self { tables: Vec::with_capacity(tables.len()), across, units };
        for table in tables {
            let read = data.read_table(table, spec, NonZeroU32::new(width).ok_or(ViewError::NoRoom)?)?;
            data.tables.push(read);
        }
        Ok(data)
    }

    fn read_table(&self, table: &Table<'_>, spec: &PlotSpec, buckets: NonZeroU32) -> Result<TableData, ViewError> {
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
        let page = source.reduced(&asked, source.all_rows(), buckets)?;
        let numbers = |at: ColumnIndex, by: f64| -> Vec<f64> { page.numbers(at).unwrap_or_default().iter().map(|v| v * by).collect() };
        let (places, across_facts) = match across {
            None => (page.rows().iter().map(|row| row.get() as f64).collect(), ColumnFacts::default()),
            Some(at) => {
                let by = factor(columns, at, &self.across.1)?;
                (numbers(at, by), scaled(source.facts(at)?, by))
            }
        };
        let curves = curves.into_iter().map(|(at, error, side)| {
            let unit = self.unit(side);
            let by = factor(columns, at, unit)?;
            let errors = match error {
                Some(error) => numbers(error, factor(columns, error, unit)?),
                None => Vec::new(),
            };
            Ok(CurveData {
                numbers: numbers(at, by),
                errors,
                facts: scaled(source.facts(at)?, by),
                factor: by,
            })
        });
        let labels = match label.and_then(|at| page.column(at)) {
            Some(Values::Texts(texts)) => texts.iter().map(|text| text.as_deref().map(str::to_owned)).collect(),
            _ => Vec::new(),
        };
        Ok(TableData {
            name: table.name.to_owned(),
            rows: page.rows().to_vec(),
            count: source.row_count(),
            across: places,
            across_facts,
            curves: curves.collect::<Result<_, ViewError>>()?,
            labels,
        })
    }

    /// The unit of the axis at `side`.
    pub(super) fn unit(&self, side: Side) -> &Unit {
        let [left, right] = &self.units;
        match side {
            Side::Left => left,
            Side::Right => right,
        }
    }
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
        ..facts
    }
}
