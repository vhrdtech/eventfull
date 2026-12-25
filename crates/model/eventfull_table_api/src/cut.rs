//! Rows cut into blocks no larger than a message holds.

use core::ops::Range;

use crate::{BLOCK_BYTES_MAX, BlockOwned, CellsOwned, ValuesOwned};

/// The rows `columns` of the table at `table` as blocks of at most [BLOCK_BYTES_MAX] bytes, in their order. No block where
/// there is no row.
///
/// A single row that is larger stays whole, and so do columns of different lengths: a check then refuses the block.
pub fn blocks(table: u16, columns: Vec<CellsOwned>) -> Vec<BlockOwned> {
    let rows = |block: &BlockOwned| block.columns.first().map_or(0, |cells| cells.values.len());
    let whole = BlockOwned { table, columns };
    let even = whole.columns.iter().all(|cells| cells.values.len() == rows(&whole));
    if even && rows(&whole) == 0 {
        return Vec::new();
    }
    if !even {
        return vec![whole];
    }
    let mut blocks = Vec::new();
    // the parts still to look at, the next one last
    let mut waiting = vec![whole];
    while let Some(block) = waiting.pop() {
        let rows = rows(&block);
        if block.size() <= BLOCK_BYTES_MAX as u64 || rows < 2 {
            blocks.push(block);
            continue;
        }
        let part = |rows: Range<usize>| BlockOwned {
            table,
            columns: block.columns.iter().map(|cells| cells.part(rows.clone())).collect(),
        };
        // a good first guess for even rows; a part that is still too large is cut again
        let fits = (rows as u64 * BLOCK_BYTES_MAX as u64 / block.size()).clamp(1, rows as u64 - 1) as usize;
        let (first, rest) = (part(0..fits), part(fits..rows));
        waiting.extend([rest, first]);
    }
    blocks
}

impl CellsOwned {
    /// The cells in `rows`. Rows that are not there are left out.
    #[must_use]
    pub fn part(&self, rows: Range<usize>) -> Self {
        fn of<T: Clone>(values: &[T], rows: &Range<usize>) -> Vec<T> {
            let end = rows.end.min(values.len());
            values.get(rows.start.min(end)..end).unwrap_or_default().to_vec()
        }
        let rows = &rows;
        let values = match &self.values {
            ValuesOwned::I8(v) => ValuesOwned::I8(of(v, rows)),
            ValuesOwned::U8(v) => ValuesOwned::U8(of(v, rows)),
            ValuesOwned::I16(v) => ValuesOwned::I16(of(v, rows)),
            ValuesOwned::U16(v) => ValuesOwned::U16(of(v, rows)),
            ValuesOwned::I32(v) => ValuesOwned::I32(of(v, rows)),
            ValuesOwned::U32(v) => ValuesOwned::U32(of(v, rows)),
            ValuesOwned::I64(v) => ValuesOwned::I64(of(v, rows)),
            ValuesOwned::U64(v) => ValuesOwned::U64(of(v, rows)),
            ValuesOwned::F32(v) => ValuesOwned::F32(of(v, rows)),
            ValuesOwned::F64(v) => ValuesOwned::F64(of(v, rows)),
            ValuesOwned::Dates(v) => ValuesOwned::Dates(of(v, rows)),
            ValuesOwned::Choices(v) => ValuesOwned::Choices(of(v, rows)),
            ValuesOwned::Texts { ends, bytes } => {
                let mut kept = of(ends, rows);
                let before = rows.start.checked_sub(1).and_then(|last| ends.get(last)).copied();
                let from = before.unwrap_or(0);
                let to = kept.last().copied().unwrap_or(from);
                for end in &mut kept {
                    *end = end.saturating_sub(from);
                }
                let bytes = bytes.get(from as usize..to as usize).unwrap_or_default().to_vec();
                ValuesOwned::Texts { ends: kept, bytes }
            }
            ValuesOwned::Unknown(n) => ValuesOwned::Unknown(*n),
        };
        Self { missing: of(&self.missing, rows), values }
    }
}
