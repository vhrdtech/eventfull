//! An answer nobody vouches for, made safe to show.

use core::fmt;

use eventfull_look::Severity;
use eventfull_module_api::one_line;

use crate::{
    BatchItemOwned, BatchOwned, Colour, DETAILS_MAX, DetailRowOwned, ROW_NAME_MAX, SUMMARY_ROWS_MAX, ShownBatchOwned, ShownItemOwned,
    SummaryOwned, TEXT_MAX, UNIT_MAX,
};

/// What is wrong with an answer as a whole. What is wrong with a single text is cleaned instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShownFault {
    /// It has another number of items than the batch.
    Items {
        /// How many it has.
        has: usize,
        /// How many the batch has.
        due: usize,
    },
    /// An item has more than [DETAILS_MAX] rows, or a summary more than [SUMMARY_ROWS_MAX].
    Rows {
        /// How many it has.
        has: usize,
        /// How many it may have.
        max: usize,
    },
}

impl fmt::Display for ShownFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Items { has, due } => write!(f, "{has} items were shown of {due}"),
            Self::Rows { has, max } => write!(f, "{has} rows, at most {max} fit the card"),
        }
    }
}

impl core::error::Error for ShownFault {}

impl ShownBatchOwned {
    /// The answer to a batch of `due` items as an app can show it: texts are one line, cut to their limits, without
    /// characters that mislead. A number that is none, a blank row name and a colour of a newer version are left out.
    ///
    /// # Errors
    ///
    /// It is no answer to that batch, or an item has too many rows.
    pub fn cleaned(self, due: usize) -> Result<Self, ShownFault> {
        let has = self.items.len();
        if has != due {
            return Err(ShownFault::Items { has, due });
        }
        let items = self.items.into_iter().map(ShownItemOwned::cleaned);
        Ok(Self { items: items.collect::<Result<_, _>>()? })
    }
}

impl ShownItemOwned {
    /// An item that shows `label` and nothing else.
    pub fn of(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            short: String::new(),
            colour: None,
            severity: Severity::Normal,
            row: None,
            value: None,
            details: Vec::new(),
        }
    }

    fn cleaned(self) -> Result<Self, ShownFault> {
        let severity = match self.severity {
            Severity::Unknown(_) => Severity::Normal,
            known => known,
        };
        Ok(Self {
            label: one_line(self.label, TEXT_MAX),
            short: one_line(self.short, TEXT_MAX),
            colour: self.colour.filter(|colour| !matches!(colour, Colour::Unknown(_))),
            severity,
            row: self.row.map(|row| one_line(row, ROW_NAME_MAX)).filter(|row| !row.is_empty()),
            value: self.value.filter(|value| value.number.is_finite()).map(|mut value| {
                value.unit = one_line(value.unit, UNIT_MAX);
                value
            }),
            details: rows(self.details, DETAILS_MAX)?,
        })
    }
}

impl SummaryOwned {
    /// The summary as an app can show it, cleaned as [ShownBatchOwned::cleaned] says.
    ///
    /// # Errors
    ///
    /// It has too many rows.
    pub fn cleaned(self) -> Result<Self, ShownFault> {
        Ok(Self { rows: rows(self.rows, SUMMARY_ROWS_MAX)? })
    }
}

fn rows(rows: Vec<DetailRowOwned>, max: usize) -> Result<Vec<DetailRowOwned>, ShownFault> {
    if rows.len() > max {
        return Err(ShownFault::Rows { has: rows.len(), max });
    }
    let cleaned = rows.into_iter().map(|row| DetailRowOwned {
        name: one_line(row.name, TEXT_MAX),
        value: one_line(row.value, TEXT_MAX),
        unit: one_line(row.unit, UNIT_MAX),
    });
    Ok(cleaned.collect())
}

/// Why items cannot be shown, as an app can show it: one line, cut to [REASON_MAX](crate::REASON_MAX), without characters
/// that mislead.
pub fn reason(why: String) -> String {
    one_line(why, crate::REASON_MAX)
}

impl BatchOwned {
    /// Whether it is within the limits: the number of items, the bytes of each and of all.
    pub fn fits(&self) -> bool {
        let bytes = |item: &BatchItemOwned| item.payload.len();
        self.items.len() <= crate::ITEMS_MAX
            && self.items.iter().all(|item| bytes(item) <= crate::ITEM_BYTES_MAX)
            && self.items.iter().map(bytes).sum::<usize>() <= crate::BATCH_BYTES_MAX
    }
}
