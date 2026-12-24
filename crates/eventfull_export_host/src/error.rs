//! Why an export ends early.

use core::error::Error;
use core::fmt;
use std::path::PathBuf;

use eventfull_export_api::ExportErrorOwned;
use wire_weaver::call;

/// Whatever stops a source from reading, of the source's own type.
pub type SourceError = Box<dyn Error + Send + Sync>;

/// Why an export ended without its files.
#[derive(Debug)]
#[non_exhaustive]
pub enum ExportError {
    /// It was asked to stop.
    Stopped,
    /// The module refuses, or met a limit of the format.
    Module(ExportErrorOwned),
    /// The module was not reached, or did not answer.
    Call(call::Error),
    /// The module answered against the contract: how.
    Answer(String),
    /// The source failed to read.
    Source(SourceError),
    /// The output refused the bytes.
    Write(std::io::Error),
    /// The file system refused a step on `path`.
    File {
        /// What was not done: `created`, `put in place`.
        doing: &'static str,
        /// The file.
        path: PathBuf,
        /// Why.
        error: std::io::Error,
    },
    /// The path names no file.
    NoFileName(PathBuf),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => write!(f, "the export was stopped"),
            Self::Module(e) => write!(f, "{e}"),
            Self::Call(e) => write!(f, "the export module did not answer: {e}"),
            Self::Answer(how) => write!(f, "the export module is faulty: {how}"),
            Self::Source(e) => write!(f, "the data was not read: {e}"),
            Self::Write(e) => write!(f, "the export was not written: {e}"),
            Self::File { doing, path, error } => write!(f, "{} was not {doing}: {error}", path.display()),
            Self::NoFileName(path) => write!(f, "{} names no file", path.display()),
        }
    }
}

impl Error for ExportError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Module(e) => Some(e),
            Self::Call(e) => Some(e),
            Self::Source(e) => Some(e.as_ref()),
            Self::Write(e) | Self::File { error: e, .. } => Some(e),
            Self::Stopped | Self::Answer(_) | Self::NoFileName(_) => None,
        }
    }
}

impl From<std::io::Error> for ExportError {
    fn from(e: std::io::Error) -> Self {
        Self::Write(e)
    }
}
