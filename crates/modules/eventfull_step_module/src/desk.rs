//! The work's end of the app.

use eventfull_module_kit::{Line, Result, too_large, unfit};
use eventfull_step_api::RequestOwned;
use eventfull_table_api::{BlockOwned, CellsOwned, ColumnAt, Place, blocks};
use exact_units::Ppm;

/// What a work asks.
#[derive(Debug)]
pub(crate) enum Question {
    /// The next block.
    Next,
    /// To take these rows.
    Give(BlockOwned),
    /// To go on.
    Rest(Option<Ppm<u32>>),
}

/// What it is answered.
#[derive(Debug)]
pub(crate) enum Answer {
    /// The block; none where all came.
    Block(Option<BlockOwned>),
    /// Go on.
    GoOn,
}

/// The desk of a running step: rows come in, rows go out.
#[derive(Debug)]
pub struct Desk {
    line: Line<Question, Answer>,
    /// The columns and rows of each table that comes in.
    tables: Vec<(usize, u64)>,
    /// Every block came.
    is_over: bool,
}

impl Desk {
    pub(crate) fn new(request: &RequestOwned, line: Line<Question, Answer>) -> Self {
        let tables = request.tables.iter().map(|table| (table.columns.len(), table.rows)).collect();
        Self { line, tables, is_over: false }
    }

    /// The next rows that come in: table after table, each block with the columns the request named, checked. None once all
    /// came.
    pub async fn next(&mut self) -> Option<BlockOwned> {
        if self.is_over {
            return None;
        }
        match self.line.ask(Question::Next).await {
            Answer::Block(Some(block)) => Some(block),
            Answer::Block(None) | Answer::GoOn => {
                self.is_over = true;
                None
            }
        }
    }

    /// All rows of all tables, for a step whose every column is of numbers: a list per column per table, NaN where a number
    /// is missing. For a step that needs the whole curve at once.
    ///
    /// # Errors
    ///
    /// The tables have more than `rows_max` rows together, or a column is not of numbers.
    pub async fn numbers(&mut self, rows_max: u64) -> Result<Vec<Vec<Vec<f64>>>> {
        let rows = self.tables.iter().fold(0_u64, |sum, (_, rows)| sum.saturating_add(*rows));
        if rows > rows_max {
            return Err(too_large(format!("The step takes at most {rows_max} rows, and there are {rows}.")));
        }
        let mut tables: Vec<Vec<Vec<f64>>> = self.tables.iter().map(|(columns, _)| vec![Vec::new(); *columns]).collect();
        while let Some(block) = self.next().await {
            let table = tables.get_mut(usize::from(block.table)).into_iter().flatten();
            for ((column, cells), at) in table.zip(&block.columns).zip(0_u16..) {
                let place = Place::Column(ColumnAt { table: block.table, column: at });
                let numbers = cells.as_numbers().ok_or_else(|| unfit(place, "The step takes only numbers here."))?;
                column.extend_from_slice(numbers);
            }
        }
        Ok(tables)
    }

    /// Gives the next rows of the table at `table` of the plan, a list of cells per column. Any number of rows: the kit cuts
    /// them. Tables come whole and in the order of the plan.
    pub async fn give(&mut self, table: u16, columns: Vec<CellsOwned>) {
        for block in blocks(table, columns) {
            self.line.ask(Question::Give(block)).await;
        }
    }

    /// Rests, with how much of the work is [done](share) where that is known. The app shows it, and may stop the work here.
    pub async fn rest(&mut self, done: Option<Ppm<u32>>) {
        self.line.ask(Question::Rest(done)).await;
    }
}

/// A share of 0 to 1 as [Desk::rest] takes it. What lies outside is the nearest of the two, and NaN is 0.
pub fn share(done: f64) -> Ppm<u32> {
    // a float cast keeps to the bounds of the integer
    Ppm::new((done.clamp(0.0, 1.0) * 1e6) as u32)
}
