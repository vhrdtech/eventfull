//! Another PC in memory for tests (feature `fakes`): [FakeHome] gives the files of a folder of this PC as another PC would,
//! [Bell] waits for what comes of them.

use std::collections::BTreeMap;
use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eventfull_store::StoreFiles;
use exact_units::Bytes;
use ww_tape_remote::{
    BLOCK_LEN, BlockCache, ChangeMark, Generation, ListedFile, Listing, RemoteOptions, Transport, TransportError, check_ranges,
};

use crate::RemoteStoreFiles;

/// Longer than any test runs: it only ends one that hangs.
pub const LONG: Duration = Duration::from_secs(600);

/// More than any test keeps.
const CACHE_LEN_MAX: Bytes<u64> = Bytes::new(1 << 30);

/// A file as it was published last.
struct File {
    /// Another one once bytes published before changed
    generation: u64,
    bytes: Arc<Vec<u8>>,
}

#[derive(Default)]
struct State {
    files: BTreeMap<String, File>,
    /// Counts the changes a listing shows
    mark: u64,
    /// The next [File::generation]
    generation: u64,
    down: bool,
    shut: bool,
    /// Requests that pass the shut gate
    passes: usize,
    /// Parts of the names of files whose requests pass the shut gate
    passing: Vec<String>,
    /// Parts of names, and the bytes of those files whose requests pass the shut gate
    passing_bytes: Vec<(String, Range<u64>)>,
    given: Vec<(String, Range<u64>)>,
    /// The most ranges taken in one request; one where a test says nothing
    ranges_max: usize,
    /// The ranges of each request answered
    requests: Vec<usize>,
    /// Asked for and not given yet: they stay while the gate is shut
    waiting: Vec<(String, Range<u64>)>,
}

/// Another PC in memory: a [Transport] that gives a folder as it was at the last [Self::publish].
///
/// Its clones are the same PC. A writer goes on in the folder meanwhile, and nothing of that is seen before the next
/// publish, so a test decides what the reader can know.
#[derive(Clone, Default)]
pub struct FakeHome(Arc<(Mutex<State>, Condvar)>);

