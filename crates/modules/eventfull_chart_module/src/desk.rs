//! The work's end of the app.

use eventfull_chart_api::RequestOwned;
use eventfull_module_kit::{Line, Numbers, Result};
use eventfull_table_api::BlockOwned;
use exact_units::Ppm;

/// What a work asks.
#[derive(Debug)]
pub(crate) enum Question {
    /// The next block.
    Next,
    /// To go on.
    Rest(Option<Ppm<u32>>),
}

/// What it is answered.
#[derive(Debug)]
pub(crate) enum Reply {
    /// The block; none where all came.
    Block(Option<BlockOwned>),
    /// Go on.
    GoOn,
}

/// The desk of a chart being drawn: rows come in.
#[derive(Debug)]
pub struct Desk {
    line: Line<Question, Reply>,
    /// The columns and rows of each table that comes in.
    tables: Vec<(usize, u64)>,
    /// Every block came.
    is_over: bool,
}

impl Desk {
    pub(crate) fn new(request: &RequestOwned, line: Line<Question, Reply>) -> Self {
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
            Reply::Block(Some(block)) => Some(block),
            Reply::Block(None) | Reply::GoOn => {
                self.is_over = true;
                None
            }
        }
    }

    /// All rows of all tables, for a chart whose every column is of numbers: a list per column per table, NaN where a number
    /// is missing.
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

    /// Rests, with how much of the work is [done](crate::share) where that is known. The app shows it, and may stop the work
    /// here.
    pub async fn rest(&mut self, done: Option<Ppm<u32>>) {
        self.line.ask(Question::Rest(done)).await;
    }
}
