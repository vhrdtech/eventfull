//! Blocks against the tables they are of.

use crate::breach::require;
use crate::{
    BLOCK_BYTES_MAX, BlockOwned, Breach, CellsOwned, ColumnOwned, IDLE_STEPS_MAX, KindOwned, PROGRESS_MIN_PPM, ROWS_MAX, Stored,
    ValuesOwned, What,
};
use exact_units::Ppm;

/// The blocks of some tables as they come: each of its table's columns, table after table, no more rows than were said.
#[derive(Debug, Clone)]
pub struct BlockCheck {
    tables: Vec<Expected>,
    /// The entry the last block was of.
    at: usize,
}

/// A table whose rows come in blocks.
#[derive(Debug, Clone)]
pub struct Expected {
    /// The table's place, as its blocks name it.
    pub table: u16,
    /// What the cells of its columns are.
    pub kinds: Vec<KindOwned>,
    /// How many rows come. `None`: nobody knows yet, at most [ROWS_MAX].
    pub said: Option<u64>,
    /// How many came.
    pub rows: u64,
}

impl Expected {
    /// The table at `table` with these columns, of which no row came yet.
    pub fn new<'a>(table: u16, columns: impl IntoIterator<Item = &'a ColumnOwned>, said: Option<u64>) -> Self {
        Self {
            table,
            kinds: columns.into_iter().map(|column| column.kind.clone()).collect(),
            said,
            rows: 0,
        }
    }

    fn whole(&self) -> Result<(), Breach> {
        match self.said {
            Some(said) if said != self.rows => Err(Breach::Short { rows: self.rows, said }),
            _ => Ok(()),
        }
    }
}

impl BlockCheck {
    /// The blocks of `tables`, which come in this order.
    pub const fn new(tables: Vec<Expected>) -> Self {
        Self { tables, at: 0 }
    }

    /// Takes in the next block and gives how many rows it has.
    ///
    /// # Errors
    ///
    /// It is too large, of a table that is over or not there, longer than was said, or its cells are not of its columns.
    pub fn block(&mut self, block: &BlockOwned) -> Result<u64, Breach> {
        let size = block.size();
        let max = BLOCK_BYTES_MAX as u64;
        require(size <= max, Breach::TooMany { what: What::Block, has: size, max })?;
        let ahead = self.tables.iter().skip(self.at).position(|table| table.table == block.table);
        let ahead = ahead.ok_or(Breach::NoPlace(What::Table))?;
        for over in self.tables.iter().skip(self.at).take(ahead) {
            over.whole()?;
        }
        self.at += ahead;
        let table = self.tables.get_mut(self.at).ok_or(Breach::NoPlace(What::Table))?;
        require(table.kinds.len() == block.columns.len(), Breach::Unfit(What::Column))?;
        let rows = block.columns.first().map_or(0, |cells| cells.values.len());
        for (column, (kind, cells)) in table.kinds.iter().zip(&block.columns).enumerate() {
            require(cells.values.len() == rows && cells.are_of(kind), Breach::Cells { column })?;
        }
        let has = table.rows.saturating_add(rows as u64);
        let max = table.said.unwrap_or(ROWS_MAX);
        require(has <= max, Breach::TooMany { what: What::Row, has, max })?;
        table.rows = has;
        Ok(rows as u64)
    }

    /// Whether every table is whole.
    ///
    /// # Errors
    ///
    /// Rows are missing.
    pub fn end(&self) -> Result<(), Breach> {
        self.tables.iter().skip(self.at).try_for_each(Expected::whole)
    }
}

/// Answers in a row that bring nothing, so that no job goes on for ever.
#[derive(Debug, Clone, Default)]
pub struct IdleCheck {
    steps: u32,
    done: u32,
}

impl IdleCheck {
    /// Takes in an answer: whether it `gave` something, and how much of the work it says is done.
    ///
    /// # Errors
    ///
    /// Too many in a row gave nothing, or more than all is done.
    pub fn step(&mut self, gave: bool, done: Option<Ppm<u32>>) -> Result<(), Breach> {
        let done = done.map_or(0, |done| done.value);
        require(done <= 1_000_000, Breach::Number(What::Progress))?;
        if gave || done >= self.done.saturating_add(PROGRESS_MIN_PPM) {
            self.steps = 0;
            self.done = self.done.max(done);
            return Ok(());
        }
        self.steps += 1;
        require(self.steps < IDLE_STEPS_MAX, Breach::Idle)
    }
}

impl BlockOwned {
    /// The bytes of the cells, as [BLOCK_BYTES_MAX] counts them.
    pub fn size(&self) -> u64 {
        self.columns.iter().map(CellsOwned::size).sum()
    }
}

impl CellsOwned {
    /// Numbers of 64 bits, NaN where one is missing.
    pub const fn numbers(values: Vec<f64>) -> Self {
        Self { missing: Vec::new(), values: ValuesOwned::F64(values) }
    }