impl FakeHome {
    /// A PC with the files of `folder` as they are now.
    pub fn of(folder: &Path) -> io::Result<Self> {
        let home = Self::default();
        home.publish(folder)?;
        Ok(home)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // a test that panicked has failed already
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.lock());
        self.0.1.notify_all();
    }

    /// Give the files of `folder`, and of the folders in it, as they are now.
    ///
    /// A file that only grew stays the same file. One whose bytes changed is another under its name, as after a
    /// compaction. One that is gone is listed no more.
    pub fn publish(&self, folder: &Path) -> io::Result<()> {
        self.publish_cut(folder, |_, len| Some(len))
    }

    /// [Self::publish] of a list that lags: `cut` gives how many bytes of a file it names, by the file's name and its length
    /// now, and None for one it does not name yet.
    pub fn publish_cut(&self, folder: &Path, cut: impl Fn(&str, usize) -> Option<usize>) -> io::Result<()> {
        let mut found = BTreeMap::new();
        read_folder(folder, "", &mut found)?;
        found.retain(|name, bytes| cut(name, bytes.len()).map(|len| bytes.truncate(len)).is_some());
        self.change(|s| {
            let mut before = std::mem::take(&mut s.files);
            for (name, bytes) in found {
                let same = before.remove(&name).filter(|f| bytes.starts_with(&f.bytes));
                let generation = same.map_or_else(
                    || {
                        s.generation += 1;
                        s.generation
                    },
                    |f| f.generation,
                );
                s.files.insert(name, File { generation, bytes: Arc::new(bytes) });
            }
            s.mark += 1;
        });
        Ok(())
    }

    /// Whether the link is down: every request fails then.
    pub fn set_down(&self, down: bool) {
        self.change(|s| s.down = down);
    }

    /// Bytes asked for wait from now on, until [Self::open_gate]. The files are listed as ever.
    pub fn shut(&self) {
        self.change(|s| {
            (s.shut, s.passes) = (true, 0);
            s.passing.clear();
            s.passing_bytes.clear();
        });
    }

    /// Lets `count` more requests through the shut gate: those that wait, or the next ones.
    pub fn let_through(&self, count: usize) {
        self.change(|s| s.passes += count);
    }

    /// Lets through the shut gate what is asked for of files with `part` in their name.
    pub fn let_files_through(&self, part: &str) {
        self.change(|s| s.passing.push(part.to_owned()));
    }

    /// Has the shut gate hold again what [Self::let_files_through] let through for `part`.
    pub fn hold_files(&self, part: &str) {
        self.change(|s| s.passing.retain(|p| p != part));
    }

    /// Lets through the shut gate what is asked for within `bytes` of files with `part` in their name.
    pub fn let_bytes_through(&self, part: &str, bytes: Range<u64>) {
        self.change(|s| s.passing_bytes.push((part.to_owned(), bytes)));
    }

    /// Bytes come again. A test opens the gate before it ends.
    pub fn open_gate(&self) {
        self.change(|s| s.shut = false);
    }

    /// The bytes given so far: the names of the files and the ranges, in order.
    pub fn given(&self) -> Vec<(String, Range<u64>)> {
        self.lock().given.clone()
    }

    /// Take up to `count` ranges in one request from now on, as a PC whose link knows them does.
    pub fn take_ranges(&self, count: usize) {
        self.change(|s| s.ranges_max = count);
    }

    /// How many ranges each request answered so far held, in order.
    pub fn requests(&self) -> Vec<usize> {
        self.lock().requests.clone()
    }

    /// Wait until `count` requests wait at the shut gate, and give them, in the order of the file's bytes.
    ///
    /// # Panics
    ///
    /// When they don't come within [LONG].
    pub fn wait_asked(&self, count: usize) -> Vec<(String, Range<u64>)> {
        let few = |s: &mut State| s.waiting.len() < count;
        let waited = self.0.1.wait_timeout_while(self.lock(), LONG, few);
        let (state, late) = waited.unwrap_or_else(PoisonError::into_inner);
        let mut asked = state.waiting.clone();
        drop(state);
        assert!(!late.timed_out(), "only {asked:?} is asked for at once");
        asked.sort_by(|(a, x), (b, y)| (a, x.start).cmp(&(b, y.start)));
        asked
    }

    /// The files of this PC under the path `root`, kept in a cache in the folder `cache`: requests of one block, made
    /// again soon after a failure. `wait` is that of [RemoteStoreFiles::open].
    ///
    /// # Panics
    ///
    /// When the cache can't be opened.
    pub fn files(&self, cache: &Path, root: &Path, wait: Duration) -> Arc<RemoteStoreFiles> {
        let cache = BlockCache::open(cache, CACHE_LEN_MAX).expect("a cache in a scratch folder opens");
        let options = RemoteOptions {
            request_len_max: BLOCK_LEN,
            retry_after: Duration::from_millis(1),
            ..RemoteOptions::default()
        };
        RemoteStoreFiles::open(self.clone(), &cache, options, root, wait).expect("the files of a PC in memory open")
    }
}

/// Read every file under `folder` into `found`, named from `prefix` on with `/` between the parts.
fn read_folder(folder: &Path, prefix: &str, found: &mut BTreeMap<String, Vec<u8>>) -> io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            read_folder(&entry.path(), &format!("{name}/"), found)?;
        } else {
            found.insert(name, std::fs::read(entry.path())?);
        }
    }
    Ok(())
}

fn is_down() -> TransportError {
    TransportError::link("the link is down")
}

fn listing_of(state: &State) -> Listing {
    let files = state.files.iter().map(|(name, f)| ListedFile {
        name: name.clone(),
        generation: Generation::new(f.generation.to_le_bytes()),
        len: f.bytes.len() as u64,
        // a writer may go on with any of them
        closed: false,
    });
    Listing { files: files.collect(), mark: ChangeMark(state.mark) }
}

impl Transport for FakeHome {
    fn list(&self) -> Result<Listing, TransportError> {
        let state = self.lock();
        if state.down { Err(is_down()) } else { Ok(listing_of(&state)) }
    }

