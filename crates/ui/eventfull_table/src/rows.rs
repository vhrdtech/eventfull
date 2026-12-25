//! An [EventTable] as egui_tabular's [TableModel]: a row per event, a column per [Column], read-only.

use std::borrow::Cow;

use egui_tabular::rvariant::{F64, Number, NumberTy, Variant, VariantTy};
use egui_tabular::{Capabilities, CellCoord, ColumnInfo, ColumnUid, Revision, RowUid, SortDirection, SortKey, TableModel};
use eventfull_view::decode::CellValue;
use eventfull_view::table::{Column, EventTable, Sort};

/// An [EventTable] for egui_tabular's view: row uid `r` is row `r` in time order, column uid `k` the table's `k`th
/// column.
#[derive(Debug)]
pub(crate) struct EventRows {
    table: EventTable,
    columns: Vec<ColumnInfo>,
    /// Counts the tables shown: each is a new row and column set.
    revision: u64,
}

impl EventRows {
    pub(crate) fn new(table: EventTable, revision: u64) -> Self {
        let columns = table
            .columns()
            .map(|c| {
                let (name, about) = table.head(c).map_or(("", ""), |h| (h.name, h.about));
                let ty = if table.numeric(c) {
                    VariantTy::Number(NumberTy::F64)
                } else {
                    VariantTy::Str
                };
                ColumnInfo::new(name, Some(ty)).description(about)
            })
            .collect();
        Self { table, columns, revision }
    }

    pub(crate) fn table(&self) -> &EventTable {
        &self.table
    }

    /// The column of uid `col`.
    pub(crate) fn column_of(&self, col: ColumnUid) -> Option<Column> {
        self.table.columns().nth(usize::try_from(col.0).ok()?)
    }

    /// Whether the column of uid `col` holds numbers or times, as found when the table was set.
    pub(crate) fn numeric(&self, col: ColumnUid) -> bool {
        let info = usize::try_from(col.0).ok().and_then(|k| self.columns.get(k));
        info.is_some_and(|c| matches!(c.ty, Some(VariantTy::Number(_))))
    }

    /// The row of uid `row`.
    pub(crate) fn index(row: RowUid) -> Option<usize> {
        usize::try_from(row.0).ok()
    }

    /// The uid of row `r`.
    pub(crate) fn uid(r: usize) -> RowUid {
        RowUid(r as u64)
    }
}

impl TableModel for EventRows {
    fn revision(&self) -> Revision {
        Revision {
            columns: self.revision,
            rows: self.revision,
            cells: self.revision,
            skips: 0,
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::NONE
    }

    fn columns(&self) -> impl Iterator<Item = ColumnUid> {
        (0u32..).take(self.columns.len()).map(ColumnUid)
    }

    fn column(&self, col: ColumnUid) -> Option<&ColumnInfo> {
        self.columns.get(usize::try_from(col.0).ok()?)
    }

    fn rows(&self) -> impl Iterator<Item = RowUid> {
        (0..self.table.len()).map(Self::uid)
    }

    fn row_count(&self) -> usize {
        self.table.len()
    }

    /// A time column's seconds, a field's number, flag or text: for copy, export and filters. The cells show the
    /// table's own texts.
    fn get(&self, coord: CellCoord) -> Option<Cow<'_, Variant>> {
        let value = self.table.value(Self::index(coord.row_uid)?, self.column_of(coord.col_uid)?)?;
        Some(Cow::Owned(match value {
            CellValue::Int(x) => Variant::Number(Number::I64(x)),
            CellValue::Number(x) => Variant::Number(Number::F64(F64(x))),
            CellValue::Flag(b) => Variant::Bool(b),
            CellValue::Text(s) => Variant::Str(s.to_owned()),
        }))
    }

    /// One key sorts by the table's own order: ticks exact, missing cells last, ties in time order. Several keys sort
    /// in the view by [Self::get].
    fn sorted_rows(&self, keys: &[SortKey]) -> Option<Vec<RowUid>> {
        let [key] = keys else { return None };
        let sort = Sort {
            column: self.column_of(key.col)?,
            descending: key.direction == SortDirection::Descending,
        };
        Some(self.table.sorted(sort)?.into_iter().map(Self::uid).collect())
    }
}
