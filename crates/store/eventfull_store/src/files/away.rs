//! Bytes a read did not get though nothing is wrong with them: [NotHere] and [LinkError].
//!
//! Files of another PC give one of the two inside the [io::Error] of a read. The store then answers
//! [StoreError::NotHere](crate::StoreError::NotHere) or [StoreError::Link](crate::StoreError::Link), keeps neither as a
//! fact about the file, and finds the bytes at the next read once they are there. [NotHere::of] and [LinkError::of] find
//! them in the error of any crate above that names its cause.

use std::any::Any;
use std::error::Error;
use std::io;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use ww_tape::ReadError;
use ww_tape_fs::FsError;

use crate::sources::PieceError;

/// Bytes of a file that are not on this PC yet, met by a read that does not wait
/// ([ReadView::read](super::ReadView::read)).
///
/// They were asked for, and the same read succeeds once they came. It is neither damage nor a fault of the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotHere {
    /// The file, as the store names it.
    pub path: PathBuf,
    /// The bytes of the file, from the first one missing to past the last.
    pub range: Range<u64>,
}

/// The other PC gave nothing: it is not reached, it refuses, it no longer has these bytes, or they came too late for a
/// read that waited.
///
/// It says nothing of the file's bytes, so nothing is kept of it: the next read asks again.
#[derive(Debug, Clone)]
pub struct LinkError {
    /// The file or folder, as the store names it.
    pub path: PathBuf,
    /// The bytes the read waited for; None when it asked for no bytes, or for a file whose bytes are refused.
    pub range: Option<Range<u64>>,
    /// Why, as the files' own implementation says.
    pub cause: Arc<dyn Error + Send + Sync>,
}

impl NotHere {
    /// The [NotHere] that `error` is or was caused by.
    pub fn of<'e>(error: &'e (dyn Error + 'static)) -> Option<&'e Self> {
        cause_of(error)
    }
}

impl LinkError {
    /// The [LinkError] that `error` is or was caused by.
    pub fn of<'e>(error: &'e (dyn Error + 'static)) -> Option<&'e Self> {
        cause_of(error)
    }

    /// It as the error of a read, of kind `kind`.
    pub fn into_io(self, kind: io::ErrorKind) -> io::Error {
        io::Error::new(kind, self)
    }
}

impl From<NotHere> for io::Error {
    /// Of kind [io::ErrorKind::WouldBlock], which a follower takes for bytes on their way.
    fn from(e: NotHere) -> Self {
        Self::new(io::ErrorKind::WouldBlock, e)
    }
}

/// The first error of type `T` among `error` and its causes.
fn cause_of<'e, T: Error + 'static>(error: &'e (dyn Error + 'static)) -> Option<&'e T> {
    let mut next = Some(error);
    while let Some(e) = next {
        if let Some(found) = e.downcast_ref::<T>() {
            return Some(found);
        }
        // a tape's error does not name its source as its cause
        if let Some(tape) = e.downcast_ref::<ReadError<FsError>>() {
            next = source_of(tape);
            continue;
        }
        if let Some(tape) = e.downcast_ref::<ReadError<PieceError>>() {
            next = source_of(tape);
            continue;
        }
        // an io::Error gives its cause's own cause as its source: the cause itself is asked for
        let inside = e.downcast_ref::<io::Error>().and_then(io::Error::get_ref);
        next = match inside {
            Some(inner) => {
                let inner: &'e (dyn Error + 'static) = inner;
                Some(inner)
            }
            None => e.source(),
        };
    }
    None
}

/// The error of the bytes' source, when that is why a tape doesn't read.
fn source_of<E: Error + 'static>(e: &ReadError<E>) -> Option<&(dyn Error + 'static)> {
    match e {
        ReadError::Source(source) => Some(source),
        _ => None,
    }
}

/// `e` as an error, when it is one a piece of a store gives.
pub(crate) fn as_error(e: &dyn Any) -> Option<&(dyn Error + 'static)> {
    if let Some(e) = e.downcast_ref::<FsError>() {
        return Some(e);
    }
    let e: &(dyn Error + 'static) = e.downcast_ref::<PieceError>()?;
    Some(e)
}

impl core::fmt::Display for NotHere {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}: bytes {} to {} are not here yet", self.path.display(), self.range.start, self.range.end)
    }
}

impl Error for NotHere {}

impl core::fmt::Display for LinkError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}: the other PC gave nothing: {}", self.path.display(), self.cause)
    }
}

impl Error for LinkError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        let cause: &(dyn Error + 'static) = &*self.cause;
        Some(cause)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoreError;

    fn not_here() -> NotHere {
        NotHere { path: "a.wwt".into(), range: 3..9 }
    }

    /// Found through every layer that carries it: an io::Error, the file layer's error, the store's.
    #[test]
    fn it_is_found_in_the_errors_around_it() {
        let io: io::Error = not_here().into();
        assert_eq!(io.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(NotHere::of(&io), Some(&not_here()));
        let fs = FsError::Io { what: "reading", path: "a.wwt".into(), error: io };
        assert_eq!(NotHere::of(&fs), Some(&not_here()));
        assert!(LinkError::of(&fs).is_none());
        let tape = ww_tape::ReadError::Source(fs);
        assert_eq!(NotHere::of(&tape), Some(&not_here()));
        let store = StoreError::read(tape);
        assert!(matches!(&store, StoreError::NotHere(n) if *n == not_here()), "{store:?}");
        assert_eq!(NotHere::of(&store), Some(&not_here()));
    }

    /// An error of the link is neither missing bytes nor a failed read of a disk.
    #[test]
    fn an_error_of_the_link_is_an_answer_of_its_own() {
        let link = LinkError {
            path: "a.wwt".into(),
            range: Some(3..9),
            cause: Arc::new(io::Error::other("down")),
        };
        let e = StoreError::read(link.into_io(io::ErrorKind::NotConnected));
        assert!(matches!(&e, StoreError::Link(l) if l.range == Some(3..9)), "{e:?}");
        assert!(e.is_away() && NotHere::of(&e).is_none());
        let disk = StoreError::read(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(matches!(disk, StoreError::Read(_)) && !disk.is_away());
    }
}
