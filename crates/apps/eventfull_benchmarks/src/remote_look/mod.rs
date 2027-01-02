//! `remote-look [SCRATCH]`: what a look at a project on another PC fetches (CORE-247): bytes, requests and round trips.
//!
//! It writes a project of 1 GiB (`MIB=`) into SCRATCH and deletes it after: one hour of `SERIES=` (4) series, `EVENTS=` (3)
//! events tracks and `PACKETS=` (1) packet tracks, an equal part of the bytes each. The project is then read as one of another
//! PC, through `RemoteStoreFiles`, a new block cache and a link that answers each request after `LATENCY_MS=` (default 20,
//! 0 leaves the time of the window's own work) and takes `RANGES=` ranges in one (default 1024; 1 is a link that knows single
//! ranges alone). The project is closed, as an app leaves it; with `WRITING=1` it is only flushed, as one somebody still
//! writes. `REFINE_KIB=` is what a view may fetch to make its coarse blocks exact (default 4096; 0 measures the pictures
//! alone). The steps go on in one store:
//!
//! - `open`: the project, its run and its tracks.
//! - `first screen`: with more than 8 lanes, the window of 8 lanes' height over the whole length.
//! - `whole length`: the timeline widget over all lanes, frame by frame, until no lane lacks bytes: the first picture.
//! - `exact`: the same view until the times its coarse blocks lack came, as far as the view's budget goes.
//! - `zoom`: eight windows from a tenth of the recording to a fifth of a second, each until no lane lacks bytes and none is
//!   being made exact.
//! - `pan view`, `pan x8`: a window of a hundredth of the recording, then eight times half a window on.
//! - `finest raw`: a window where a column holds 200 samples, under the 256 a lane reads raw, so it fetches the most of them.
//! - `play packets`: a seek into the packet track and 60 s of packets in order.
//! - `copy`: the packet track's file read from its first byte to its last.
//!
//! With `RUNS=` it is another project (module `many_runs`): so many closed runs, `LANES=` lanes (130) of which each run has
//! `RUN_LANES=` (4), all in the project file of `MIB=` (1144) in `PIECES=` (3) pieces and the one its close gathers. The steps:
//!
//! - `open`: the project.
//! - `first lane`: the timeline widget over the whole time, until it draws the data of a lane.
//! - `all lanes`: until no lane lacks bytes.
//!
//! Then it says what the opening's bytes hold. `RUNS=1070` is the shape of a year's recordings.
//!
//! `LIVE_S=` follows a recording still written for that many seconds: `LIVE_MBPS=` (10) over four series and four events
//! tracks, flushed 20 times a second, the window on the last 10 s. `STEPS=` counts what so many steps of a project of
//! `TRACKS=` (200) small events tracks fetch, a step being one track's data withdrawn or put back.
//!
//! `KEEP=DIR` writes the project into DIR and leaves it there, and a later call takes the one it finds; `MAKE=1` writes it
//! and stops. Memory is the process's resident set after a step and at its most during it: read it with a project made before.
//!
//! A request's round trip is one more than the most of the requests answered before it was made, so the count of a step is its
//! longest chain of requests of which each waited for the one before.

mod live;
mod many_runs;
mod memory;
mod one_run;

use std::ops::Range;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use egui::vec2;
use eventfull_remote_store::RemoteStoreFiles;
use eventfull_store::{Follow, Store, StoreOptions};
use eventfull_timeline::widget::TimelineOptions;
use exact_units::Bytes;
use ww_tape_remote::{
    BlockCache, ChangeMark, Generation, ListedFile, Listing, RANGES_MAX, RemoteOptions, Transport, TransportError, check_ranges,
};

use crate::widget::Host;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Bytes of an event's payload, and about how many it takes in the file.
const EVENT_BYTES: usize = 32;
/// Packets a second.
const FPS: u32 = 30;
/// Where the project is shown.
const SHOWN: &str = "/other-pc";
const PROJECT: &str = "project.wwp";
/// Longer than any answer takes.
const WAIT: Duration = Duration::from_secs(60);

/// What a link carried.
#[derive(Default)]
struct Carried {
    /// Requests not answered yet
    open: usize,
    requests: u64,
    ranges: u64,
    bytes: u64,
    /// The most round trips of an answered request
    trips: u64,
}

