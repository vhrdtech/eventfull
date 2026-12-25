//! How the other side broke the contract of readers.

use core::fmt;

use eventfull_table_api::Breach;
#[cfg(feature = "std")]
use eventfull_table_api::JobErrorOwned;

use crate::Ask;

/// How the other side broke the contract. No variant holds a text of the other side, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadBreach {
    /// In what every contract of tables has.
    Table(Breach),
    /// The module asks for no bytes, for more than [ASK_BYTES_MAX](crate::ASK_BYTES_MAX), or past the end of the file.
    Ask {
        /// What it asks for.
        ask: Ask,
        /// The bytes of the file.
        size: u64,
    },
    /// The module reads the file over and over, see [PASSES_MAX](crate::PASSES_MAX).
    AskedTooMuch {
        /// The most it may ask for in all.
        max: u64,
    },
    /// The host gives other bytes than those asked for.
    Given {
        /// How many it gives.
        given: u64,
        /// How many were asked for.
        asked: u64,
    },
    /// The name of the file is none, or has a folder in it.
    FileName,
}

impl fmt::Display for ReadBreach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Table(breach) => breach.fmt(f),
            Self::Ask { ask, size } => write!(f, "{} bytes at {} asked for of a file of {size}", ask.len, ask.at),
            Self::AskedTooMuch { max } => write!(f, "more than {max} bytes asked for: the file is read over and over"),
            Self::Given { given, asked } => write!(f, "{given} bytes given where {asked} were due"),
            Self::FileName => f.write_str("the name of the file cannot be used"),
        }
    }
}

impl core::error::Error for ReadBreach {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Table(breach) => Some(breach),
            _ => None,
        }
    }
}

impl From<Breach> for ReadBreach {
    fn from(breach: Breach) -> Self {
        Self::Table(breach)
    }
}

#[cfg(feature = "std")]
impl From<ReadBreach> for JobErrorOwned {
    /// What a module answers a host that broke the contract.
    fn from(breach: ReadBreach) -> Self {
        Self::BadCall { reason: format!("The app broke the contract: {breach}.") }
    }
}
