//! The columns of a drawing as they come.

use eventfull_table_api::{BlockOwned as TableBlock, CellsOwned, Stored, ValuesOwned};
use shrink_wrap::prelude::*;

use super::checked::{Checked, Kept, Tables};
use super::structure::size_of;
use super::values;
use crate::limits::{BLOCK_BYTES_MAX, BLOCK_MESSAGE_MAX};
use crate::refused::{at_most, require};
use crate::{BlockOwned, ColumnInfo, Drawing, DrawingOwned, Offered, Place, Refused, What, Why};

/// Takes a drawing and then its columns, block by block. Memory grows only with the bytes that came.
#[derive(Debug, Clone)]
pub struct Filler {
    drawing: DrawingOwned,
    sent: Vec<ValuesOwned>,
    /// The column that is due; all before it are whole.
    at: usize,
    /// What the drawing was read against.
    kept: Kept,
}

impl Filler {
    /// For the drawing in `bytes`, which may name what is in `offered`.
    ///
    /// # Errors
    ///
    /// As [Drawing::read].
    pub fn new(bytes: &[u8], offered: &Offered<'_>) -> Result<Self, Refused> {
        // the bytes are checked as they are, before any memory is taken for what they say
        Drawing::read(bytes, offered)?;
        let whole = |why| Refused { at: Place::Drawing, why };
        let drawing = DrawingOwned::from_ww_bytes_owned(bytes).map_err(|cause| whole(Why::Bytes(cause)))?;
        let empty = drawing.columns.iter().map(|info| none(info.stored).ok_or(whole(Why::Newer(What::Column))));
        let sent = empty.collect::<Result<_, _>>()?;
        let mut filler = Self { drawing, sent, at: 0, kept: Kept::new(offered) };
        filler.step();
        Ok(filler)
    }

    /// The column that is due, and how many of its numbers are missing; `None` when all are there.
    pub fn due(&self) -> Option<(usize, u32)> {
        let (info, has) = (self.drawing.columns.get(self.at)?, self.sent.get(self.at)?);
        Some((self.at, info.rows.saturating_sub(u32::try_from(has.len()).unwrap_or(u32::MAX))))
    }

    /// What the column at `column` holds.
    pub fn info(&self, column: usize) -> Option<ColumnInfo> {
        self.drawing.columns.get(column).copied()
    }

    /// Goes on to the next column that is not whole.
    fn step(&mut self) {
        while self.due().is_some_and(|(_, missing)| missing == 0) {
            self.at += 1;
        }
    }

    /// Takes the next block, as it was sent.
    ///
    /// # Errors
    ///
    /// It is too large, not due, of another type than its column, longer than its column, or empty.
    pub fn block(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        let whole = |why| Refused { at: Place::Drawing, why };
        at_most(What::BlockByte, bytes.len() as u64, BLOCK_MESSAGE_MAX as u64).map_err(whole)?;
        let block = BlockOwned::from_ww_bytes_owned(bytes).map_err(|cause| whole(Why::Bytes(cause)))?;
        let (column, missing) = self.due().ok_or(whole(Why::OutOfTurn))?;
        let at = |why| Refused { at: Place::Column(column), why };
        require(usize::from(block.column) == column, Why::OutOfTurn).map_err(at)?;
        at_most(What::BlockByte, block.values.size(), BLOCK_BYTES_MAX as u64).map_err(at)?;
        require(!block.values.is_empty(), Why::TooFew(What::Value)).map_err(at)?;
        at_most(What::Value, block.values.len() as u64, missing.into()).map_err(at)?;
        let to = self.sent.get_mut(column).ok_or(at(Why::OutOfTurn))?;
        require(append(to, block.values), Why::Unfit(What::Column)).map_err(at)?;
        self.step();
        Ok(())
    }

    /// The drawing with all its numbers, when each is one that its mark may have. A table that is not as it was offered
    /// is refused.
    ///
    /// # Errors
    ///
    /// Numbers are missing, or the first one that is wrong with its mark.
    pub fn finish(self, tables: &impl Tables) -> Result<Checked, Refused> {
        if let Some((column, _)) = self.due() {
            return Err(Refused { at: Place::Column(column), why: Why::OutOfTurn });
        }
        values::check(self.drawing, self.sent, tables, self.kept)
    }
}

/// `columns` as the blocks to send after a drawing, in their order.
pub fn blocks(columns: Vec<ValuesOwned>) -> impl Iterator<Item = BlockOwned> {
    columns.into_iter().zip(0..=u16::MAX).flat_map(|(values, column)| {
        let cells = CellsOwned { missing: Vec::new(), values };
        let cut = eventfull_table_api::blocks(0, vec![cells]);
        cut.into_iter()
            .flat_map(|TableBlock { columns, .. }| columns)
            .map(move |cells| BlockOwned { column, values: cells.values })
    })
}

fn none(stored: Stored) -> Option<ValuesOwned> {
    size_of(stored)?;
    Some(match stored {
        Stored::I8 => ValuesOwned::I8(Vec::new()),
        Stored::U8 => ValuesOwned::U8(Vec::new()),
        Stored::I16 => ValuesOwned::I16(Vec::new()),
        Stored::U16 => ValuesOwned::U16(Vec::new()),
        Stored::I32 => ValuesOwned::I32(Vec::new()),
        Stored::U32 => ValuesOwned::U32(Vec::new()),
        Stored::I64 => ValuesOwned::I64(Vec::new()),
        Stored::U64 => ValuesOwned::U64(Vec::new()),
        Stored::F32 => ValuesOwned::F32(Vec::new()),
        Stored::F64 => ValuesOwned::F64(Vec::new()),
        Stored::Unknown(_) => return None,
    })
}

/// Puts `more` after `to`; `false` where they are of another type.
fn append(to: &mut ValuesOwned, more: ValuesOwned) -> bool {
    match (to, more) {
        (ValuesOwned::I8(to), ValuesOwned::I8(more)) => to.extend(more),
        (ValuesOwned::U8(to), ValuesOwned::U8(more)) => to.extend(more),
        (ValuesOwned::I16(to), ValuesOwned::I16(more)) => to.extend(more),
        (ValuesOwned::U16(to), ValuesOwned::U16(more)) => to.extend(more),
        (ValuesOwned::I32(to), ValuesOwned::I32(more)) => to.extend(more),
        (ValuesOwned::U32(to), ValuesOwned::U32(more)) => to.extend(more),
        (ValuesOwned::I64(to), ValuesOwned::I64(more)) => to.extend(more),
        (ValuesOwned::U64(to), ValuesOwned::U64(more)) => to.extend(more),
        (ValuesOwned::F32(to), ValuesOwned::F32(more)) => to.extend(more),
        (ValuesOwned::F64(to), ValuesOwned::F64(more)) => to.extend(more),
        _ => return false,
    }
    true
}
