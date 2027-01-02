//! A project file replaced under its reader at every step of a read: another process compacts the project right before the
//! n-th thing the reader asks of the files, for every n. Each read ends, counted by what it asks and not by time, and
//! shows the project as it was or as it is, never a mix. The same for a thing asked that fails once, as a drive pulled out for
//! a moment does: the next read shows the project whole.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eventfull_core::{Ends, EventsDef, RunId, TrackId};
use eventfull_store::{
    CloseAs, EventItem, EventsOptions, FileStat, FileSystem, Follow, FollowChain, Listing, MapTape, Measure, ProjectLayout, ProjectOptions,
    RunOptions, Store, StoreFile, StoreFiles, StoreOptions,
};
use eventfull_time::Tick;
use ww_tape::{ByteSource, PieceTapes, TrackDefOwned};
use ww_tape_fs::FsError;
use ww_tape_fs::follow::{ChainFiles, ChainFollower, FollowError, FollowFrom, FollowOptions, FollowWake, FollowedFile, LocalChain};

use crate::common::{self, HOST, project_path};
use crate::compact::stream_files;
use crate::live::options;

/// What one read may ask of the files: many times what the longest here needs with each of its new starts.
const ASKS_MAX: usize = 50_000;

/// A project's files as they were at one moment.
#[derive(Debug, Clone)]
struct Version {
    project: Vec<u8>,
    streams: BTreeMap<PathBuf, Vec<u8>>,
}

impl Version {
    /// The files of the project under `root` now.
    fn of(root: &Path) -> Self {
        Self {
            project: std::fs::read(project_path(root)).expect("the project file"),
            streams: stream_files(root),
        }
    }

    /// Written into the files under `root` that are there, as a writer goes on in them.
    fn write(&self, root: &Path) {
        let dir = eventfull_store::layout::files_dir(&project_path(root));
        std::fs::create_dir_all(&dir).expect("the files folder");
        self.write_streams(&dir);
        std::fs::write(project_path(root), &self.project).expect("the project file");
    }

    fn write_streams(&self, dir: &Path) {
        for (name, bytes) in &self.streams {
            let to = dir.join(name);
            std::fs::create_dir_all(to.parent().expect("in a folder")).expect("its folder");
            std::fs::write(to, bytes).expect("a stream file");
        }
    }

    /// Put in place under `root` as a writer and its compact do: the stream files written on, a new project file renamed over
    /// the old, then the stream files of the runs removed go.
    fn swap_in(&self, root: &Path) {
        let dir = eventfull_store::layout::files_dir(&project_path(root));
        self.write_streams(&dir);
        replace(&project_path(root), &self.project);
        for name in stream_files(root).keys().filter(|n| !self.streams.contains_key(*n)) {
            std::fs::remove_file(dir.join(name)).expect("removed");
        }
    }
}

/// A new file of `bytes` renamed over the one at `path`.
fn replace(path: &Path, bytes: &[u8]) {
    let part = path.with_extension("next");
    std::fs::write(&part, bytes).expect("the new file");
    std::fs::rename(&part, path).expect("renamed");
}

type Swap = Box<dyn FnOnce() + Send>;

/// How often the files were asked, and what happens right before which ask.
#[derive(Default)]
struct Plan {
    asks: usize,
    swaps: VecDeque<(usize, Swap)>,
    /// The ask that fails, and as what
    fails: Option<(usize, io::ErrorKind)>,
}

impl core::fmt::Debug for Plan {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Plan").field("asks", &self.asks).finish_non_exhaustive()
    }
}

/// The file system, changed under its reader as planned.
#[derive(Debug, Clone, Default)]
struct Swapped(Arc<Mutex<Plan>>);

impl Swapped {
    /// From here on, `swaps` are made before the asks they name, counted from 1.
    fn plan(&self, swaps: impl IntoIterator<Item = (usize, Swap)>) {
        *self.0.lock().expect("no test thread panicked") = Plan { swaps: swaps.into_iter().collect(), ..Plan::default() };
    }

    /// From here on, ask `at`, counted from 1, fails as `kind`.
    fn plan_failure(&self, at: usize, kind: io::ErrorKind) {
        *self.0.lock().expect("no test thread panicked") = Plan { fails: Some((at, kind)), ..Plan::default() };
    }

    /// Whether the ask planned to fail was made.
    fn has_failed(&self) -> bool {
        self.0.lock().expect("no test thread panicked").fails.is_none()
    }

