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
    /// A file has the name of one of the export's and may not be written over.
    Exists(PathBuf),
    /// The disk would be fuller than an export makes it.
    DiskFull {
        /// The folder on that disk.
        folder: PathBuf,
        /// The bytes an export leaves free.
        kept: u64,
    },
    /// The export failed while its files took their places, and not everything is as it was.
    NotPutBack {
        /// Why it failed.
        cause: Box<Self>,
        /// What is not as it was.
        left: Vec<Left>,
    },
}

/// A target of a failed export that is not as it was.
#[derive(Debug)]
pub struct Left {
    /// The target.
    pub path: PathBuf,
    /// Where its old file is; `None` where there was none, and the target is a new file that was not removed.
    pub old: Option<PathBuf>,
    /// Why it was not put back.
    pub error: std::io::Error,
}

impl fmt::Display for Left {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (path, error) = (self.path.display(), &self.error);
        match &self.old {
            Some(old) => write!(f, "the old {path} is kept as {}, as it was not put back: {error}", old.display()),
            None => write!(f, "{path} is new and was not removed: {error}"),
        }
    }
}

/// Bytes of a GiB.
const GIB: f64 = (1_u64 << 30) as f64;

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => write!(f, "the export was stopped"),
            Self::Module(e) => write!(f, "{e}"),
            Self::Call(e) => write!(f, "the export module failed: {e}"),
            Self::Answer(how) => write!(f, "the export module is faulty: {how}"),
            Self::Source(e) => write!(f, "the data was not read: {e}"),
            Self::Write(e) => write!(f, "the export was not written: {e}"),
            Self::File { doing, path, error } => write!(f, "{} was not {doing}: {error}", path.display()),
            Self::NoFileName(path) => write!(f, "{} names no file", path.display()),
            Self::Exists(path) => write!(f, "{} is there already and was not to be replaced", path.display()),
            Self::DiskFull { folder, kept } => write!(
                f,
                "the disk of {} is nearly full: an export leaves {:.2} GiB of it free. Free some space or choose another disk",
                folder.display(),
                *kept as f64 / GIB
            ),
            Self::NotPutBack { cause, left } => {
                write!(f, "{cause}")?;
                left.iter().try_for_each(|left| write!(f, "; {left}"))
            }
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
            Self::NotPutBack { cause, .. } => Some(cause.as_ref()),
            Self::Stopped | Self::Answer(_) | Self::NoFileName(_) | Self::Exists(_) | Self::DiskFull { .. } => None,
        }
    }
}

impl From<std::io::Error> for ExportError {
    fn from(e: std::io::Error) -> Self {
        Self::Write(e)
    }
}
