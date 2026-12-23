//! Comment threads (MRK-4) written as Markdown, CSV and JSON, and time-only threads read from CSV.
//!
//! An [Export] writes the threads a refreshed [CommentView] holds, so the view's filter is the export's. [markdown()],
//! [csv()] and [json()] are its three forms. [import_csv] puts the time-only threads of a CSV as new threads, all by one
//! entry, so one undo takes the import back.

mod csv_in;
mod csv_out;
mod json;
mod markdown;
mod time;

use core::error::Error;
use core::fmt;

use eventfull_core::ClockKey;
use eventfull_store::StoreError;
use eventfull_time::Clock;
use eventfull_view::comments::CommentView;

pub use csv_in::{CSV_BYTES_MAX, CSV_COLUMNS_MAX, CsvThread, ImportError, Imported, RowError, Skipped, import_csv, read_csv};
pub use csv_out::csv;
pub use json::{
    AnchorDoc, AnchorDocOwned, CommentDoc, CommentDocOwned, SOURCE_API_HASH, SOURCE_BUNDLE, ThreadDoc, ThreadDocOwned, ThreadsDoc,
    ThreadsDocOwned, json,
};
pub use markdown::{ITEMS_DESCRIBED_MAX, markdown};
pub use time::{parse_seconds, seconds, utc_of_wall};

/// What to export: the threads `view` holds, their times on `clock`.
#[derive(Debug, Clone, Copy)]
pub struct Export<'a> {
    /// A view refreshed against the store: the threads its filter passes, each placed on its clock.
    pub view: &'a CommentView,
    /// The view's clock.
    pub clock: &'a Clock,
}

impl Export<'_> {
    /// Refused when [Self::clock] is not the clock the view places threads on.
    fn check(&self) -> Result<(), ExportError> {
        let (view, clock) = (self.view.clock(), self.clock.key());
        if view == clock {
            Ok(())
        } else {
            Err(ExportError::OtherClock { view, clock })
        }
    }
}

/// Why an export was refused.
#[derive(Debug)]
pub enum ExportError {
    /// The clock given is not the one the view places threads on.
    OtherClock { view: ClockKey, clock: ClockKey },
    /// The store failed to read what a thread names.
    Store(StoreError),
    /// The CSV writer failed.
    Csv(::csv::Error),
    /// The threads did not encode.
    Encode(shrink_wrap::Error),
    /// The JSON codec refused the threads.
    Json(ww_json::JsonError),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OtherClock { view, clock } => write!(f, "the view places threads on clock {view:?}, not on {clock:?}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Csv(e) => write!(f, "{e}"),
            Self::Encode(e) => write!(f, "the threads do not encode: {e:?}"),
            Self::Json(e) => write!(f, "{e}"),
        }
    }
}

impl Error for ExportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Csv(e) => Some(e),
            Self::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for ExportError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<::csv::Error> for ExportError {
    fn from(e: ::csv::Error) -> Self {
        Self::Csv(e)
    }
}

impl From<shrink_wrap::Error> for ExportError {
    fn from(e: shrink_wrap::Error) -> Self {
        Self::Encode(e)
    }
}

impl From<ww_json::JsonError> for ExportError {
    fn from(e: ww_json::JsonError) -> Self {
        Self::Json(e)
    }
}
