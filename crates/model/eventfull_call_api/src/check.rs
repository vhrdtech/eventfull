//! A call within its limits.

use core::fmt;

use eventfull_module_api::{ColumnOwned, Element, FitsOwned, GROUPS_MAX, INITIAL_MAX, NAME_MAX};
use eventfull_table_api::COLUMNS_MAX;
use eventfull_time::{Clock, ClockError};
use shrink_wrap::SerializeShrinkWrapOwned;

use crate::{CALLED_MAX, CalledOwned, ClickedOwned, SPANS_MAX};

/// Why a call is not sent, or not taken. Each is a sentence for the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CalledFault {
    /// More than [SPANS_MAX] stretches are selected.
    Spans {
        /// How many.
        has: usize,
    },
    /// The table has more than [COLUMNS_MAX] columns.
    Columns {
        /// How many.
        has: usize,
    },
    /// The name or the unit of a column is longer than [NAME_MAX].
    ColumnName {
        /// The column's place in the table.
        column: usize,
    },
    /// The track is of a kind that this version does not know, or more than one kind is given.
    Track,
    /// The clock of a selection can't be one.
    Clock(ClockError),
    /// What was clicked is of a kind that this version does not know.
    Newer,
    /// There are more settings than allowed, or one is too long.
    Settings,
    /// The whole is longer than [CALLED_MAX].
    TooLong {
        /// Its bytes.
        len: usize,
    },
    /// It has no wire form.
    Unwritten(shrink_wrap::Error),
}

impl fmt::Display for CalledFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spans { has } => write!(f, "{has} stretches are selected, and a module takes {SPANS_MAX} at most: select fewer"),
            Self::Columns { has } => write!(f, "the table has {has} columns, and a module takes {COLUMNS_MAX} at most"),
            Self::ColumnName { column } => {
                write!(f, "the name or the unit of column {} is too long for a module", column.saturating_add(1))
            }
            Self::Track => f.write_str("the kind of this track can't be told to a module"),
            Self::Clock(cause) => write!(f, "the clock of the selection can't be told to a module: {cause}"),
            Self::Newer => f.write_str("what was clicked is of a kind newer than the module: update the module"),
            Self::Settings => f.write_str("the settings are too large for a module"),
            Self::TooLong { len } => {
                write!(f, "what was clicked and the settings take {len} bytes, and a module takes {CALLED_MAX} at most")
            }
            Self::Unwritten(_) => f.write_str("what was clicked can't be written for a module"),
        }
    }
}

impl core::error::Error for CalledFault {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Unwritten(cause) => Some(cause),
            _ => None,
        }
    }
}

impl CalledOwned {
    /// Whether the call is within all limits: those of its parts and that of the whole.
    ///
    /// # Errors
    ///
    /// The first limit it breaks.
    pub fn check(&self) -> Result<(), CalledFault> {
        self.clicked.check()?;
        if self.settings.len() > GROUPS_MAX || self.settings.iter().any(|group| group.value.len() > INITIAL_MAX) {
            return Err(CalledFault::Settings);
        }
        let len = self.to_ww_bytes_owned().map_err(CalledFault::Unwritten)?.len();
        if len > CALLED_MAX {
            Err(CalledFault::TooLong { len })
        } else {
            Ok(())
        }
    }
}

impl ClickedOwned {
    fn check(&self) -> Result<(), CalledFault> {
        match self {
            Self::Nothing | Self::Device { .. } => Ok(()),
            Self::Lane { track } => one_kind(track),
            Self::Selection { track, clock, spans } => {
                one_kind(track)?;
                Clock::try_from(clock).map_err(CalledFault::Clock)?;
                if spans.len() > SPANS_MAX {
                    return Err(CalledFault::Spans { has: spans.len() });
                }
                Ok(())
            }
            Self::Table { columns, rows: _ } => {
                if columns.len() > COLUMNS_MAX {
                    return Err(CalledFault::Columns { has: columns.len() });
                }
                let long = |column: &ColumnOwned| column.name.len() > NAME_MAX || column.unit.len() > NAME_MAX;
                columns.iter().position(long).map_or(Ok(()), |column| Err(CalledFault::ColumnName { column }))
            }
            Self::Newer(_) => Err(CalledFault::Newer),
        }
    }
}

/// Whether `track` is one kind of track, not a list of what would fit.
fn one_kind(track: &FitsOwned) -> Result<(), CalledFault> {
    let is_one = match track {
        FitsOwned::Events { types } => types.len() <= 1,
        FitsOwned::Series { elements } => elements.len() <= 1 && !matches!(elements.first(), Some(Element::Newer(_))),
        FitsOwned::Newer(_) => false,
    };
    if is_one { Ok(()) } else { Err(CalledFault::Track) }
}