    fn changed(&self, seen: ChangeMark, at_most: Duration) -> Result<Option<Listing>, TransportError> {
        let same = |s: &mut State| s.mark == seen.0 && !s.down;
        let waited = self.0.1.wait_timeout_while(self.lock(), at_most, same);
        let (state, _) = waited.unwrap_or_else(PoisonError::into_inner);
        if state.down {
            return Err(is_down());
        }
        Ok((state.mark != seen.0).then(|| listing_of(&state)))
    }

    fn ranges_max(&self) -> usize {
        self.lock().ranges_max.max(1)
    }

    fn fetch_ranges(
        &self,
        name: &str,
        generation: &Generation,
        ranges: &[Range<u64>],
        out: &mut Vec<Vec<u8>>,
    ) -> Result<(), TransportError> {
        let len = self.lock().files.get(name).ok_or(TransportError::Gone)?.bytes.len() as u64;
        check_ranges(ranges, len).map_err(TransportError::refused)?;
        for range in ranges {
            let mut bytes = Vec::new();
            self.give(name, generation, range.clone(), &mut bytes)?;
            out.push(bytes);
        }
        self.change(|s| s.requests.push(ranges.len()));
        Ok(())
    }

    fn fetch(&self, name: &str, generation: &Generation, range: Range<u64>, out: &mut Vec<u8>) -> Result<(), TransportError> {
        self.give(name, generation, range, out)?;
        self.change(|s| s.requests.push(1));
        Ok(())
    }
}

impl FakeHome {
    /// Give the bytes `range` of a file once the gate lets them through.
    fn give(&self, name: &str, generation: &Generation, range: Range<u64>, out: &mut Vec<u8>) -> Result<(), TransportError> {
        let asked = (name.to_owned(), range.clone());
        self.change(|s| s.waiting.push(asked.clone()));
        let is_passing = |s: &State| {
            let is_within = |b: &Range<u64>| b.start <= range.start && range.end <= b.end;
            s.passing.iter().any(|part| name.contains(part.as_str()))
                || s.passing_bytes.iter().any(|(part, b)| name.contains(part.as_str()) && is_within(b))
        };
        let waited = self.0.1.wait_while(self.lock(), |s| s.shut && s.passes == 0 && !is_passing(s) && !s.down);
        let mut state = waited.unwrap_or_else(PoisonError::into_inner);
        if state.shut && !is_passing(&state) {
            state.passes = state.passes.saturating_sub(1);
        }
        if let Some(at) = state.waiting.iter().position(|w| *w == asked) {
            state.waiting.remove(at);
        }
        if state.down {
            return Err(is_down());
        }
        let there = state.files.get(name).filter(|f| Generation::new(f.generation.to_le_bytes()) == *generation);
        let bytes = Arc::clone(&there.ok_or(TransportError::Gone)?.bytes);
        state.given.push((name.to_owned(), range.clone()));
        drop(state);
        let place = |at| usize::try_from(at).map_err(TransportError::refused);
        let asked = bytes.get(place(range.start)?..place(range.end)?);
        out.extend_from_slice(asked.ok_or_else(|| TransportError::refused("past the end of the file"))?);
        Ok(())
    }
}

/// Rings at every piece of news of the files it listens to ([StoreFiles::on_arrival]).
pub struct Bell(Arc<(Mutex<u64>, Condvar)>);

impl Bell {
    /// The bell of `files`.
    pub fn of(files: &RemoteStoreFiles) -> Self {
        let rung = Arc::new((Mutex::new(0), Condvar::new()));
        let ring = Arc::clone(&rung);
        files.on_arrival(Arc::new(move || {
            *ring.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
            ring.1.notify_all();
            true
        }));
        Self(rung)
    }

    fn rung(&self) -> MutexGuard<'_, u64> {
        self.0.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What `look` finds, looked for again after each ring until it finds something.
    ///
    /// # Panics
    ///
    /// When nothing rings for [LONG].
    pub fn until<T>(&self, mut look: impl FnMut() -> Option<T>) -> T {
        loop {
            // read before the look: a ring during it is not lost
            let seen = *self.rung();
            if let Some(found) = look() {
                return found;
            }
            let waited = self.0.1.wait_timeout_while(self.rung(), LONG, |rung| *rung == seen);
            let (rung, late) = waited.unwrap_or_else(PoisonError::into_inner);
            drop(rung);
            assert!(!late.timed_out(), "nothing came that ends the wait");
        }
    }
}
