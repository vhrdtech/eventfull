//! A lock on a project file that keeps every writer out while a move runs.

use std::fs::File;
use std::path::Path;

use crate::{Error, MoveError};

/// A lock on a project file that keeps every writer out, released when dropped.
///
/// It takes what eventfull's writers take, so neither this process nor another opens the project to write while it is
/// held, and readers read on:
///
/// - On unix it is an `flock` lock on the open file.
/// - On Windows the file is opened sharing reads and deletes but not writes, as `ww_tape`'s writer opens it: an open
///   to write is refused while it is held, and it is refused while a writer has the file open. A lock there
///   ([`File::try_lock`]) would lock every byte of the file and keep readers out too, the move's own copy included.
#[derive(Debug)]
pub struct ProjectLock {
    _locked: File,
}

impl ProjectLock {
    /// Locks the project file `file`.
    ///
    /// # Errors
    ///
    /// [`MoveError::Busy`] while an open of it writes it, and the errors of opening it.
    pub fn take(file: &Path) -> Result<Self, Error> {
        let io_error = |source| Error::Io { path: file.to_owned(), source };
        let busy = || Error::Move(MoveError::Busy { path: file.to_owned() });
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            /// `FILE_SHARE_READ | FILE_SHARE_DELETE`: readers may open the file, a writer may not.
            const SHARE_READ_DELETE: u32 = 0x1 | 0x4;
            /// `ERROR_SHARING_VIOLATION`: another open of the file writes it.
            const SHARING_VIOLATION: i32 = 32;
            match std::fs::OpenOptions::new().read(true).share_mode(SHARE_READ_DELETE).open(file) {
                Ok(opened) => Ok(Self { _locked: opened }),
                Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => Err(busy()),
                Err(source) => Err(io_error(source)),
            }
        }
        #[cfg(not(windows))]
        {
            let opened = File::open(file).map_err(io_error)?;
            match opened.try_lock() {
                Ok(()) => Ok(Self { _locked: opened }),
                Err(std::fs::TryLockError::WouldBlock) => Err(busy()),
                Err(std::fs::TryLockError::Error(source)) => Err(io_error(source)),
            }
        }
    }
}