    /// Whether every swap planned was made.
    fn is_done(&self) -> bool {
        self.0.lock().expect("no test thread panicked").swaps.is_empty()
    }

    fn ask(&self) -> io::Result<()> {
        let mut plan = self.0.lock().expect("no test thread panicked");
        plan.asks += 1;
        let asks = plan.asks;
        let due = if plan.swaps.front().is_some_and(|(at, _)| *at <= asks) {
            plan.swaps.pop_front()
        } else {
            None
        };
        let failed = plan.fails.take_if(|(at, _)| *at == asks);
        drop(plan);
        assert!(asks < ASKS_MAX, "the read does not end");
        if let Some((_, swap)) = due {
            swap();
        }
        failed.map_or(Ok(()), |(_, kind)| Err(kind.into()))
    }

    /// [Self::ask] for the file at `path`.
    fn ask_of(&self, path: &Path) -> Result<(), FsError> {
        self.ask().map_err(|error| FsError::Io { what: "reading", path: path.to_path_buf(), error })
    }
}

#[derive(Debug)]
struct SwappedFile {
    file: Box<dyn StoreFile>,
    path: PathBuf,
    files: Swapped,
}

impl ByteSource for SwappedFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.files.ask_of(&self.path)?;
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.files.ask_of(&self.path)?;
        self.file.read_at(offset, buf)
    }
}

impl StoreFile for SwappedFile {
    fn stat(&self) -> Result<FileStat, FsError> {
        self.files.ask_of(&self.path)?;
        self.file.stat()
    }
}

struct SwappedChain {
    chain: LocalChain,
    files: Swapped,
}

struct SwappedPiece {
    file: std::fs::File,
    files: Swapped,
}

impl FollowedFile for SwappedPiece {
    fn read_some(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.files.ask()?;
        self.file.read_some(offset, buf)
    }
}

impl ChainFiles for SwappedChain {
    type File = SwappedPiece;
    type Wake = FollowWake;

    fn tapes(&self) -> PieceTapes {
        self.chain.tapes()
    }

    fn pieces(&self) -> io::Result<Vec<u64>> {
        self.files.ask()?;
        self.chain.pieces()
    }

    fn open(&mut self, piece: u64) -> io::Result<SwappedPiece> {
        self.files.ask()?;
        Ok(SwappedPiece { file: self.chain.open(piece)?, files: self.files.clone() })
    }

    fn wake(&self) -> FollowWake {
        self.chain.wake()
    }
}

impl StoreFiles for Swapped {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        self.ask_of(path)?;
        Ok(Box::new(SwappedFile {
            file: FileSystem.open(path)?,
            path: path.to_path_buf(),
            files: self.clone(),
        }))
    }

    fn stat(&self, path: &Path) -> io::Result<FileStat> {
        self.ask()?;
        StoreFiles::stat(&FileSystem, path)
    }

    fn list(&self, dir: &Path) -> io::Result<Listing<'_>> {
        self.ask()?;
        FileSystem.list(dir)
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        FileSystem.canonical(path)
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        self.ask().map_err(FollowError::Io)?;
        let chain = SwappedChain { chain: LocalChain::new(path, options.tapes), files: self.clone() };
        Ok(Box::new(match from {
            Some(from) => ChainFollower::over_from(chain, from, options.poll)?,
            None => ChainFollower::over(chain, options.start, options.poll)?,
        }))
    }

    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, ww_tape_fs::mapped::MapError> {
        self.ask_of(path).map_err(ww_tape_fs::mapped::MapError::Fs)?;
        FileSystem.map(path)
    }

    fn name(&self) -> &'static str {
        "files swapped under their reader"
    }
}

fn notes() -> TrackDefOwned {
    common::track(1, 1, "notes", "a", EventsDef::INSTANTS)
}

/// In a stream file of its own.
fn packets() -> TrackDefOwned {
    common::track(2, 1, "packets", "a", EventsDef { ends: Ends::Instants, flags: true })
}

fn id(def: &TrackDefOwned) -> TrackId {
    eventfull_store::describe::track_def_id(def)
}

/// A run begun in `store`, with its two tracks.
struct Run {
    w: common::W<eventfull_store::StoreWriter>,
    packets: eventfull_store::EventsWriter,
}

