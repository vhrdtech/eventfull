//! A run file streamed over a byte stream: written on one process or PC, received whole on another, each stretch
//! checked by its close's hash before it reaches the copy.
//!
//! A run file ([eventfull_store::RunFile]) is a project file and its stream files. ww_tape closes each piece with a
//! close record that states the BLAKE3 hash of its bytes, and a tail; bytes up to a tail never change. The
//! [RunSender] walks each file as it grows and sends only those closed stretches; the [RunReceiver] stages a stretch
//! beside its copy, verifies it ([ww_tape::TapeReader::verify]: the hash, the index, the link to the piece before it,
//! the owner), and only then appends it to the copy and syncs it. The copy holds verified bytes only, so a store may
//! read it while it grows: [Store::refer](eventfull_store::Store::refer) and
//! [Store::put_from](eventfull_store::Store::put_from) show its run, [Store::refresh_references] reads on.
//!
//! How often a stretch closes is the writer's choice: [RunOptions::cut](eventfull_store::RunOptions::cut) (an interval
//! bounds the delay), or [ProjectFile::cut](eventfull_store::ProjectFile::cut).
//!
//! The receiver opens every connection with a hello naming, per file, its verified end and the tail there. The sender
//! goes on from there when its own file has that tail at that end, else refuses ([StreamError::Diverged]): a stretch
//! is never lost or sent twice, also when the stream, the sender or the receiver dies. Stream files go before the
//! project file in each round, so the project file never names a stretch of a stream file still on its way.
//!
//! No transport: [frame] says the bytes, [RunSender] and [RunReceiver] take and give whole frames, and
//! [send_blocking] and [receive_blocking] drive them over [std::io::Read] and [std::io::Write].

mod blocking;
mod files;
pub mod frame;
mod receive;
mod send;

use std::path::{Path, PathBuf};

use eventfull_core::ProjectId;
use eventfull_store::StoreError;

pub use blocking::{SendWait, receive_blocking, send_blocking};
pub use frame::{FileName, Frame, FrameError, Frames};
pub use receive::{Arrived, RECEIVING_DIR, ReceiveOptions, RunReceiver, STRETCH_BYTES_MAX_DEFAULT};
pub use send::{RunSender, SendOptions};

/// Why a stream stopped.
#[derive(Debug)]
#[non_exhaustive]
pub enum StreamError {
    /// A file operation failed.
    Io { what: &'static str, path: PathBuf, error: std::io::Error },
    /// A frame doesn't decode.
    Frame(FrameError),
    /// A file being verified doesn't read.
    Read { path: PathBuf, error: ww_tape::ReadError<std::io::Error> },
    /// The store refused.
    Store(StoreError),
    /// The sender's file at `path` is not the one the receiver holds a prefix of: it was written anew, or the receiver's
    /// copy is of another file. The copy must start again in a new place.
    Diverged { path: PathBuf },
    /// A stretch of `file` that arrived failed its check, and why; the copy keeps what it had.
    Unverified { file: FileName, why: String },
    /// A frame out of turn, or at the wrong offset.
    Protocol(&'static str),
    /// The run file is of project `found`, not `expected`.
    OtherProject { expected: ProjectId, found: ProjectId },
    /// Past a limit: more than [frame::FILES_MAX] files, a stretch past [ReceiveOptions::stretch_bytes_max], a frame
    /// size outside [frame::FRAME_BYTES_MIN] and [frame::FRAME_BYTES_MAX].
    TooLarge { what: &'static str },
    /// The run file was finished with bytes after the last tail of the file at `path`: a stretch no close covers,
    /// which would never be sent.
    Unclosed { path: PathBuf },
    /// The other end refused, and why.
    Peer(String),
    /// The copy at `path` can't be received into: another receiver holds it, or it is no receiver's copy.
    Dest { path: PathBuf, why: &'static str },
}

impl core::fmt::Display for StreamError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Io { what, path, error } => write!(f, "{what} {}: {error}", path.display()),
            Self::Frame(e) => write!(f, "{e}"),
            Self::Read { path, error } => write!(f, "reading {}: {error}", path.display()),
            Self::Store(e) => write!(f, "{e}"),
            Self::Diverged { path } => write!(f, "{} is not the file the receiver holds a prefix of", path.display()),
            Self::Unverified { file, why } => write!(f, "a stretch of {file:?} failed its check: {why}"),
            Self::Protocol(why) => write!(f, "a frame out of turn: {why}"),
            Self::OtherProject { expected, found } => write!(f, "the run file is of project {found:?}, not {expected:?}"),
            Self::TooLarge { what } => write!(f, "past a limit: {what}"),
            Self::Unclosed { path } => write!(f, "{} ends in bytes no close covers", path.display()),
            Self::Peer(why) => write!(f, "the other end refused: {why}"),
            Self::Dest { path, why } => write!(f, "{}: {why}", path.display()),
        }
    }
}

impl core::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Frame(e) => Some(e),
            Self::Read { error, .. } => Some(error),
            Self::Store(e) => Some(e),
            _ => None,
        }
    }
}

impl From<FrameError> for StreamError {
    fn from(e: FrameError) -> Self {
        Self::Frame(e)
    }
}

impl From<StoreError> for StreamError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// A file operation's failure on `path`.
pub(crate) fn io(what: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> StreamError {
    let path = path.to_path_buf();
    move |error| StreamError::Io { what, path, error }
}