/// The files of a folder over a link that takes its time.
#[derive(Clone)]
struct Link {
    folder: PathBuf,
    latency: Duration,
    /// The most ranges it takes in one request
    ranges_max: usize,
    /// Its files are still written: they grow, and the link tells of it
    growing: bool,
    carried: Arc<Mutex<Carried>>,
}

impl Link {
    fn carried(&self) -> MutexGuard<'_, Carried> {
        self.carried.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answer one request of `ranges` of the file `name`.
    fn answer(&self, name: &str, ranges: &[Range<u64>], out: &mut Vec<Vec<u8>>) -> std::io::Result<()> {
        let trip = {
            let mut c = self.carried();
            c.open += 1;
            c.trips + 1
        };
        std::thread::sleep(self.latency);
        let read = std::fs::File::open(self.folder.join(name)).and_then(|file| {
            check_ranges(ranges, file.metadata()?.len()).map_err(std::io::Error::other)?;
            ranges.iter().try_for_each(|r| {
                let mut bytes = vec![0; usize::try_from(r.end - r.start).map_err(std::io::Error::other)?];
                file.read_exact_at(&mut bytes, r.start)?;
                out.push(bytes);
                Ok(())
            })
        });
        let mut c = self.carried();
        c.open -= 1;
        c.requests += 1;
        c.ranges += ranges.len() as u64;
        c.bytes += out.iter().map(|b| b.len() as u64).sum::<u64>();
        c.trips = c.trips.max(trip);
        read
    }

    /// What was carried since the last call, once every request is answered.
    fn take(&self) -> Carried {
        loop {
            let mut c = self.carried();
            if c.open == 0 {
                return std::mem::take(&mut *c);
            }
            drop(c);
            std::thread::sleep(self.latency);
        }
    }
}

/// The files under `dir`, named from `prefix` on.
fn files_of(dir: &Path, prefix: &str, closed: bool, found: &mut Vec<ListedFile>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            files_of(&entry.path(), &format!("{name}/"), closed, found)?;
        } else {
            let len = entry.metadata()?.len();
            found.push(ListedFile { name, generation: Generation::new(*b"1"), len, closed });
        }
    }
    Ok(())
}

impl Transport for Link {
    fn list(&self) -> Result<Listing, TransportError> {
        let mut files = Vec::new();
        files_of(&self.folder, "", !self.growing, &mut files).map_err(TransportError::refused)?;
        // what files only grow, their bytes tell the versions of the list apart
        let mark = ChangeMark(if self.growing { files.iter().map(|f| f.len).sum() } else { 1 });
        Ok(Listing { files, mark })
    }

    fn changed(&self, seen: ChangeMark, at_most: Duration) -> Result<Option<Listing>, TransportError> {
        let since = Instant::now();
        while self.growing && since.elapsed() < at_most {
            let now = self.list()?;
            if now.mark.0 != seen.0 {
                return Ok(Some(now));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(at_most.saturating_sub(since.elapsed()));
        Ok(None)
    }

    fn fetch(&self, name: &str, _: &Generation, range: Range<u64>, out: &mut Vec<u8>) -> Result<(), TransportError> {
        let mut answer = Vec::new();
        self.answer(name, std::slice::from_ref(&range), &mut answer).map_err(TransportError::refused)?;
        out.extend(answer.into_iter().flatten());
        Ok(())
    }

    fn ranges_max(&self) -> usize {
        self.ranges_max
    }

    fn fetch_ranges(&self, name: &str, _: &Generation, ranges: &[Range<u64>], out: &mut Vec<Vec<u8>>) -> Result<(), TransportError> {
        self.answer(name, ranges, out).map_err(TransportError::refused)
    }
}

/// Fill `payload` from `x`, as good as random: no codec makes the file shorter.
fn random_payload(x: &mut u64, payload: &mut [u8; EVENT_BYTES]) {
    for word in payload.as_chunks_mut::<8>().0 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *word = x.to_le_bytes();
    }
}

/// An environment variable's number, else `default`.
fn number(name: &str, default: u64) -> Res<u64> {
    std::env::var(name).map_or(Ok(default), |v| Ok(v.parse()?))
}

/// The folder a look's project is in and the link to it, its steps printed as they are done.
struct Look {
    /// Holds the block caches, and the project unless it is kept
    dir: tempfile::TempDir,
    link: Link,
    since: Instant,
}

impl Look {
    /// At the project in `folder`, which is as `said`.
    fn new(dir: tempfile::TempDir, folder: PathBuf, said: &str) -> Res<Self> {
        let latency = Duration::from_millis(number("LATENCY_MS", 20)?);
        let ranges_max = usize::try_from(number("RANGES", RANGES_MAX as u64)?)?;
        let link = Link {
            folder,
            latency,
            ranges_max,
            growing: false,
            carried: Arc::default(),
        };
        let files = link.list()?.files;
        println!(
            "== remote-look: {said}, {:.0} MB in {} files, a link of {} ms and {ranges_max} ranges a request",
            files.iter().map(|f| f.len).sum::<u64>() as f64 / 1e6,
            files.len(),
            latency.as_millis(),
        );
        println!(
            "{:<14} {:>10} {:>9} {:>8} {:>12} {:>9} {:>8} {:>8}",
            "step", "MB", "requests", "ranges", "round trips", "ms", "mem MB", "peak MB"
        );
        memory::reset_peak();
        Ok(Self { dir, link, since: Instant::now() })
    }

