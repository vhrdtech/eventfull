//! Sample runs written once into a cache every process shares, then opened read-only.
//!
//! The runs are deterministic: the same generator with the same parameters writes the same bytes (the same run id).
//! So each is written once, into a folder under the system's temporary folder named by a [Key]: a hash of the
//! generator's name, its parameters or its data, [GENERATION] and the crate's version, in a generation folder named
//! also by the [writer_print]: the bytes of small runs as the store this build links writes them. A change of the
//! store's format or layout, from eventfull or from ww_tape, so lands in a new folder by itself. A process that finds
//! the folder opens it; one that does not writes the run into a temporary sibling
//! and renames it into place, which is atomic: a folder under its final name is always whole, ending with its
//! [COMPLETE] mark. A process that loses the race to rename removes its own copy and opens the winner's. Nothing is
//! kept per process, so nothing leaks: the cache holds one folder per run asked for. On its first use a process
//! marks its generation's folder as in use (the time of its [LAST_USED] file) and removes the folders of other
//! generations and versions not used for [GENERATION_STALE], so sessions and gates on other versions keep theirs
//! while they run, and temporary siblings older than [TEMP_STALE] (left by a process killed while writing); an
//! error doing so is returned, never dropped. Beyond the [GENERATIONS_KEPT] most recently used generations, the
//! others go once unused. A run's copy ([copy_folder]) is made the same way, in a folder beside the run's.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use eventfull_time::Tick;

use crate::SampleError;

/// Bumped whenever a generator or the way runs are written changes, so a cached run is never one of an older form.
pub const GENERATION: u32 = 9;
/// The project file a cached run's folder holds the run in.
pub const PROJECT_FILE: &str = "run.wwt";
/// The cache's folder under the system's temporary folder.
pub const CACHE_DIR: &str = "eventfull-samples";
/// The file a cached run's folder ends with: written last, before the folder takes its final name.
pub const COMPLETE: &str = "COMPLETE";
/// A temporary sibling this old is left by a process that ended while writing.
pub const TEMP_STALE: Duration = Duration::from_hours(1);
/// A generation's folder whose [LAST_USED] mark is this old is no longer used by any process: a day.
pub const GENERATION_STALE: Duration = Duration::from_hours(24);
/// The file in a generation's folder whose modification time is when a process last began to use it.
pub const LAST_USED: &str = "LAST-USED";
/// The end of the name of a run's copy folder ([copy_folder]).
pub const COPY_SUFFIX: &str = "-copy";
/// How many generations the cache keeps at least, the current one included: the most recently used ones. The others
/// go once unused for [GENERATION_STALE].
pub const GENERATIONS_KEPT: usize = 1;
/// The start of a temporary sibling's name.
const TEMP_PREFIX: &str = ".tmp-";

/// What names a cached run: a generator's name and a 64-bit FNV-1a hash of everything its run depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    name: &'static str,
    hash: u64,
}

impl Key {
    /// The key of generator `name`, before its parameters: [GENERATION] and the crate's version folded in.
    pub fn new(name: &'static str) -> Self {
        Self { name, hash: 0xcbf2_9ce4_8422_2325 }
            .bytes(&GENERATION.to_le_bytes())
            .str(env!("CARGO_PKG_VERSION"))
            .str(name)
    }

