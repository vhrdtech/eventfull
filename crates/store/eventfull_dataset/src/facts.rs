//! What a whole column holds, in short.

use crate::{RowCount, Values};

/// What a column holds: how many cells are missing, and its range.
///
/// The counts are of every row, not of the rows a plot picked, so "3 values at or below 0" is true at any width.
///
/// ```
/// use eventfull_dataset::{ColumnFacts, Values};
///
/// let mut facts = ColumnFacts::default();
/// facts.add(&Values::Numbers(vec![-1.0, f64::NAN, 4.0]));
/// assert_eq!((facts.rows.get(), facts.missing.get(), facts.not_positive.get()), (3, 1, 1));
/// assert_eq!((facts.least, facts.most, facts.least_positive), (Some(-1.0), Some(4.0), Some(4.0)));
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ColumnFacts {
    /// The rows looked at.
    pub rows: RowCount,
    /// The rows without a cell.
    pub missing: RowCount,
    /// The infinite numbers: neither missing nor in the range below.
    pub infinite: RowCount,
    /// The finite numbers at or below 0, which a log axis has no place for.
    pub not_positive: RowCount,
    /// The least finite number; None where there is none, and for a column of another kind.
    pub least: Option<f64>,
    /// The greatest finite number.
    pub most: Option<f64>,
    /// The least finite number above 0, where a log axis can begin.
    pub least_positive: Option<f64>,
}

impl ColumnFacts {
    /// Takes in more cells of the column.
    pub fn add(&mut self, values: &Values) {
        self.rows += RowCount::new(values.len() as u64);
        let missing = match values {
            Values::Numbers(v) => {
                for number in v {
                    self.add_number(*number);
                }
                return;
            }
            Values::Dates(v) => v.iter().filter(|v| v.is_none()).count(),
            Values::Times(v) => v.iter().filter(|v| v.is_none()).count(),
            Values::Texts(v) => v.iter().filter(|v| v.is_none()).count(),
        };
        self.missing += RowCount::new(missing as u64);
    }

    /// Takes in one number, its row counted already.
    fn add_number(&mut self, v: f64) {
        let one = RowCount::new(1);
        if v.is_nan() {
            self.missing += one;
        } else if v.is_infinite() {
            self.infinite += one;
        } else {
            self.least = Some(self.least.map_or(v, |least| least.min(v)));
            self.most = Some(self.most.map_or(v, |most| most.max(v)));
            if v > 0.0 {
                self.least_positive = Some(self.least_positive.map_or(v, |least| least.min(v)));
            } else {
                self.not_positive += one;
            }
        }
    }
}
