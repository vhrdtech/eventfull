//! Another PC for tests, in memory: [Home] gives its files, and a test says which of its answers wait and when the link is
//! down; [Link] is its files as a store and a player read them, through the real `eventfull_remote_store`.
//!
//! No outcome depends on time: a test waits for news ([Link::wait_news]), and [LONG] only ends one that hangs. A read that
//! waits where none may hangs behind a shut gate, so a test that ends has shown that none did.

mod home;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use eventfull_remote_store::RemoteStoreFiles;
use eventfull_store::{Follow, Store, StoreError, StoreFiles, StoreOptions};
use exact_units::Bytes;
use ww_tape_remote::{BlockCache, RemoteOptions};

pub use home::Home;
pub use ww_tape_remote::BLOCK_LEN;

/// Longer than any test runs.
pub const LONG: Duration = Duration::from_secs(600);

/// How long the link is left alone after it failed: short, and more than nothing, so a link that is down spins no thread.
const RETRY_AFTER: Duration = Duration::from_millis(5);

/// The most bytes the block cache keeps: no test reaches it.
const CACHE_LEN_MAX: Bytes<u64> = Bytes::new(1 << 30);

/// The path a [Home]'s files are shown under. Nothing is there on this PC.
const ROOT: &str = "/another-pc";

/// How many times the files told of news, and who waits for more.
type News = Arc<(Mutex<u64>, Condvar)>;

/// The files of a [Home], read through a block cache in a scratch folder.
pub struct Link {
    /// The other PC.
    pub home: Home,
    /// Its files, as a store and a player take them.
    pub files: Arc<dyn StoreFiles>,
    news: News,
    /// The block cache's folder.
    _cache: tempfile::TempDir,
}

impl Link {
    /// The files of `home`, asked for a block at a time.
    ///
    /// # Panics
    ///
    /// The scratch folder or the block cache could not be made.
    pub fn open(home: Home) -> Self {
        let cache = tempfile::tempdir().expect("a scratch folder");
        let blocks = BlockCache::open(cache.path(), CACHE_LEN_MAX).expect("a block cache");
        let options = RemoteOptions {
            request_len_max: BLOCK_LEN,
            retry_after: RETRY_AFTER,
            ..RemoteOptions::default()
        };
        let files: Arc<dyn StoreFiles> =
            RemoteStoreFiles::open(home.clone(), &blocks, options, Path::new(ROOT), LONG).expect("the other PC's files");
        let news = News::default();
        let told = Arc::downgrade(&news);
        files.on_arrival(Arc::new(move || {
            let told = told.upgrade();
            if let Some(news) = &told {
                *news.0.lock().expect("the count's lock is not poisoned") += 1;
                news.1.notify_all();
            }
            told.is_some()
        }));
        Self { home, files, news, _cache: cache }
    }

    /// Where the file `name` of the other PC is shown.
    pub fn path(&self, name: &str) -> PathBuf {
        Path::new(ROOT).join(name)
    }

    /// The project file `name` of the other PC, opened to read; it is read again only when asked.
    ///
    /// # Errors
    ///
    /// The store refused.
    pub fn store(&self, name: &str) -> Result<Store, StoreError> {
        let options = StoreOptions { files: Arc::clone(&self.files), ..StoreOptions::deterministic() };
        Store::open_read(&self.path(name), options, Follow::OnRefresh)
    }

    /// How many times the files told of news: bytes that came, the link lost or back.
    ///
    /// # Panics
    ///
    /// A listener panicked before.
    pub fn news(&self) -> u64 {
        *self.news.0.lock().expect("the count's lock is not poisoned")
    }

    /// Waits until there is news after the first `seen`.
    ///
    /// # Panics
    ///
    /// None came for [LONG].
    pub fn wait_news(&self, seen: u64) {
        let count = self.news.0.lock().expect("the count's lock is not poisoned");
        let waited = self.news.1.wait_timeout_while(count, LONG, |n| *n <= seen);
        let (_, late) = waited.expect("the count's lock is not poisoned");
        assert!(!late.timed_out(), "no news from the other PC");
    }

    /// Takes the link down, or brings it back, and waits until the files know.
    ///
    /// # Panics
    ///
    /// They did not for [LONG].
    pub fn set_down(&self, down: bool) {
        self.home.set_down(down);
        loop {
            let seen = self.news();
            if self.files.link_error().is_some() == down {
                return;
            }
            self.wait_news(seen);
        }
    }
}
