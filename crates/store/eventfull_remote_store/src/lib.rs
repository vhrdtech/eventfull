//! A project on another PC, opened to read as one on this PC is: [RemoteStoreFiles] gives a store the files of a
//! [RemoteFolder].
//!
//! [StoreOptions::files](eventfull_store::StoreOptions::files) takes them, and
//! [Store::open_read](eventfull_store::Store::open_read) then opens, follows and maps every file through the folder:
//! the project file, its stream files and pieces, and the projects it references in the folder. An open to write is
//! refused ([Refused::NotWritable](eventfull_store::Refused::NotWritable)). A project with a
//! [need](eventfull_store::needs) the store's options do not list is refused as one on this PC is, at the opening and while
//! it is followed. The home that gives the files asks nothing: what reads them knows what it understands.
//!
//! # Waiting or not
//!
//! A read waits for bytes that are not here, at most the time given to [RemoteStoreFiles::open]: an opening and a player
//! read so, on a thread that may wait. Inside [ReadView::read] a read answers at once, with
//! [StoreError::NotHere](eventfull_store::StoreError::NotHere) and the range it lacks, and asks for it. The follower's
//! thread of a store reads so too, and goes on when the bytes came. A read that waits inside
//! [ReadWait::read](eventfull_store::ReadWait::read) can be called back, such as a player's at a seek.
//!
//! When the other PC gives nothing, a read gives [StoreError::Link](eventfull_store::StoreError::Link). Neither answer
//! is damage and neither is kept: what was read before still reads, and the same read asks again.
//!
//! # Which file it is
//!
//! A file is told by its name and [Generation]. One the other PC replaced, such as by a compaction, has a
//! new number ([FileStat::id]), so the store reads it anew. A file that grows keeps its number.
//!
//! Feature `fakes` gives `FakeHome`, another PC in memory.

mod chain;
mod error;
#[cfg(feature = "fakes")]
mod fake;
mod file;
mod teller;
mod wants;

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

#[cfg(any(unix, windows))]
use eventfull_store::MapTape;
use eventfull_store::{
    FileId, FileKind, FileStat, FollowChain, LinkError, Listing, OnArrival, OverHoles, ReadView, StoreFile, StoreFiles, Volume,
};
use ww_tape_fs::FsError;
use ww_tape_fs::follow::{ChainFollower, FollowError, FollowFrom, FollowOptions};
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::{MapError, MappedTape};
use ww_tape_remote::{BlockCache, Generation, OnNews, Reading, RemoteError, RemoteFolder, RemoteOptions, Transport};

use crate::chain::RemoteStoreChain;
use crate::error::io_error;
#[cfg(feature = "fakes")]
pub use crate::fake::{Bell, FakeHome, LONG};
use crate::file::{InOrder, RemoteStoreFile};
use crate::teller::Teller;
use crate::wants::{FolderView, Noted, Views};

/// The files of a [RemoteFolder] as the files of a store that is read; see the [crate docs](crate).
///
/// The folder's names, parted by `/`, are shown as paths under one path of the caller's choice, where nothing needs to
/// be. A name with a part that is no plain file name, such as `..`, is not shown.
#[derive(Clone)]
pub struct RemoteStoreFiles(Arc<Shown>);

/// A [RemoteFolder] shown under a path.
struct Shown {
    folder: RemoteFolder,
    root: PathBuf,
    /// How long a read waits
    wait: Duration,
    news: Arc<Told>,
    /// Who asked the folder for what
    views: Arc<Views>,
    /// Tells of what a reader found to have come
    teller: Teller,
    /// What no other files of the process are numbered by ([Volume::Other])
    number: u64,
}

/// The news a folder told, and who is told of them.
#[derive(Default)]
struct Told {
    count: AtomicU64,
    listeners: Mutex<Vec<OnArrival>>,
}

