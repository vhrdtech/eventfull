//! A [RemoteError] as the store reads it.

use std::io;
use std::path::Path;
use std::sync::Arc;

use eventfull_store::{LinkError, NotHere};
use ww_tape_fs::FsError;
use ww_tape_remote::RemoteError;

/// Why the file at `path` gave nothing: [NotHere], or [LinkError], or the plain error a local file would give, for a file
/// that is not there and a read past the end.
pub(crate) fn io_error(e: RemoteError, path: &Path) -> io::Error {
    let (range, kind) = match &e {
        RemoteError::NotHere { range } => return NotHere { path: path.to_path_buf(), range: range.clone() }.into(),
        RemoteError::NotListed(_) | RemoteError::PastEnd { .. } => return e.into(),
        RemoteError::Late { range, .. } => (Some(range.clone()), io::ErrorKind::TimedOut),
        // never NotFound: the store takes that for a file that was removed
        _ => (None, io::ErrorKind::NotConnected),
    };
    LinkError { path: path.to_path_buf(), range, cause: Arc::new(e) }.into_io(kind)
}

/// [io_error] of the [RemoteError] inside `e`; `e` itself when there is none.
pub(crate) fn again(e: io::Error, path: &Path) -> io::Error {
    match e.downcast::<RemoteError>() {
        Ok(e) => io_error(e, path),
        Err(e) => e,
    }
}

/// [io_error] as the file layer's error of a read.
pub(crate) fn fs_error(e: RemoteError, path: &Path) -> FsError {
    FsError::Io {
        what: "reading the file",
        path: path.to_path_buf(),
        error: io_error(e, path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ww_tape_remote::TransportError;

    #[test]
    fn each_error_is_the_answer_it_stands_for() {
        let path = Path::new("/r/p.wwt");
        let not_here = io_error(RemoteError::NotHere { range: 4..8 }, path);
        assert_eq!(NotHere::of(&not_here).map(|n| n.range.clone()), Some(4..8));
        assert!(LinkError::of(&not_here).is_none(), "bytes on their way are no fault");

        let gone = io_error(RemoteError::Transport(TransportError::Gone), path);
        assert!(LinkError::of(&gone).is_some(), "the other PC gave nothing");
        assert_ne!(gone.kind(), io::ErrorKind::NotFound, "the file is not removed");
        let late = io_error(RemoteError::Late { range: 1..2, link: None }, path);
        assert_eq!(LinkError::of(&late).and_then(|l| l.range.clone()), Some(1..2));

        let absent = io_error(RemoteError::NotListed("p".to_owned()), path);
        assert_eq!(absent.kind(), io::ErrorKind::NotFound);
        assert!(LinkError::of(&absent).is_none(), "the other PC answered: no such file");
    }
}