fn begin(store: &Store, seed: u64) -> Run {
    let options = RunOptions { window: 0, ..options(8, 0) };
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&notes()).expect("notes");
    let own = EventsOptions { window: None, chain: crate::common::own_events() };
    let packets = w.add_events_track_with(&packets(), own).expect("packets");
    Run { w, packets }
}

impl Run {
    /// Items `items` onto both tracks.
    fn push(&mut self, items: std::ops::Range<i64>) {
        for i in items {
            self.w.push(1, Tick(i * 10), Tick(i * 10), 0, &i.to_le_bytes()).expect("a note");
            self.packets.push(Tick(i * 7), Tick(i * 7), 0, &[i.to_le_bytes(); 3].concat()).expect("a packet");
        }
    }

    fn close(self) -> RunId {
        let run = self.w.id();
        drop(self.packets);
        self.w.close(CloseAs::Closed).expect("close");
        run
    }
}

/// A project's life: a run is written, closed, then another process compacts the project twice. The project is closed after
/// each step but the first, so that its file ends with blocks a follower holds back and reads twice.
struct Life {
    /// The run written on between the first two versions
    written: RunId,
    /// It is open here
    open: Version,
    /// Written on, and open still: no block after its last ones shows that one was skipped
    further: Version,
    closed: Version,
    /// Compacted once, a run removed, and again, one more removed
    compacted: [Version; 2],
    /// Compacted once, then another run begun, which is open
    later: Version,
}