impl Told {
    fn listeners(&self) -> std::sync::MutexGuard<'_, Vec<OnArrival>> {
        // a list of functions is whole whatever thread panicked
        self.listeners.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Count a piece of news and tell it to every listener, those that want no more let go.
    fn tell(&self) {
        self.count.fetch_add(1, Ordering::Release);
        logweaver_marks::event!("store.remote.came");
        // told with the lock let go: a listener may add another
        let listeners = self.listeners().clone();
        let done: Vec<OnArrival> = listeners.into_iter().filter(|told| !told()).collect();
        if !done.is_empty() {
            self.listeners().retain(|l| !done.iter().any(|d| Arc::ptr_eq(l, d)));
        }
    }
}

/// The next [Shown::number], far from the small ones a test may choose.
static NEXT_NUMBER: AtomicU64 = AtomicU64::new(1 << 32);

impl RemoteStoreFiles {
    /// The files `transport` reaches, kept in `cache`, under the path `root`. It waits for the other PC's first answer, as
    /// [RemoteFolder::open] does; when that PC is not reached, what was read before still reads.
    ///
    /// A read that waits does so for `wait` at most, then gives a [LinkError]. [RemoteOptions::on_news] is told after
    /// [StoreFiles::arrivals] changed, so a frame it asks for finds what came.
    ///
    /// Two of them never share what the process keeps of a file, so a project opened twice takes one of them twice.
    pub fn open(
        transport: impl Transport,
        cache: &BlockCache,
        options: RemoteOptions,
        root: &Path,
        wait: Duration,
    ) -> Result<Arc<Self>, RemoteError> {
        let news = Arc::new(Told::default());
        let (stores, told) = (Arc::clone(&news), options.on_news);
        let views = Arc::new(Views::default());
        let asked = Arc::clone(&views);
        let on_news: OnNews = Arc::new(move |news| {
            // a listener finds the views that what came was for
            asked.hear(news);
            stores.tell();
            if let Some(told) = &told {
                told(news);
            }
        });
        let options = RemoteOptions { on_news: Some(on_news), ..options };
        let telling = Arc::clone(&news);
        let teller = Teller::new(move || telling.tell()).map_err(RemoteError::Threads)?;
        Ok(Arc::new(Self(Arc::new(Shown {
            teller,
            folder: RemoteFolder::open(Noted { transport, views: Arc::clone(&views) }, cache, options)?,
            root: normal(root),
            wait,
            news,
            views,
            number: NEXT_NUMBER.fetch_add(1, Ordering::Relaxed),
        }))))
    }

    /// The folder the files are of.
    pub fn folder(&self) -> &RemoteFolder {
        &self.0.folder
    }

    /// The path the files are shown under.
    pub fn root(&self) -> &Path {
        &self.0.root
    }

    /// The file at `path`, whose bytes are asked for as they are read.
    fn file(&self, path: &Path) -> io::Result<RemoteStoreFile> {
        let name = self.0.name_of(path)?;
        let file = self.0.folder.file(&name, Reading::Wait(self.0.wait));
        Ok(RemoteStoreFile::new(&self.0, path, file.map_err(|e| io_error(e, path))?))
    }

    /// Why nothing is at `path`, whose name is `name`: no such file, or files the other PC has not listed yet.
    fn absent(&self, path: &Path, name: &str) -> io::Error {
        match self.0.folder.file(name, Reading::Wait(self.0.wait)) {
            Err(e) => io_error(e, path),
            // listed since the look
            Ok(_) => io::ErrorKind::NotFound.into(),
        }
    }
}

impl Shown {
    /// The folder's name for the file or folder at `path`: empty for [Self::root]. Not found for a path outside of it.
    fn name_of(&self, path: &Path) -> io::Result<String> {
        let path = normal(path);
        let within = path.strip_prefix(&self.root).map_err(|e| io::Error::new(io::ErrorKind::NotFound, e))?;
        let parts: Option<Vec<&str>> = within.components().map(|c| c.as_os_str().to_str()).collect();
        // a name the other PC sent is text
        Ok(parts.ok_or(io::ErrorKind::NotFound)?.join("/"))
    }

    /// Where the file the folder names `name` is shown.
    fn path_of(&self, name: &str) -> PathBuf {
        let mut path = self.root.clone();
        path.extend(name.split('/'));
        path
    }