    /// `b` folded in.
    #[must_use]
    pub fn bytes(mut self, b: &[u8]) -> Self {
        for x in b {
            self.hash ^= u64::from(*x);
            self.hash = self.hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }

    /// `s` folded in, with its length so two strings never run together.
    #[must_use]
    pub fn str(self, s: &str) -> Self {
        self.str_bytes(s.as_bytes())
    }

    /// Bytes `b` folded in, with their length.
    #[must_use]
    pub fn str_bytes(self, b: &[u8]) -> Self {
        self.u64(b.len() as u64).bytes(b)
    }

    /// `v` folded in.
    #[must_use]
    pub fn u64(self, v: u64) -> Self {
        self.bytes(&v.to_le_bytes())
    }

    /// The name of the run's folder.
    pub fn folder_name(&self) -> String {
        format!("{}-{:016x}", self.name, self.hash)
    }
}

/// The cache's folder of this generation, version and [writer_print].
pub fn generation_dir() -> Result<PathBuf, SampleError> {
    let print = writer_print()?;
    let name = format!("g{GENERATION}-v{}-w{print:016x}", env!("CARGO_PKG_VERSION"));
    Ok(std::env::temp_dir().join(CACHE_DIR).join(name))
}

/// Items of each run [writer_print] writes: enough for a chunk, a summary and the run's close.
const PRINT_ITEMS: u8 = 16;

/// A [tree_digest] of two small fixed runs as the store this build links writes them, taken once per process.
///
/// One is of events in the project file, one of samples in a stream file of their own. The digest changes when the
/// store's format or layout does, whichever ww_tape wrote it.
pub fn writer_print() -> Result<u64, SampleError> {
    static PRINT: OnceLock<Result<u64, String>> = OnceLock::new();
    PRINT
        .get_or_init(|| print_run().map_err(|e| e.to_string()))
        .clone()
        .map_err(|e| SampleError::Io(io::Error::other(format!("writing the store's print run: {e}"))))
}

/// Writes [writer_print]'s runs into a scratch folder and digests it.
fn print_run() -> Result<u64, SampleError> {
    let dir = tempfile::tempdir()?;
    let items = (0..i64::from(PRINT_ITEMS)).map(|i| crate::Item {
        start: Tick(i),
        end: Tick(i + 1),
        flags: 0,
        payload: i.to_le_bytes().to_vec(),
    });
    let clock = crate::ns_clock()?;
    let [events, series] = ["events", "series"].map(|name| dir.path().join(name));
    fs::create_dir(&events)?;
    fs::create_dir(&series)?;
    crate::write_events(&events, &clock, "print", items)?;
    let values: Vec<f32> = (0..PRINT_ITEMS).map(f32::from).collect();
    crate::series::write_series(&series, &clock, "print", (1, 1000, Some(crate::series::BASE_SHIFT)), |push| {
        push(Some((Some(0.0), (1, 1))), &values)
    })?;
    Ok(tree_digest(dir.path())?)
}

/// A FNV-1a digest of every file under `dir` with its path from `dir`, in path order.
pub fn tree_digest(dir: &Path) -> io::Result<u64> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) -> io::Result<()> {
        for e in fs::read_dir(dir)? {
            let p = e?.path();
            if p.is_dir() {
                walk(root, &p, out)?;
            } else {
                let rel = p.strip_prefix(root).map_err(io::Error::other)?.to_string_lossy().into_owned();
                out.push((rel, fs::read(&p)?));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files)?;
    files.sort();
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for (name, bytes) in files {
        for b in name.as_bytes().iter().chain([0u8].iter()).chain(&bytes) {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Ok(h)
}

/// The folder of `key`'s run: found whole in the cache, or written by `write` into a temporary sibling and renamed
/// into place. `write` gets an empty folder to write the run into.
pub fn folder(key: &Key, write: impl FnOnce(&Path) -> Result<(), SampleError>) -> Result<PathBuf, SampleError> {
    let generation = generation_dir()?;
    fs::create_dir_all(&generation)?;
    prune_once(&generation)?;
    made_once(&generation, &key.folder_name(), write)
}

/// The folder `name` in `generation`: found whole, or written by `write` into a temporary sibling and renamed into place.
fn made_once(generation: &Path, name: &str, write: impl FnOnce(&Path) -> Result<(), SampleError>) -> Result<PathBuf, SampleError> {
    let target = generation.join(name);
    if is_whole(&target) {
        return Ok(target);
    }
    let temp = tempfile::Builder::new().prefix(&format!("{TEMP_PREFIX}{name}-")).tempdir_in(generation)?;
    write(temp.path())?;
    fs::File::create(temp.path().join(COMPLETE))?.sync_all()?;
    match fs::rename(temp.path(), &target) {
        Ok(()) => {
            // the folder is the cache's now
            let _kept = temp.keep();
            Ok(target)
        }
        // another process renamed its copy first: ours goes with `temp`
        Err(_) if is_whole(&target) => Ok(target),
        Err(_) => {
            // a folder under the final name without its mark was not written by this cache: replace it
            fs::remove_dir_all(&target)?;
            fs::rename(temp.path(), &target)?;
            let _kept = temp.keep();
            Ok(target)
        }
    }
}

/// The folder of the copy of the cached run in `run_dir`, beside it.
///
/// Found whole, or made by `write` (given an empty folder) once, atomically, and shared by every process. Never a
/// temporary folder a process keeps.
pub fn copy_folder(run_dir: &Path, write: impl FnOnce(&Path) -> Result<(), SampleError>) -> Result<PathBuf, SampleError> {
    let generation = run_dir
        .parent()
        .ok_or_else(|| SampleError::Io(io::Error::other("a cached run's folder has no parent")))?;
    let name = run_dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| SampleError::Io(io::Error::other("a cached run's folder has no name")))?;
    made_once(generation, &format!("{name}{COPY_SUFFIX}"), write)
}

/// Whether `dir` is a whole cached run: its [COMPLETE] mark is there.
pub fn is_whole(dir: &Path) -> bool {
    dir.join(COMPLETE).is_file()
}

/// The project file in folder `dir` ([PROJECT_FILE]) and the one run it holds, read without opening it to write.
pub fn project_run(dir: &Path) -> Result<(PathBuf, eventfull_core::RunId), SampleError> {
    let path = dir.join(PROJECT_FILE);
    let state = eventfull_store::ProjectFile::read_state(&path)?;
    let mut runs = state.runs.keys();
    match (runs.next(), runs.next()) {
        (Some(r), None) => Ok((path, *r)),
        _ => Err(SampleError::Io(io::Error::other(format!("{} holds no single run", path.display())))),
    }
}

/// [prune] once per process: its outcome, an error included, is kept and returned to every caller.
fn prune_once(generation: &Path) -> Result<(), SampleError> {
    static PRUNED: OnceLock<Result<(), String>> = OnceLock::new();
    PRUNED
        .get_or_init(|| {
            mark_used(generation)
                .and_then(|()| prune(generation, TEMP_STALE, GENERATION_STALE))
                .map_err(|e| e.to_string())
        })
        .clone()
        .map_err(|e| SampleError::Io(io::Error::other(format!("pruning the sample cache: {e}"))))
}

/// Marks `generation`'s folder as used now: its [LAST_USED] file's time.
pub fn mark_used(generation: &Path) -> io::Result<()> {
    fs::File::create(generation.join(LAST_USED))?.set_modified(SystemTime::now())
}

/// When `dir`, a generation's folder, was last used: its [LAST_USED] mark's time, or the folder's own without one.
fn last_used(dir: &Path) -> io::Result<SystemTime> {
    match fs::metadata(dir.join(LAST_USED)) {
        Ok(m) => m.modified(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::metadata(dir)?.modified(),
        Err(e) => Err(e),
    }
}

/// Removes the folders beside `generation` (other generations and versions) not used for `generation_stale`, and the
/// temporary siblings in it older than `temp_stale`.
///
/// A folder in use by a process of another version stays.
pub fn prune(generation: &Path, temp_stale: Duration, generation_stale: Duration) -> io::Result<()> {
    let Some(root) = generation.parent() else { return Ok(()) };
    let now = SystemTime::now();
    let older = |t: SystemTime, age: Duration| now.duration_since(t).is_ok_and(|a| a > age);
    let mut others = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path == generation || !path.is_dir() {
            continue;
        }
        match last_used(&path) {
            Ok(t) => others.push((t, path)),
            // removed by another process meanwhile
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(at(&path, &e)),
        }
    }
    // the most recently used stay, the current generation counted among them
    others.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (t, path) in others.into_iter().skip(GENERATIONS_KEPT.saturating_sub(1)) {
        if older(t, generation_stale) {
            remove(&path).map_err(|e| at(&path, &e))?;
        }
    }
    prune_temps(fs::read_dir(generation)?, |t| older(t, temp_stale))
}

/// Removes the temporary siblings of `listing`, a generation's folder as listed, whose time is `stale`. One renamed
/// into place or removed by another process since it was listed is no error.
fn prune_temps(listing: impl IntoIterator<Item = io::Result<fs::DirEntry>>, stale: impl Fn(SystemTime) -> bool) -> io::Result<()> {
    for entry in listing {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(|n| n.starts_with(TEMP_PREFIX)) {
            continue;
        }
        let path = entry.path();
        match entry.metadata().and_then(|m| m.modified()) {
            Ok(t) if stale(t) => remove(&path).map_err(|e| at(&path, &e))?,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(at(&path, &e)),
        }
    }
    Ok(())
}

/// Error `e` naming `path`.
fn at(path: &Path, e: &io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Removes `path`, a folder or a file; one gone already is no error (another process pruned it first).
fn remove(path: &Path) -> io::Result<()> {
    let r = if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temporary sibling gone between the listing and the reading of its time, renamed into place or removed by
    /// another process, stops nothing: the stale ones listed after it still go, a run's folder stays.
    #[test]
    fn a_temporary_sibling_gone_since_the_listing_is_no_error() {
        let dir = tempfile::tempdir().expect("a folder");
        let made = |name: &str| {
            let p = dir.path().join(name);
            fs::create_dir(&p).expect("a sibling");
            p
        };
        let temps = ["a", "b", "c"].map(|n| made(&format!("{TEMP_PREFIX}{n}")));
        let run = made("run");
        for gone in &temps {
            for p in &temps {
                fs::create_dir_all(p).expect("a sibling again");
            }
            let listing: Vec<_> = fs::read_dir(dir.path()).expect("a listing").collect();
            assert_eq!(listing.len(), 4, "listed whole");
            fs::remove_dir(gone).expect("removed by another process");
            prune_temps(listing, |_| true).expect("no error");
            assert!(temps.iter().all(|p| !p.exists()), "the others pruned");
            assert!(run.exists(), "a run's folder stays");
        }
    }
}