    /// Print what was carried since the step before as step `name`.
    fn step(&mut self, name: &str) {
        let took = self.since.elapsed();
        let c = self.link.take();
        let (now, peak) = memory::now_and_peak();
        println!(
            "{name:<14} {:>10.3} {:>9} {:>8} {:>12} {:>9.0} {now:>8.0} {peak:>8.0}",
            c.bytes as f64 / 1e6,
            c.requests,
            c.ranges,
            c.trips,
            took.as_secs_f64() * 1e3
        );
        memory::reset_peak();
        self.since = Instant::now();
    }

    /// The project opened with nothing of it here yet: `cache` names a block cache of its own.
    fn open(&self, cache: &str) -> Res<(Arc<RemoteStoreFiles>, Arc<Store>)> {
        self.open_following(cache, Follow::OnRefresh)
    }

    /// [Self::open], following the project as `follow` says.
    fn open_following(&self, cache: &str, follow: Follow) -> Res<(Arc<RemoteStoreFiles>, Arc<Store>)> {
        let cache = BlockCache::open(&self.dir.path().join(cache), Bytes::new(4 << 30))?;
        let files = RemoteStoreFiles::open(self.link.clone(), &cache, RemoteOptions::default(), Path::new(SHOWN), WAIT)?;
        let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
        let store = Store::open_read(&Path::new(SHOWN).join(PROJECT), options, follow)?;
        Ok((files, Arc::new(store)))
    }
}

pub(crate) fn run(scratch: &str) -> Res<()> {
    let dir = tempfile::tempdir_in(scratch)?;
    if number("LIVE_S", 0)? > 0 {
        return live::tail(dir);
    }
    if number("STEPS", 0)? > 0 {
        return live::steps(dir);
    }
    match many_runs::Shape::asked()? {
        Some(shape) => look_at_many(dir, shape),
        None => one_run::look(dir),
    }
}

/// Whether `MAKE=1` asks to write the project into `KEEP=` and stop, so that a later call's memory holds no writer.
fn only_made() -> Res<bool> {
    Ok(number("MAKE", 0)? == 1)
}

/// The looks at a project of many runs.
fn look_at_many(dir: tempfile::TempDir, shape: many_runs::Shape) -> Res<()> {
    let folder = std::env::var_os("KEEP").map_or_else(|| dir.path().join("project"), PathBuf::from);
    if !folder.join(PROJECT).exists() {
        std::fs::create_dir_all(&folder)?;
        shape.write(&folder)?;
    }
    if only_made()? {
        return Ok(());
    }
    let mut look = Look::new(dir, folder.clone(), &format!("{shape}, closed"))?;
    let (_files, store) = look.open("cache")?;
    look.step("open");
    // a window high enough for every lane
    let size = vec2(1600.0, 100.0 * shape.lanes() as f32);
    let mut host = Host::with_options((&store, TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() }), shape.span()?, size)?;
    many_runs::first_lane(&mut host, &store)?;
    look.step("first lane");
    one_run::complete_of(&mut host, &store, u64::from(shape.lanes()))?;
    look.step("all lanes");
    many_runs::print_reads(&folder)?;
    many_runs::print_indexes(&folder)
}