    /// The view a read on this thread is for; None where it waits.
    fn view(&self) -> Option<Arc<FolderView>> {
        let kept: Arc<dyn Any + Send + Sync> = ReadView::current()?.of_files(self.number, || self.new_view());
        Some(kept.downcast().expect("only this folder keeps a view under its number"))
    }

    /// A view that asked for nothing yet.
    fn new_view(&self) -> Arc<FolderView> {
        self.views.add(self.folder.view())
    }

    /// What the file `name` of generation `generation` is, `len` long.
    fn stat_of(&self, name: &str, generation: &Generation, len: u64) -> FileStat {
        self.stat(FileKind::File, len, number_of(name, generation.as_bytes()))
    }

    fn stat(&self, kind: FileKind, len: u64, file: u64) -> FileStat {
        FileStat {
            kind,
            len,
            modified: None,
            born: None,
            id: Some(FileId { volume: Volume::Other(self.number), file }),
        }
    }
}

/// The number of the file of name `name` and generation `generation`.
fn number_of(name: &str, generation: &[u8]) -> u64 {
    let mut hash = blake3::Hasher::new();
    // the length parts the name from the generation
    hash.update(&(name.len() as u64).to_le_bytes());
    hash.update(name.as_bytes());
    hash.update(generation);
    let [a, b, c, d, e, f, g, h, ..] = *hash.finalize().as_bytes();
    u64::from_le_bytes([a, b, c, d, e, f, g, h])
}

/// `path` without `.` and `..`, told from its text alone.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if matches!(out.components().next_back(), Some(Component::Normal(_))) => _ = out.pop(),
            // the parent of the root is the root
            Component::ParentDir if out.has_root() => {}
            part => out.push(part),
        }
    }
    out
}

/// Whether every part of the file name `name` is a plain name, so that it stays under the path it is shown at.
fn is_plain(name: &str) -> bool {
    name.split('/').all(|part| {
        let mut parts = Path::new(part).components();
        matches!((parts.next(), parts.next()), (Some(Component::Normal(p)), None) if p == part)
    })
}

/// The part of `name` in folder `dir`; None for a file elsewhere.
fn within<'n>(name: &'n str, dir: &str) -> Option<&'n str> {
    if dir.is_empty() {
        return Some(name);
    }
    name.strip_prefix(dir)?.strip_prefix('/')
}

