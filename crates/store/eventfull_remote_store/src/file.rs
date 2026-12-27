//! [RemoteStoreFile]: an open file of another PC as a store reads, follows and maps it.

use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_store::{FileStat, ReadWait, StoreFile};
use ww_tape::ByteSource;
use ww_tape_fs::FsError;
use ww_tape_fs::follow::FollowedFile;
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::{Look, MapSource};
use ww_tape_remote::{Reading, RemoteError, RemoteFile};

use crate::Shown;
use crate::error::{fs_error, io_error};

/// How long a read waits before it looks whether it was called back ([ReadWait::end]).
const CALLED_BACK_WITHIN: Duration = Duration::from_millis(20);

/// A [RemoteFile] whose every read waits or not as the thread that makes it reads
/// ([ReadView::read](eventfull_store::ReadView::read)).
#[derive(Clone)]
pub(crate) struct RemoteStoreFile {
    files: Arc<Shown>,
    file: RemoteFile,
    /// Where the store sees it
    path: Arc<Path>,
}

impl RemoteStoreFile {
    pub(crate) fn new(files: &Arc<Shown>, path: &Path, file: RemoteFile) -> Self {
        Self { files: Arc::clone(files), file, path: Arc::from(path) }
    }

    /// What `read` gives of the file, waiting or not as this thread reads now.
    fn read<T>(&self, mut read: impl FnMut(&RemoteFile) -> Result<T, RemoteError>) -> Result<T, RemoteError> {
        if let Some(view) = self.files.view() {
            return read(&self.file.reading(Reading::Present(view)));
        }
        match read(&self.file.reading(Reading::Wait(Duration::ZERO))) {
            Err(RemoteError::Late { .. }) => self.wait(read),
            // the bytes are here, or never come
            done => done,
        }
    }

    /// What `read` gives once its bytes came: late after the files' wait, not here once it is called back.
    fn wait<T>(&self, mut read: impl FnMut(&RemoteFile) -> Result<T, RemoteError>) -> Result<T, RemoteError> {
        let deadline = Instant::now().checked_add(self.files.wait);
        // the newest view's asks are fetched first: before the bytes brought ahead of their use
        let view = self.files.folder.view();
        let range = match read(&self.file.reading(Reading::Present(view.clone()))) {
            Err(RemoteError::NotHere { range }) => range,
            done => return done,
        };
        let Some(wait) = ReadWait::current() else {
            return read(&self.file.reading(Reading::Wait(self.files.wait)));
        };
        if wait.is_ended() {
            return Err(RemoteError::NotHere { range });
        }
        let _lacking = wait.lacking();
        loop {
            let left = deadline.map_or(CALLED_BACK_WITHIN, |d| d.saturating_duration_since(Instant::now()));
            match read(&self.file.reading(Reading::Wait(left.min(CALLED_BACK_WITHIN)))) {
                Err(RemoteError::Late { range, .. }) if wait.is_ended() => return Err(RemoteError::NotHere { range }),
                Err(RemoteError::Late { .. }) if left > CALLED_BACK_WITHIN || deadline.is_none() => {}
                done => return done,
            }
        }
    }
}

impl core::fmt::Debug for RemoteStoreFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RemoteStoreFile").field("path", &self.path).finish_non_exhaustive()
    }
}

impl ByteSource for RemoteStoreFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        Ok(self.file.status().len)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.read(|f| f.read_at(offset, buf)).map_err(|e| fs_error(e, &self.path))
    }
}

impl StoreFile for RemoteStoreFile {
    fn stat(&self) -> Result<FileStat, FsError> {
        Ok(self.files.stat_of(self.file.name(), self.file.generation(), self.file.status().len))
    }
}

impl FollowedFile for RemoteStoreFile {
    fn read_some(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        // the crate gives its error inside an io::Error here
        let some = |f: &RemoteFile| match f.read_some(offset, buf) {
            Ok(n) => Ok(Ok(n)),
            Err(e) => e.downcast::<RemoteError>().map_or_else(|e| Ok(Err(e)), Err),
        };
        self.read(some).map_err(|e| io_error(e, &self.path))?
    }

    fn is_replaced(&self) -> bool {
        FollowedFile::is_replaced(&self.file)
    }
}

/// The cache's file of the blocks is mapped, its holes filled as they are read.
#[cfg(any(unix, windows))]
impl MapSource for RemoteStoreFile {
    /// None: a generation never becomes another.
    type Identity = ();

    fn path(&self) -> &Path {
        &self.path
    }

    fn file(&self) -> &std::fs::File {
        MapSource::file(&self.file)
    }

    fn identity(&self) -> Result<(), FsError> {
        Ok(())
    }

    fn again(&self) -> Result<Self, FsError> {
        Ok(self.clone())
    }

    fn look(&self) -> Result<Look, FsError> {
        Ok(Look { len: self.size()?, modified: None })
    }

    fn is_replaced(&self, (): &()) -> Result<bool, FsError> {
        Ok(FollowedFile::is_replaced(&self.file))
    }

    fn bring(&self, range: core::ops::Range<u64>) -> Result<bool, FsError> {
        self.read(|f| f.bring(range.clone())).map_err(|e| fs_error(e, &self.path))
    }

    fn reserve(&self, len: u64) -> Result<(), FsError> {
        self.file.reserve(len).map_err(|e| fs_error(e, &self.path))
    }

    fn keep(&self) -> Option<Arc<dyn core::any::Any + Send + Sync>> {
        self.file.keep()
    }
}

/// A file read from its first byte on.
pub(crate) struct InOrder {
    file: RemoteStoreFile,
    /// Where the next read starts
    at: u64,
}

impl InOrder {
    pub(crate) fn new(file: RemoteStoreFile) -> Self {
        Self { file, at: 0 }
    }
}

impl Read for InOrder {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read_some(self.at, buf)?;
        self.at += n as u64;
        Ok(n)
    }
}
