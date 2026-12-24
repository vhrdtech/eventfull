//! Why an export ends early.

use core::error::Error;
use core::fmt;
use std::path::PathBuf;

use crate::{BlockError, HeadError, OptionsError, RowError, Unfit};

/// Whatever stops a source from reading, of the source's own type.
pub type SourceError = Box<dyn Error + Send + Sync>;

/// Why an export ended without its file.
#[derive(Debug)]
pub enum ExportError {
    /// It was asked to stop.
    Stopped,
    /// The options contradict each other.
    Options(OptionsError),
    /// The table has no column, or too many.
    Head(HeadError),
    /// A row does not fit its table.
    Row(RowError),
    /// The format does not take such samples.
    Unfit(Unfit),
    /// A block of samples is not what its head says.
    Block(BlockError),
    /// The source failed to read.
    Source(SourceError),
    /// The output refused the bytes.
    Write(std::io::Error),
    /// The file system refused a step on `path`.
    File {
        doing: &'static str,
        path: PathBuf,
        error: std::io::Error,
    },
    /// The path names no file.
    NoFileName(PathBuf),
    /// The table is larger than the format holds: the limit as text, such as `1048575 rows a sheet`.
    TooLarge(&'static str),
    /// The format's own encoder failed.
    Encode(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => write!(f, "the export was stopped"),
            Self::Options(e) => write!(f, "{e}"),
            Self::Head(e) => write!(f, "{e}"),
            Self::Row(e) => write!(f, "{e}"),
            Self::Unfit(e) => write!(f, "{e}"),
            Self::Block(e) => write!(f, "{e}"),
            Self::Source(e) => write!(f, "the data was not read: {e}"),
            Self::Write(e) => write!(f, "the export was not written: {e}"),
            Self::File { doing, path, error } => write!(f, "{} was not {doing}: {error}", path.display()),
            Self::NoFileName(path) => write!(f, "{} names no file", path.display()),
            Self::TooLarge(limit) => write!(f, "the format holds at most {limit}"),
            Self::Encode(e) => write!(f, "the format refused the data: {e}"),
        }
    }
}

impl Error for ExportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Options(e) => Some(e),
            Self::Head(e) => Some(e),
            Self::Row(e) => Some(e),
            Self::Unfit(e) => Some(e),
            Self::Block(e) => Some(e),
            Self::Source(e) | Self::Encode(e) => Some(e.as_ref()),
            Self::Write(e) | Self::File { error: e, .. } => Some(e),
            Self::Stopped | Self::NoFileName(_) | Self::TooLarge(_) => None,
        }
    }
}

impl From<std::io::Error> for ExportError {
    fn from(e: std::io::Error) -> Self {
        Self::Write(e)
    }
}

impl From<OptionsError> for ExportError {
    fn from(e: OptionsError) -> Self {
        Self::Options(e)
    }
}

impl From<HeadError> for ExportError {
    fn from(e: HeadError) -> Self {
        Self::Head(e)
    }
}

impl From<Unfit> for ExportError {
    fn from(e: Unfit) -> Self {
        Self::Unfit(e)
    }
}

impl From<BlockError> for ExportError {
    fn from(e: BlockError) -> Self {
        Self::Block(e)
    }
}

impl From<RowError> for ExportError {
    fn from(e: RowError) -> Self {
        Self::Row(e)
    }
}
