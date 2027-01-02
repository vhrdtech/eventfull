//! [RemoteStoreFile]: an open file of another PC as a store reads, follows and maps it.

use std::any::Any;
use std::io::{self, Read};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eventfull_store::{FileStat, ReadWait, StoreFile};
use logweaver_marks::{event, kind, span};
use ww_tape::ByteSource;
use ww_tape_fs::FsError;
use ww_tape_fs::follow::FollowedFile;
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::{Look, MapSource};
use ww_tape_remote::{BLOCK_LEN, Reading, RemoteError, RemoteFile};

use crate::error::{fs_error, io_error};
use crate::wants::FolderView;
use crate::{Shown, number_of};

/// How long a read waits before it looks whether it was called back ([ReadWait::end]).
const CALLED_BACK_WITHIN: Duration = Duration::from_millis(20);

/// [RemoteStoreFile::read_to] before the first read: no read starts there.
const NOTHING_READ: u64 = u64::MAX;

/// A [RemoteFile] whose every read waits or not as the thread that makes it reads
/// ([ReadView::read](eventfull_store::ReadView::read)).
#[derive(Clone)]
pub(crate) struct RemoteStoreFile {
    files: Arc<Shown>,
    file: RemoteFile,
    /// [number_of] the file
    no: u64,
    /// Where the store sees it
    path: Arc<Path>,
    /// Where the last read of [FollowedFile::read_some] ended: one that starts there reads the file in order
    read_to: Arc<AtomicU64>,
}

impl RemoteStoreFile {
    pub(crate) fn new(files: &Arc<Shown>, path: &Path, file: RemoteFile) -> Self {
        Self {
            files: Arc::clone(files),
            no: number_of(file.name(), file.generation().as_bytes()),
            file,
            path: Arc::from(path),
            read_to: Arc::new(AtomicU64::new(NOTHING_READ)),
        }
    }

    /// What `read` gives of the file, waiting or not as this thread reads now.
    fn read<T>(&self, mut read: impl FnMut(&RemoteFile) -> Result<T, RemoteError>) -> Result<T, RemoteError> {
        if let Some(view) = self.files.view() {
            let told = self.files.views.told();
            return read(&self.file.reading(Reading::Present(view.view().clone()))).map_err(|e| match e {
                RemoteError::NotHere { range } => {
                    // the read asked for it
                    self.wanted(&view, std::slice::from_ref(&range), told);
                    self.away(range)
                }
                e => e,
            });
        }
        match read(&self.file.reading(Reading::Wait(Duration::ZERO))) {
            Err(RemoteError::Late { .. }) => self.wait(read),
            // the bytes are here, or never come
            done => done,
        }
    }

    /// The bytes of `ranges` that are not here and that `view` did not ask for before, noted as asked for by it now.
    /// `told` is [Views::told](crate::wants::Views::told) from before the look at what is here.
    ///
    /// Where some came meanwhile the listeners are told once more: one that looked after the news of them, and before this
    /// call moved [FolderView::answers], would wait for news that came already.
    fn wanted(&self, view: &FolderView, ranges: &[Range<u64>], told: u64) -> Vec<Range<u64>> {
        let before = view.answers();
        let new = self.want(view, ranges, told);
        if view.answers() != before {
            self.files.teller.tell_soon();
        }
        new
    }

    /// [Self::wanted], with nobody told.
    fn want(&self, view: &FolderView, ranges: &[Range<u64>], told: u64) -> Vec<Range<u64>> {
        let new = view.want(self.no, &self.file, ranges, || self.files.views.told() != told);
        if new.is_empty() {
            return new;
        }
        let bytes: u64 = new.iter().map(|r| r.end.saturating_sub(r.start)).sum();
        event!("store.remote.ask", ranges: u64 = new.len(), bytes: u64);
        if self.files.views.told() != told {
            // some of them may have come before the view was noted to want them: no news tells it
            for range in &new {
                view.look(self.no, range);
            }
        }
        new
    }

    /// Why the bytes `range`, asked for, are not here: nothing is on its way while the other PC is not reached.
    fn away(&self, range: Range<u64>) -> RemoteError {
        match self.files.folder.link_error() {
            Some(link) => RemoteError::Late { range, link: Some(link) },
            None => RemoteError::NotHere { range },
        }
    }

    /// The bytes the other PC lists of the file and the file does not show yet; None for a file it no longer lists.
    fn growing(&self) -> Option<Range<u64>> {
        let listing = self.files.folder.listing();
        let listed = listing.file(self.file.name()).filter(|f| f.generation == *self.file.generation())?;
        let shown = self.file.status().len;
        (shown < listed.len).then_some(shown..listed.len)
    }

    /// Wait until the file shows every byte listed of it, or not, as this thread reads now ([Self::read]).
    pub(crate) fn bring_grown(&self) -> Result<(), RemoteError> {
        let Some(range) = self.growing() else { return Ok(()) };
        if self.files.view().is_some() {
            return Err(self.away(range));
        }
        let bytes = range.end.saturating_sub(range.start);
        let mut marked = span!("store.remote.wait", offset: u64 = range.start, bytes: u64, came: bool = _);
        let got = self.wait_grown();
        marked.field::<kind::Bool, _>("came", &got.is_ok());
        got
    }