impl StoreFiles for RemoteStoreFiles {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        match self.file(path) {
            Ok(file) => Ok(Box::new(file)),
            Err(error) => Err(FsError::Io { what: "opening the file", path: path.to_path_buf(), error }),
        }
    }

    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        let name = self.0.name_of(path)?;
        let listing = self.0.folder.listing();
        if let Some(file) = listing.file(&name).filter(|f| is_plain(&f.name)) {
            return Ok(self.0.stat_of(&file.name, &file.generation, file.len));
        }
        if name.is_empty() || listing.files.iter().any(|f| within(&f.name, &name).is_some() && is_plain(&f.name)) {
            return Ok(self.0.stat(FileKind::Folder, 0, number_of(&name, &[])));
        }
        Err(self.absent(path, &name))
    }

    fn list(&self, dir: &Path) -> io::Result<Listing<'_>> {
        let name = self.0.name_of(dir)?;
        let listing = self.0.folder.listing();
        let shown = listing.files.iter().filter(|f| is_plain(&f.name));
        let held: BTreeSet<&str> = shown.filter_map(|f| within(&f.name, &name)?.split('/').next()).collect();
        if held.is_empty() && !name.is_empty() {
            return Err(self.absent(dir, &name));
        }
        let paths: Vec<PathBuf> = held.into_iter().map(|part| dir.join(part)).collect();
        Ok(Box::new(paths.into_iter().map(Ok)))
    }

    /// The path with every `.` and `..` resolved: these files have no links.
    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        StoreFiles::stat(self, path)?;
        Ok(normal(path))
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        let chain = OverHoles::new(RemoteStoreChain::new(&self.0, path, options.tapes)?);
        Ok(Box::new(match from {
            Some(from) => ChainFollower::over_from(chain, from, options.poll)?,
            None => ChainFollower::over(chain, options.start, options.poll)?,
        }))
    }

    #[cfg(any(unix, windows))]
    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, MapError> {
        let opened = self.file(path);
        let file = opened.map_err(|error| MapError::Fs(FsError::Io { what: "opening the file", path: path.to_path_buf(), error }))?;
        Ok(Box::new(MappedTape::over(file)?))
    }

    /// The blocks are asked for as those of a view of their own: a read asks later than they were, so it comes first.
    fn bring_soon(&self, path: &Path, range: Range<u64>) -> Option<Box<dyn Any + Send + Sync>> {
        self.file(path).ok()?.bring_soon(&[range])
    }

    /// The folder fetches a file's new bytes by itself, and shows its new length once they are here.
    fn bring_grown(&self, path: &Path) -> io::Result<()> {
        self.file(path)?.bring_grown().map_err(|e| io_error(e, path))
    }

    fn name(&self) -> &'static str {
        "the files of another PC"
    }

    fn arrivals(&self) -> u64 {
        self.0.news.count.load(Ordering::Acquire)
    }

    fn listed(&self) -> u64 {
        self.0.folder.listing().mark.0
    }

    fn stat_all(&self, paths: &[&Path]) -> Vec<Option<FileStat>> {
        let listing = self.0.folder.listing();
        // by name: a list is long, and looked through for each file otherwise
        let files: BTreeMap<&str, _> = listing.files.iter().filter(|f| is_plain(&f.name)).map(|f| (f.name.as_str(), f)).collect();
        let stat = |path: &&Path| {
            let file = files.get(self.0.name_of(path).ok()?.as_str())?;
            Some(self.0.stat_of(&file.name, &file.generation, file.len))
        };
        paths.iter().map(stat).collect()
    }

    fn on_arrival(&self, told: OnArrival) {
        self.0.news.listeners().push(told);
    }

    fn link_error(&self) -> Option<LinkError> {
        let cause = self.0.folder.link_error()?;
        Some(LinkError { path: self.0.root.clone(), range: None, cause: Arc::new(cause) })
    }

    /// From the second read on the blocks after the one read are asked for with it, so a copy does not wait for each. A
    /// reader of the file's head alone brings one block.
    fn reader(&self, path: &Path) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(InOrder::new(self.file(path)?)))
    }
}

impl core::fmt::Debug for RemoteStoreFiles {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RemoteStoreFiles").field("root", &self.0.root).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_told_without_its_detours() {
        for (path, want) in [("/a/./b/../c", "/a/c"), ("/../a", "/a"), ("a/../../b", "../b"), ("/a/b/", "/a/b")] {
            assert_eq!(normal(Path::new(path)), Path::new(want), "{path}");
        }
    }

    #[test]
    fn a_name_that_leaves_its_folder_is_not_plain() {
        for name in ["p.wwt", "p.files/run/7.wwt"] {
            assert!(is_plain(name), "{name}");
        }
        for name in ["", "../p.wwt", "/etc/p", "a//b", "a/./b", "a/"] {
            assert!(!is_plain(name), "{name}");
        }
    }

    #[test]
    fn a_file_is_numbered_by_name_and_generation() {
        assert_eq!(number_of("a", b"1"), number_of("a", b"1"));
        assert_ne!(number_of("a", b"1"), number_of("a", b"2"), "replaced");
        assert_ne!(number_of("ab", b"c"), number_of("a", b"bc"), "another name");
    }

    #[test]
    fn a_listener_is_told_until_it_says_no() {
        let news = Told::default();
        let left = Arc::new(AtomicU64::new(2));
        let counted = Arc::clone(&left);
        news.listeners().push(Arc::new(move || counted.fetch_sub(1, Ordering::Relaxed) > 1));
        for _ in 0..4 {
            news.tell();
        }
        assert_eq!((left.load(Ordering::Relaxed), news.count.load(Ordering::Relaxed)), (0, 4));
    }

    #[test]
    fn a_folder_holds_what_its_name_starts() {
        assert_eq!(within("p/1.wwt", "p"), Some("1.wwt"));
        assert_eq!(within("p/1.wwt", ""), Some("p/1.wwt"));
        assert_eq!(within("p2/1.wwt", "p"), None);
    }
}
