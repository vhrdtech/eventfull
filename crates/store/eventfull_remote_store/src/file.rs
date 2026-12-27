//! [RemoteStoreFile]: an open file of another PC as a store reads, follows and maps it.

use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;

use eventfull_store::{FileStat, StoreFile};
use ww_tape::ByteSource;
use ww_tape_fs::FsError;
use ww_tape_fs::follow::FollowedFile;
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::{Look, MapSource};
use ww_tape_remote::RemoteFile;

use crate::Shown;
use crate::error::{again, fs_error};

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

    /// The file as this thread reads it now.
    fn now(&self) -> RemoteFile {
        self.file.reading(self.files.reading())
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
        self.now().read_at(offset, buf).map_err(|e| fs_error(e, &self.path))
    }
}

impl StoreFile for RemoteStoreFile {
    fn stat(&self) -> Result<FileStat, FsError> {
        Ok(self.files.stat_of(self.file.name(), self.file.generation(), self.file.status().len))
    }
}

impl FollowedFile for RemoteStoreFile {
    fn read_some(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.now().read_some(offset, buf).map_err(|e| again(e, &self.path))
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
        self.now().bring(range).map_err(|e| fs_error(e, &self.path))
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