    /// [Self::bring_grown] on a thread that waits: late after the files' wait, not here once it is called back.
    fn wait_grown(&self) -> Result<(), RemoteError> {
        let deadline = Instant::now().checked_add(self.files.wait);
        let wait = ReadWait::current();
        let _lacking = wait.as_ref().map(ReadWait::lacking);
        loop {
            // taken before the look: a change after it ends the wait below
            let seen = self.file.status();
            let Some(range) = self.growing() else { return Ok(()) };
            if wait.as_ref().is_some_and(ReadWait::is_ended) {
                return Err(RemoteError::NotHere { range });
            }
            let left = deadline.map_or(CALLED_BACK_WITHIN, |d| d.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return Err(RemoteError::Late { range, link: self.files.folder.link_error() });
            }
            // the list of files may change with the status as it was: looked at again no later than a call back
            self.file.wait_status(&seen, left.min(CALLED_BACK_WITHIN));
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
        let bytes = range.end.saturating_sub(range.start);
        let mut marked = span!("store.remote.wait", offset: u64 = range.start, bytes: u64, came: bool = _);
        let got = self.wait_for(range, deadline, read);
        marked.field::<kind::Bool, _>("came", &got.is_ok());
        got
    }

    /// What `read` gives once the bytes `range`, asked for already, came: by `deadline`, or not at all.
    fn wait_for<T>(
        &self,
        range: Range<u64>,
        deadline: Option<Instant>,
        mut read: impl FnMut(&RemoteFile) -> Result<T, RemoteError>,
    ) -> Result<T, RemoteError> {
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

    fn bring_soon(&self, ranges: &[Range<u64>]) -> Option<Box<dyn Any + Send + Sync>> {
        let view = self.files.folder.view();
        let len = self.file.status().len;
        let inside = ranges.iter().map(|r| r.start.min(r.end.min(len))..r.end.min(len));
        let away: Vec<Range<u64>> = inside.filter(|r| !self.file.is_here(r.clone())).collect();
        if !away.is_empty() {
            let bytes: u64 = away.iter().map(|r| r.end.saturating_sub(r.start)).sum();
            event!("store.remote.ask", ranges: u64 = away.len(), bytes: u64);
        }
        // of one view's asks the newest is fetched first: the last range is asked for first
        for range in ranges.iter().rev() {
            let end = range.end.min(len);
            // an error is no answer to anybody here: the read that needs the bytes meets it too, and tells it
            self.file.ask(&view, range.start.min(end)..end).ok()?;
        }
        // the file with it: the blocks of a file nobody holds open are not fetched
        Some(Box::new((self.file.clone(), view)))
    }

    fn is_here(&self, range: Range<u64>) -> bool {
        self.file.is_here(range)
    }

    /// For the view the thread reads for, else for one of their own that the answer holds. What the view asked for
    /// before and did not get yet is not asked for again.
    fn bring_exact(&self, ranges: &[Range<u64>]) -> Option<Box<dyn Any + Send + Sync>> {
        let view = self.files.view().unwrap_or_else(|| self.files.new_view());
        let len = self.file.status().len;
        let inside = ranges.iter().filter(|r| r.start < r.end && r.end <= len);
        let told = view.looked();
        let new = self.wanted(&view, &inside.cloned().collect::<Vec<_>>(), told);
        // an error is no answer to anybody here: the read that needs the bytes meets it too, and tells it
        if !new.is_empty() && self.file.ask_ranges(view.view(), &new).is_err() {
            view.unwant(self.no, &new);
            return None;
        }
        Some(Box::new((self.file.clone(), view)))
    }
}

impl RemoteStoreFile {
    /// Read from `offset` into `buf`, at most to the end of its block and of the file, and ask for no block after it.
    fn read_in_block(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let block = BLOCK_LEN.get();
        let end = (offset - offset % block).saturating_add(block).min(self.file.status().len);
        let left = usize::try_from(end.saturating_sub(offset)).unwrap_or(usize::MAX);
        let len = left.min(buf.len());
        let Some(part) = buf.get_mut(..len).filter(|p| !p.is_empty()) else {
            return Ok(0);
        };
        self.read(|f| f.read_at(offset, part)).map_err(|e| io_error(e, &self.path))?;
        Ok(len)
    }

    /// [Self::read_in_block], and when it lacks bytes the blocks after it are asked for too.
    fn read_on(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        // the crate gives its error inside an io::Error here
        let some = |f: &RemoteFile| match f.read_some(offset, buf) {
            Ok(n) => Ok(Ok(n)),
            Err(e) => e.downcast::<RemoteError>().map_or_else(|e| Ok(Err(e)), Err),
        };
        self.read(some).map_err(|e| io_error(e, &self.path))?
    }
}

impl FollowedFile for RemoteStoreFile {
    /// Only a read that goes on where the last one ended asks for the blocks after it: the head of a file, or the one
    /// block a follower checks, brings nothing else.
    fn read_some(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let n = if self.read_to.load(Ordering::Relaxed) == offset {
            self.read_on(offset, buf)?
        } else {
            self.read_in_block(offset, buf)?
        };
        self.read_to.store(offset.saturating_add(n as u64), Ordering::Relaxed);
        Ok(n)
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
