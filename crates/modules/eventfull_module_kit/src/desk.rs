//! The end of the app that a work over rows has.

use core::convert::Infallible;

use eventfull_table_api::{BlockOwned, CellsOwned, blocks};
use exact_units::Ppm;

use crate::{Line, Numbers, Result};

/// What a work over rows asks. `G` is what it gives on its way.
#[derive(Debug)]
pub enum Question<G> {
    /// The next block.
    Next,
    /// To take this.
    Give(G),
    /// To go on.
    Rest(Option<Ppm<u32>>),
}

/// What it is answered.
#[derive(Debug)]
pub enum Reply {
    /// The block; none where all came.
    Block(Option<BlockOwned>),
    /// Go on.
    GoOn,
}

/// The desk of a work: rows come in, and `G` goes out on the way.
#[derive(Debug)]
pub struct Desk<G = Infallible> {
    line: Line<Question<G>, Reply>,
    /// The columns and rows of each table that comes in.
    tables: Vec<(usize, u64)>,
    /// Every block came.
    is_over: bool,
}

impl<G> Desk<G> {
    /// For a work that gets `tables`: the columns and rows of each.
    pub const fn new(tables: Vec<(usize, u64)>, line: Line<Question<G>, Reply>) -> Self {
        Self { line, tables, is_over: false }
    }

    /// The next rows that come in: table after table, each block with the columns the request named, checked. None once all
    /// came.
    pub async fn next(&mut self) -> Option<BlockOwned> {
        if self.is_over {
            return None;
        }
        match self.line.ask(Question::Next).await {
            Reply::Block(Some(block)) => Some(block),
            Reply::Block(None) | Reply::GoOn => {
                self.is_over = true;
                None
            }
        }
    }

    /// All rows of all tables, for a work whose every column is of numbers: a list per column per table, NaN where a number
    /// is missing. For one that needs the whole curve at once.
    ///
    /// # Errors
    ///
    /// The tables have more than `rows_max` rows together, or a column is not of numbers.
    pub async fn numbers(&mut self, rows_max: u64) -> Result<Vec<Vec<Vec<f64>>>> {
        let mut numbers = Numbers::new(&self.tables, rows_max)?;
        while let Some(block) = self.next().await {
            numbers.take(&block)?;
        }
        Ok(numbers.into_tables())
    }

    /// Rests, with how much of the work is [done](crate::share) where that is known. The app shows it, and may stop the work here.
    pub async fn rest(&mut self, done: Option<Ppm<u32>>) {
        self.line.ask(Question::Rest(done)).await;
    }
}

impl Desk<BlockOwned> {
    /// Gives the next rows of the table at `table` of the plan, a list of cells per column. Any number of rows: the kit cuts
    /// them. Tables come whole and in the order of the plan.
    pub async fn give(&mut self, table: u16, columns: Vec<CellsOwned>) {
        for block in blocks(table, columns) {
            self.line.ask(Question::Give(block)).await;
        }
    }
}
