//! A table whose rows are in memory.

use std::ops::Range;

use crate::page::{check_cells, held};
use crate::{Cell, ColumnIndex, ColumnKind, Columns, Conditions, DatasetError, Page, RowCount, RowIndex, TableSource, Values};

/// A table whose rows are in memory: a cut through a grid, the difference of two tables, a table being pasted.
///
/// ```
/// use eventfull_dataset::{Column, Columns, Conditions, HeldTable, Role, RowIndex, TableSource, Values};
///
/// let columns = Columns::new(vec![Column::number("load", "A").role(Role::Independent), Column::number("loss", "W")]);
/// let cells = vec![Values::Numbers(vec![0.5, 1.0]), Values::Numbers(vec![0.21, f64::NAN])];
/// let table = HeldTable::new(columns.unwrap(), Conditions::default(), cells).unwrap();
/// let loss = table.columns().find("loss").unwrap();
/// let page = table.rows(&[loss], RowIndex::new(0)..RowIndex::new(9)).unwrap();
/// assert_eq!(page.len(), 2);
/// assert_eq!(table.facts(loss).unwrap().missing.get(), 1);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct HeldTable {
    columns: Columns,
    conditions: Conditions,
    /// The cells of each column, all as many
    cells: Vec<Values>,
}

impl HeldTable {
    /// The table of `columns` with the cells `cells`, a list per column in the same order.
    ///
    /// Refused: cells of another kind than their column, a choice that is not in the column's list, and lists that
    /// differ in number or length.
    pub fn new(columns: Columns, conditions: Conditions, cells: Vec<Values>) -> Result<Self, DatasetError> {
        if columns.len() != cells.len() {
            let how = format!("{} columns and {} lists of cells", columns.len(), cells.len());
            return Err(DatasetError::Damaged(how));
        }
        let rows = cells.first().map_or(0, Values::len);
        for (column, values) in columns.iter().zip(&cells) {
            if !values.fit(&column.kind) {
                let holds = column.kind.holds();
                let asked = (0..values.len()).find_map(|at| values.get(at).filter(|c| *c != Cell::Missing));
                return Err(DatasetError::Kind {
                    column: column.name.clone(),
                    holds,
                    asked: asked.map_or("others", Cell::holds),
                });
            }
            if values.len() != rows {
                let (cells, rows) = (RowCount::new(values.len() as u64), RowCount::new(rows as u64));
                return Err(DatasetError::Lengths { column: column.name.clone(), cells, rows });
            }
            if let (ColumnKind::Choice(choices), Values::Texts(texts)) = (&column.kind, values)
                && let Some(other) = texts.iter().flatten().find(|text| !choices.contains(text))
            {
                return Err(DatasetError::Text {
                    text: other.to_string(),
                    why: "it is none of the column's choices",
                });
            }
        }
        Ok(Self { columns, conditions, cells })
    }

    /// The cells of the column at `at`, from the first row to the last.
    pub fn cells(&self, at: ColumnIndex) -> Result<&Values, DatasetError> {
        self.cells.get(at.get() as usize).ok_or(DatasetError::NoColumnAt(at))
    }
}

impl TableSource for HeldTable {
    fn columns(&self) -> &Columns {
        &self.columns
    }

    fn conditions(&self) -> &Conditions {
        &self.conditions
    }

    fn row_count(&self) -> RowCount {
        RowCount::new(self.cells.first().map_or(0, Values::len) as u64)
    }

    fn rows(&self, columns: &[ColumnIndex], rows: Range<RowIndex>) -> Result<Page, DatasetError> {
        let rows = held(&rows, self.row_count());
        check_cells(rows.end - rows.start, columns.len())?;
        let read = columns.iter().map(|at| {
            let from = self.cells(*at)?;
            let mut values = Values::of(&self.columns.get(*at)?.kind);
            // the kinds were checked when the table was made
            let same = values.extend_from(from, rows.start as usize..rows.end as usize);
            debug_assert!(same, "a held column's cells are of its kind");
            Ok((*at, values))
        });
        let read = read.collect::<Result<Vec<_>, DatasetError>>()?;
        Page::new(rows.map(RowIndex::new).collect(), read)
    }
}