    /// Texts, `None` where one is missing. `None` in all where they are longer than a block can count.
    pub fn texts<'a>(texts: impl IntoIterator<Item = Option<&'a str>>) -> Option<Self> {
        let (mut missing, mut ends, mut bytes) = (Vec::new(), Vec::new(), Vec::new());
        for text in texts {
            missing.push(text.is_none());
            bytes.extend_from_slice(text.unwrap_or_default().as_bytes());
            ends.push(u32::try_from(bytes.len()).ok()?);
        }
        if !missing.contains(&true) {
            missing.clear();
        }
        Some(Self { missing, values: ValuesOwned::Texts { ends, bytes } })
    }

    /// The numbers of a column of 64-bit floats; none for another type.
    pub fn as_numbers(&self) -> Option<&[f64]> {
        match &self.values {
            ValuesOwned::F64(values) => Some(values),
            _ => None,
        }
    }

    /// The text at `at`; none where it is missing, and for another kind.
    pub fn text(&self, at: usize) -> Option<&str> {
        let ValuesOwned::Texts { ends, bytes } = &self.values else {
            return None;
        };
        if self.missing.get(at).copied().unwrap_or(false) {
            return None;
        }
        let from = match at.checked_sub(1) {
            Some(before) => *ends.get(before)? as usize,
            None => 0,
        };
        core::str::from_utf8(bytes.get(from..*ends.get(at)? as usize)?).ok()
    }

    /// The bytes of the cells: each value in its own type, and one for each `missing` that is written down.
    pub fn size(&self) -> u64 {
        self.missing.len() as u64 + self.values.size()
    }

    /// Whether they can be cells of a column of `kind`.
    pub fn are_of(&self, kind: &KindOwned) -> bool {
        let float = matches!(self.values, ValuesOwned::F32(_) | ValuesOwned::F64(_));
        let missing_fits = self.missing.is_empty() || (!float && self.missing.len() == self.values.len());
        missing_fits
            && match (kind, &self.values) {
                (KindOwned::Number { stored }, values) => values.stored() == Some(*stored),
                (KindOwned::Date, ValuesOwned::Dates(_)) => true,
                (KindOwned::Text, ValuesOwned::Texts { ends, bytes }) => are_texts(ends, bytes),
                (KindOwned::Choice { choices }, ValuesOwned::Choices(places)) => {
                    places.iter().all(|place| usize::from(*place) < choices.len())
                }
                _ => false,
            }
    }
}

/// Whether `ends` cut `bytes` into texts, all of them used.
fn are_texts(ends: &[u32], bytes: &[u8]) -> bool {
    let Ok(all) = core::str::from_utf8(bytes) else { return false };
    let last = ends.last().map_or(0, |end| *end as usize);
    ends.is_sorted() && last == bytes.len() && ends.iter().all(|end| all.is_char_boundary(*end as usize))
}

impl ValuesOwned {
    /// How many values there are.
    pub const fn len(&self) -> usize {
        match self {
            Self::I8(v) => v.len(),
            Self::U8(v) => v.len(),
            Self::I16(v) => v.len(),
            Self::U16(v) | Self::Choices(v) => v.len(),
            Self::I32(v) => v.len(),
            Self::U32(v) => v.len(),
            Self::I64(v) | Self::Dates(v) => v.len(),
            Self::U64(v) => v.len(),
            Self::F32(v) => v.len(),
            Self::F64(v) => v.len(),
            Self::Texts { ends, .. } => ends.len(),
            Self::Unknown(_) => 0,
        }
    }

    /// Whether there is none.
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes of the values.
    pub const fn size(&self) -> u64 {
        let one = match self {
            Self::I8(_) | Self::U8(_) => 1,
            Self::I16(_) | Self::U16(_) | Self::Choices(_) => 2,
            Self::I32(_) | Self::U32(_) | Self::F32(_) => 4,
            Self::I64(_) | Self::U64(_) | Self::F64(_) | Self::Dates(_) => 8,
            Self::Texts { ends, bytes } => return ends.len() as u64 * 4 + bytes.len() as u64,
            Self::Unknown(_) => 0,
        };
        self.len() as u64 * one
    }

    /// The type of numbers they are; none for other values.
    pub const fn stored(&self) -> Option<Stored> {
        Some(match self {
            Self::I8(_) => Stored::I8,
            Self::U8(_) => Stored::U8,
            Self::I16(_) => Stored::I16,
            Self::U16(_) => Stored::U16,
            Self::I32(_) => Stored::I32,
            Self::U32(_) => Stored::U32,
            Self::I64(_) => Stored::I64,
            Self::U64(_) => Stored::U64,
            Self::F32(_) => Stored::F32,
            Self::F64(_) => Stored::F64,
            Self::Dates(_) | Self::Texts { .. } | Self::Choices(_) | Self::Unknown(_) => return None,
        })
    }
}
