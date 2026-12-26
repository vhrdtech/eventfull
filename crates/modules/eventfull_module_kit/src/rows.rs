//! What a work does with the rows that come in, and what it says of itself.

use eventfull_table_api::{BlockOwned, ColumnAt, Place};
use exact_units::Ppm;

use crate::{Result, too_large, unfit};

/// All rows of all tables as numbers, for a work that needs them at once.
#[derive(Debug, Clone, PartialEq)]
pub struct Numbers {
    tables: Vec<Vec<Vec<f64>>>,
}

impl Numbers {
    /// For `tables`, the columns and rows of each.
    ///
    /// # Errors
    ///
    /// The tables have more than `rows_max` rows together.
    pub fn new(tables: &[(usize, u64)], rows_max: u64) -> Result<Self> {
        let rows = tables.iter().fold(0_u64, |sum, (_, rows)| sum.saturating_add(*rows));
        if rows > rows_max {
            return Err(too_large(format!("It takes at most {rows_max} rows, and there are {rows}.")));
        }
        Ok(Self {
            tables: tables.iter().map(|(columns, _)| vec![Vec::new(); *columns]).collect(),
        })
    }

    /// Takes in the rows of `block`, which was checked.
    ///
    /// # Errors
    ///
    /// A column is not of numbers.
    pub fn take(&mut self, block: &BlockOwned) -> Result<()> {
        let table = self.tables.get_mut(usize::from(block.table)).into_iter().flatten();
        for ((column, cells), at) in table.zip(&block.columns).zip(0_u16..) {
            let place = Place::Column(ColumnAt { table: block.table, column: at });
            let numbers = cells.as_numbers().ok_or_else(|| unfit(place, "Only numbers are taken here."))?;
            column.extend_from_slice(numbers);
        }
        Ok(())
    }

    /// A list per column per table.
    pub fn into_tables(self) -> Vec<Vec<Vec<f64>>> {
        self.tables
    }
}

/// A share of 0 to 1 as a work says how much of it is done. What lies outside is the nearest of the two, and NaN is 0.
pub fn share(done: f64) -> Ppm<u32> {
    // a float cast keeps to the bounds of the integer
    Ppm::new((done.clamp(0.0, 1.0) * 1e6) as u32)
}
