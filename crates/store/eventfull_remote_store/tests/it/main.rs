//! A project of another PC, in memory here, read as the local one is: every reading path, bytes that are not here yet, a
//! link that is lost, a project that grows and one compacted, the projects it references, and what an opening fetches.

mod asks;
mod away;
mod growth;
mod late;
mod marks;
mod opener;
mod project;
mod reads;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eventfull_remote_store::{Bell, FakeHome, LONG, RemoteStoreFiles};
use eventfull_store::{Follow, Store, StoreError, StoreOptions, Subscription};

/// The project's name in its folder.
const PROJECT: &str = "p.wwt";

/// Where the other PC's folder is shown: nothing is there on this PC.
const SHOWN: &str = "/other-pc/project";

/// A project's folder, and the PC in memory that gives it.
struct World {
    files: Arc<RemoteStoreFiles>,
    bell: Bell,
    home: FakeHome,
    /// The folder a writer writes in
    folder: PathBuf,
    scratch: tempfile::TempDir,
}

impl World {
    /// A folder that `write` writes in, then published.
    fn new<T>(write: impl FnOnce(&Path) -> T) -> (Self, T) {
        let scratch = tempfile::tempdir().expect("scratch");
        let folder = scratch.path().join("home");
        std::fs::create_dir(&folder).expect("the other PC's folder");
        let written = write(&folder);
        let home = FakeHome::of(&folder).expect("the folder reads");
        let files = home.files(&scratch.path().join("cache"), Path::new(SHOWN), LONG);
        let bell = Bell::of(&files);
        (Self { files, bell, home, folder, scratch }, written)
    }

    /// The same PC through the cache `name`, whose reads wait for `wait`.
    fn files_in(&self, name: &str, wait: Duration) -> (Arc<RemoteStoreFiles>, Bell) {
        let files = self.home.files(&self.scratch.path().join(name), Path::new(SHOWN), wait);
        let bell = Bell::of(&files);
        (files, bell)
    }

    /// The project read from this PC's folder.
    fn local(&self) -> Store {
        Store::open_read(&self.folder.join(PROJECT), StoreOptions::deterministic(), Follow::OnRefresh).expect("open the local project")
    }

    /// The project read from the other PC.
    fn remote(&self) -> Store {
        open(&self.files, Follow::OnRefresh)
    }

    /// Publish the folder as it is now, and wait until the reader has the new list of files. Their new bytes, and with them
    /// what a refresh of a store finds, come later.
    fn publish(&self) {
        self.publish_cut(Some);
    }

    /// [Self::publish] of a list that names the first `cut(len)` bytes of each stream file, or not the file.
    fn publish_cut(&self, cut: impl Fn(usize) -> Option<usize>) {
        let seen = self.files.folder().listing().mark;
        let cut = |name: &str, len| if name.contains('/') { cut(len) } else { Some(len) };
        self.home.publish_cut(&self.folder, cut).expect("the folder reads");
        let listing = self.files.folder().wait_listing(seen, LONG);
        assert_ne!(listing.mark, seen, "the new list came");
    }
}

fn options(files: &Arc<RemoteStoreFiles>) -> StoreOptions {
    StoreOptions { files: files.clone(), ..StoreOptions::deterministic() }
}

fn shown(name: &str) -> PathBuf {
    Path::new(SHOWN).join(name)
}

fn open(files: &Arc<RemoteStoreFiles>, follow: Follow) -> Store {
    Store::open_read(&shown(PROJECT), options(files), follow).expect("open the project of the other PC")
}

/// What a read gave; None when its bytes are not here yet.
fn here<T>(read: Result<T, StoreError>) -> Option<T> {
    match read {
        Err(StoreError::NotHere(_)) => None,
        read => Some(read.expect("a read whose bytes come")),
    }
}

/// Wait until `done`, looked at again each time `store`'s subscribers are told.
fn until_told(told: &mut Subscription, mut done: impl FnMut() -> bool) {
    while !done() {
        let since = std::time::Instant::now();
        told.wait(LONG);
        assert!(since.elapsed() < LONG, "the subscribers were told nothing that ends the wait");
    }
}