fn life() -> Life {
    let root = tempfile::tempdir().expect("scratch");
    let opened = || Store::open(&project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let closed = |store: Store| {
        store.close().expect("closed");
        Version::of(root.path())
    };
    let store = opened();
    let [a, b] = [1, 2].map(|seed| {
        let mut run = begin(&store, seed);
        run.push(0..100);
        run.close()
    });
    store.delete_run(a).expect("hidden");
    let mut run = begin(&store, 3);
    run.push(0..60);
    let written = run.w.id();
    store.project().flush().expect("flush");
    let open = Version::of(root.path());
    run.push(60..130);
    store.project().flush().expect("flush");
    let further = Version::of(root.path());
    run.push(130..200);
    run.close();
    let whole = closed(store);
    assert!(whole.project.starts_with(&open.project), "a writer only appends");
    let store = opened();
    store.compact().expect("compacted");
    let once = closed(store);
    let store = opened();
    let mut next = begin(&store, 4);
    next.push(0..90);
    store.project().flush().expect("flush");
    let later = Version::of(root.path());
    next.close();
    drop(store);
    once.write(root.path());
    let store = opened();
    store.delete_run(b).expect("hidden");
    store.compact().expect("compacted again");
    Life {
        written,
        open,
        further,
        closed: whole,
        compacted: [once, closed(store)],
        later,
    }
}

/// The project's runs, each with whether it is closed, hidden and removed.
type Runs = BTreeMap<RunId, (bool, bool, bool)>;

fn runs(store: &Store) -> Runs {
    let state = store.project().state();
    state.runs.iter().map(|(id, r)| (*id, (r.is_closed(), r.hidden, r.removed))).collect()
}

/// Everything read of the runs not removed: the items of the two tracks.
fn items(store: &Store) -> BTreeMap<RunId, [Vec<EventItem>; 2]> {
    let snap = store.snapshot().expect("a snapshot");
    let there = runs(store).into_iter().filter(|(_, (.., removed))| !removed);
    let of = |run: RunId, track: TrackId| {
        if let Some(r) = snap.runs.get(&run) {
            let read = r.tracks[&track].items(None, store.cache()).expect("items");
            assert_eq!(read.stopped, None);
            return read.items;
        }
        let read = store.read_run(run).expect("the run").chain_of(track).items(track, None).expect("items");
        assert_eq!(read.stopped, None);
        read.items
    };
    there.map(|(run, _)| (run, [id(&notes()), id(&packets())].map(|t| of(run, t)))).collect()
}

fn read_by(path: &Path, files: &Swapped) -> StoreOptions {
    assert!(path.exists());
    StoreOptions { files: Arc::new(files.clone()), ..StoreOptions::deterministic() }
}

/// What a reader finds that opens version `v`, none swapped under it.
fn whole(v: &Version) -> (Runs, BTreeMap<RunId, [Vec<EventItem>; 2]>) {
    let root = tempfile::tempdir().expect("scratch");
    v.write(root.path());
    let store = Store::open_read(&project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    (runs(&store), items(&store))
}

/// `swaps` of `versions` under `root`, each before the ask beside it.
fn swaps(root: &Path, versions: &[(usize, &Version)]) -> Vec<(usize, Swap)> {
    let swap = |v: &Version| -> Swap {
        let (root, v) = (root.to_path_buf(), v.clone());
        Box::new(move || v.swap_in(&root))
    };
    versions.iter().map(|(at, v)| (*at, swap(v))).collect()
}

/// `store` read right after a read that `last` came under: one of the `states` it went through, and `last` whole after one more
/// refresh, or at once when it shows it.
fn assert_reads_last(store: &Store, states: &[Runs], last: &(Runs, BTreeMap<RunId, [Vec<EventItem>; 2]>), at: &str) {
    let now = runs(store);
    assert!(states.contains(&now), "{at}: a state the project never had: {now:?}");
    if now != last.0 {
        store.refresh().unwrap_or_else(|e| panic!("{at}: the next refresh: {e}"));
    }
    assert_eq!(runs(store), last.0, "{at}");
    assert_eq!(items(store), last.1, "{at}");
    assert_eq!((store.follow_damage(), store.follow_passed()), (vec![], 0), "{at}");
    assert!(!store.refresh().expect("nothing more"), "{at}: nothing more to read");
}

/// The gaps between two compacts under one read, in asks.
const APART: [usize; 5] = [1, 2, 5, 12, 25];

/// Read with `read` a project that is `first`, then `versions`, each swapped in before the asks `at` gives of n, for every n
/// up to the one no ask reaches; `begin` gives the reader before.
fn at_every_ask(
    first: &Version,
    versions: &[&Version],
    at: impl Fn(usize) -> Vec<usize>,
    begin: impl Fn(&Path, &Swapped) -> Option<Store>,
    read: impl Fn(Option<Store>, &Path, &Swapped) -> Store,
) {
    let states: Vec<Runs> = std::iter::once(&first).chain(versions).map(|v| whole(v).0).collect();
    let last = whole(versions.last().expect("a version"));
    for n in 1.. {
        let root = tempfile::tempdir().expect("scratch");
        let files = Swapped::default();
        first.write(root.path());
        let begun = begin(root.path(), &files);
        let planned: Vec<_> = at(n).into_iter().zip(versions.iter().copied()).collect();
        files.plan(swaps(root.path(), &planned));
        let store = read(begun, root.path(), &files);
        if !files.is_done() {
            assert!(n > 10, "the read asks the files: {n}");
            return;
        }
        files.plan([]);
        assert_reads_last(&store, &states, &last, &format!("swapped before ask {:?}", at(n)));
    }
}

fn open(root: &Path, files: &Swapped) -> Store {
    let path = project_path(root);
    Store::open_read(&path, read_by(&path, files), Follow::OnRefresh).expect("open to read")
}

/// The runs of the store, and the notes of each.
fn notes_read(store: &Store) -> (Runs, Vec<Vec<EventItem>>) {
    let of = |run: &RunId| {
        let read = store
            .read_run(*run)
            .expect("the run")
            .chain_of(id(&notes()))
            .items(id(&notes()), None)
            .expect("items");
        assert_eq!(read.stopped, None);
        read.items
    };
    let runs = runs(store);
    let items = runs.keys().map(of).collect();
    (runs, items)
}

/// A project in a folder of pieces replaced by a later copy of it, cut at other places, before every ask of an open: what is
/// read is of one folder. The walk looks at the folder once per piece, not at each block.
#[test]
fn an_open_reads_one_folder_whole_whenever_another_takes_its_place() {
    let root = tempfile::tempdir().expect("scratch");
    let project = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let made = |name: &str, cut: bool, seeds: std::ops::Range<u64>| {
        let path = root.path().join(name);
        let store = Store::open(&path, options.clone()).expect("open");
        for seed in seeds {
            let run = RunOptions { window: 0, ..crate::live::options(8, 0) };
            let mut w = common::W::new(store.begin_run(&common::run_record(seed), run).expect("begin"));
            w.add_clock(&common::clock(HOST, "host")).expect("clock");
            w.add_events_track(&notes()).expect("notes");
            for i in 0..100_i64 {
                w.push(1, Tick(i * 10), Tick(i * 10), 0, &i.to_le_bytes()).expect("a note");
            }
            w.close(CloseAs::Closed).expect("close");
            if cut {
                store.project().cut_labelled(None).expect("cut");
            }
        }
        store.close().expect("closed");
        let read = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
        (path, notes_read(&read))
    };
    let (before, was) = made("before", true, 1..3);
    let (after, is) = made("after", false, 1..5);
    assert_ne!(was, is);
    let copy = |from: &Path, to: &Path| {
        std::fs::create_dir(to).expect("a folder");
        for file in std::fs::read_dir(from).expect("listed") {
            let file = file.expect("a file").path();
            std::fs::copy(&file, to.join(file.file_name().expect("a name"))).expect("copied");
        }
    };
    for n in 1.. {
        let place = tempfile::tempdir().expect("scratch");
        let [path, next, old] = ["p", "next", "old"].map(|name| place.path().join(name));
        copy(&before, &path);
        copy(&after, &next);
        let files = Swapped::default();
        let swap: Swap = {
            let path = path.clone();
            Box::new(move || {
                std::fs::rename(&path, old).expect("moved away");
                std::fs::rename(next, &path).expect("moved in");
            })
        };
        files.plan([(n, swap)]);
        let store = Store::open_read(&path, read_by(&path, &files), Follow::OnRefresh);
        if !files.is_done() {
            assert!(n > 10, "the read asks the files: {n}");
            return;
        }
        files.plan([]);
        let store = store.unwrap_or_else(|e| panic!("swapped before ask {n}: {e}"));
        store.refresh().unwrap_or_else(|e| panic!("swapped before ask {n}: the next refresh: {e}"));
        assert_eq!(notes_read(&store), is, "swapped before ask {n}");
    }
}

crate::common::on_both_layouts! {
fn an_open_reads_the_project_whole_whenever_it_is_compacted() {
    let life = life();
    for first in [&life.open, &life.closed] {
        at_every_ask(first, &[&life.compacted[0]], |n| vec![n], |_, _| None, |_, root, files| open(root, files));
    }
}
}

crate::common::on_both_layouts! {
fn an_open_reads_the_project_whole_when_it_is_compacted_twice() {
    let life = life();
    let [once, twice] = &life.compacted;
    for apart in APART {
        at_every_ask(
            &life.closed,
            &[once, twice],
            |n| vec![n, n + apart],
            |_, _| None,
            |_, root, files| open(root, files),
        );
    }
}
}

/// A reader of the project while its run was open; the writer closed the run since.
fn reader_behind(life: &Life) -> impl Fn(&Path, &Swapped) -> Option<Store> + '_ {
    |root, files| {
        life.open.write(root);
        let store = open(root, files);
        assert!(store.snapshot().expect("a snapshot").runs.contains_key(&life.written), "the run is followed");
        // the store keeps the files it read open
        assert_eq!(items(&store).len(), 3);
        life.closed.write(root);
        Some(store)
    }
}

fn refreshed(store: Option<Store>) -> Store {
    let store = store.expect("begun");
    store.refresh().expect("refresh");
    store
}

crate::common::on_both_layouts! {
fn a_refresh_reads_the_project_whole_whenever_it_is_compacted() {
    let life = life();
    let once = &life.compacted[0];
    at_every_ask(&life.closed, &[once], |n| vec![n], reader_behind(&life), |store, _, _| refreshed(store));
}
}

crate::common::on_both_layouts! {
/// A run begun after the compact is followed in the new file: its chunks are read there, not in the file kept open.
fn a_refresh_reads_a_run_begun_after_the_compact() {
    let life = life();
    at_every_ask(&life.closed, &[&life.later], |n| vec![n], reader_behind(&life), |store, _, _| refreshed(store));
}
}

crate::common::on_both_layouts! {
fn a_refresh_reads_the_project_whole_when_it_is_compacted_twice() {
    let life = life();
    let [once, twice] = &life.compacted;
    for apart in APART {
        at_every_ask(
            &life.closed,
            &[once, twice],
            |n| vec![n, n + apart],
            reader_behind(&life),
            |store, _, _| refreshed(store),
        );
    }
}
}

crate::common::on_both_layouts! {
/// A project replaced again and again, faster than it is read: the read ends still, and reads the file once it stays.
fn a_read_ends_while_the_project_is_replaced_without_end() {
    let life = life();
    let [once, twice] = &life.compacted;
    let last = whole(twice);
    for every in [1, 3, 10, 40] {
        let root = tempfile::tempdir().expect("scratch");
        let files = Swapped::default();
        let store = reader_behind(&life)(root.path(), &files).expect("begun");
        let versions: Vec<_> = (1..2_000).map(|i| (i * every, if i % 2 == 0 { once } else { twice })).collect();
        files.plan(swaps(root.path(), &versions));
        _ = store.refresh();
        assert!(!files.is_done(), "every {every} asks: given up while the file is still replaced");
        twice.swap_in(root.path());
        files.plan([]);
        store.refresh().expect("the file stays now");
        assert_eq!((runs(&store), items(&store)), last, "every {every} asks");
    }
}
}

/// A stream file that another one takes the place of while its run is followed: the chunks shown are those of one file.
/// None takes the place of a piece file in a folder.
#[test]
fn a_stream_file_replaced_under_a_refresh_is_read_anew() {
    let life = life();
    let track = id(&packets());
    let name = eventfull_store::layout::stream_file(Path::new(""), life.written, track);
    let (short, long) = (&life.open.streams[&name], &life.closed.streams[&name]);
    let sealed = |bytes: &[u8]| {
        let root = tempfile::tempdir().expect("scratch");
        life.open.write(root.path());
        std::fs::write(eventfull_store::layout::files_dir(&project_path(root.path())).join(&name), bytes).expect("written");
        let store = open(root.path(), &Swapped::default());
        followed(&store, life.written, track)
    };
    let (fewer, more) = (sealed(short), sealed(long));
    assert!(fewer.len() < more.len(), "{} and {}", fewer.len(), more.len());
    for (from, to, want) in [(long, short, &fewer), (short, long, &more), (long, long, &more)] {
        for running in [false, true] {
            for n in 1.. {
                let root = tempfile::tempdir().expect("scratch");
                let files = Swapped::default();
                life.open.write(root.path());
                let path = eventfull_store::layout::files_dir(&project_path(root.path())).join(&name);
                let swap = |bytes: &[u8]| -> Swap {
                    let (path, bytes) = (path.clone(), bytes.to_vec());
                    Box::new(move || replace(&path, &bytes))
                };
                let store = if running {
                    let store = open(root.path(), &files);
                    assert_eq!(followed(&store, life.written, track), fewer, "read through a file kept open");
                    std::fs::write(&path, from).expect("the writer goes on");
                    files.plan([(n, swap(to))]);
                    refreshed(Some(store))
                } else {
                    std::fs::write(&path, from).expect("the stream file");
                    files.plan([(n, swap(to))]);
                    open(root.path(), &files)
                };
                if !files.is_done() {
                    break;
                }
                files.plan([]);
                store.refresh().expect("refresh");
                assert_eq!(&followed(&store, life.written, track), want, "running {running}, before ask {n}");
                assert_eq!((store.follow_damage(), store.follow_passed()), (vec![], 0));
            }
        }
    }
}

/// The items of track `track` of the followed run `run`, their bytes read.
fn followed(store: &Store, run: RunId, track: TrackId) -> Vec<EventItem> {
    let snap = store.snapshot().expect("a snapshot");
    let read = snap.runs[&run].tracks[&track].items(None, store.cache()).expect("items");
    assert_eq!(read.stopped, None);
    read.items
}

crate::common::on_both_layouts! {
/// A copier's measure ends too, and says the ends of one file.
fn a_measure_reads_the_project_whole_whenever_it_is_compacted() {
    let life = life();
    let once = &life.compacted[0];
    for running in [false, true] {
        for n in 1.. {
            let root = tempfile::tempdir().expect("scratch");
            let path = project_path(root.path());
            let files = Swapped::default();
            life.open.write(root.path());
            let mut measure = Measure::over(Arc::new(files.clone()), &path, 10);
            if running {
                measure.measure().expect("measured");
            }
            life.closed.write(root.path());
            files.plan(swaps(root.path(), &[(n, once)]));
            let first = measure.measure().expect("measured");
            let is_done = files.is_done();
            files.plan([]);
            if !is_done {
                break;
            }
            let ends = [&life.closed, once].map(|v| v.project.len() as u64);
            let [got] = first.project.as_slice() else {
                panic!("one file: {first:?}")
            };
            assert!(ends.contains(&got.end) && !got.damaged && got.closed, "before ask {n}: {got:?}");
            let next = measure.measure().expect("measured").project;
            assert_eq!(next[0].end, ends[1], "before ask {n}");
            let told = !running || got.end == ends[1] && got.replaced || next[0].replaced;
            assert!(told, "a copier hears of the new file: before ask {n}");
        }
    }
}
}

/// How a read fails: one ww_tape_fs tries again, and one after which it drops the block it was to hand out.
const FAILURES: [io::ErrorKind; 2] = [io::ErrorKind::TimedOut, io::ErrorKind::Other];

crate::common::on_both_layouts! {
/// A read that fails at any ask, once: the next one shows the project whole, no block skipped.
fn a_refresh_after_a_failed_read_skips_no_block() {
    let life = life();
    for (now, kind) in [&life.further, &life.closed, &life.compacted[0], &life.later]
        .into_iter()
        .flat_map(|v| FAILURES.map(|k| (v, k)))
    {
        let last = whole(now);
        for n in 1.. {
            let root = tempfile::tempdir().expect("scratch");
            let files = Swapped::default();
            life.open.write(root.path());
            let store = open(root.path(), &files);
            assert_eq!(items(&store).len(), 3);
            if now.project.starts_with(&life.open.project) {
                now.write(root.path());
            } else {
                now.swap_in(root.path());
            }
            files.plan_failure(n, kind);
            let first = store.refresh();
            if !files.has_failed() {
                first.expect("nothing failed");
                assert!(n > 10, "the read asks the files: {n}");
                break;
            }
            files.plan([]);
            store.refresh().unwrap_or_else(|e| panic!("{kind} at ask {n}: the next refresh: {e}"));
            assert_eq!((runs(&store), items(&store)), last, "{kind} at ask {n}, {first:?}");
            assert_eq!((store.follow_damage(), store.follow_passed()), (vec![], 0), "{kind} at ask {n}");
        }
    }
}
}

crate::common::on_both_layouts! {
/// The same for the first read: an open fails, or gives a store that is whole after its next refresh.
fn an_open_with_a_failed_read_skips_no_block() {
    let life = life();
    for (now, kind) in [&life.closed, &life.further].into_iter().flat_map(|v| FAILURES.map(|k| (v, k))) {
        let last = whole(now);
        for n in 1.. {
            let root = tempfile::tempdir().expect("scratch");
            let files = Swapped::default();
            now.write(root.path());
            let path = project_path(root.path());
            files.plan_failure(n, kind);
            let opened = Store::open_read(&path, read_by(&path, &files), Follow::OnRefresh);
            let has_failed = files.has_failed();
            files.plan([]);
            if let Ok(store) = opened {
                store.refresh().unwrap_or_else(|e| panic!("{kind} at ask {n}: the next refresh: {e}"));
                assert_eq!((runs(&store), items(&store)), last, "{kind} at ask {n}");
                assert_eq!((store.follow_damage(), store.follow_passed()), (vec![], 0), "{kind} at ask {n}");
            }
            if !has_failed {
                assert!(n > 10, "the read asks the files: {n}");
                break;
            }
        }
    }
}
}

crate::common::on_both_layouts! {
/// A measure that failed is made again: the ends are those of the files, and the file is not said to be another one.
fn a_measure_after_a_failed_read_skips_no_block() {
    let life = life();
    for kind in FAILURES {
        for n in 1.. {
            let root = tempfile::tempdir().expect("scratch");
            let path = project_path(root.path());
            let files = Swapped::default();
            life.open.write(root.path());
            let mut measure = Measure::over(Arc::new(files.clone()), &path, 10);
            measure.measure().expect("measured");
            life.closed.write(root.path());
            files.plan_failure(n, kind);
            let first = measure.measure();
            if !files.has_failed() {
                first.expect("nothing failed");
                break;
            }
            files.plan([]);
            let next = measure.measure().unwrap_or_else(|e| panic!("{kind} at ask {n}: the next measure: {e}"));
            let [got] = next.project.as_slice() else {
                panic!("one file: {next:?}")
            };
            assert_eq!(got.end, life.closed.project.len() as u64, "{kind} at ask {n}");
            assert!(got.closed && !got.damaged && !got.replaced, "{kind} at ask {n}: {got:?}");
            assert_eq!(next.streams.len(), life.closed.streams.len(), "{kind} at ask {n}");
            for s in &next.streams {
                let name = life.closed.streams.keys().find(|f| s.path.ends_with(f)).expect("one of them");
                assert_eq!(s.end, life.closed.streams[name].len() as u64, "{kind} at ask {n}: {s:?}");
                assert!(!s.replaced, "{kind} at ask {n}: {s:?}");
            }
        }
    }
}
}
