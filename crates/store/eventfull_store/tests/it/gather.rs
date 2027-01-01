//! What an opening needs, gathered in a project file's newest piece (CORE-248): how few places of the file an opening then
//! reads, and that nothing of the project is lost by it, whatever is asked after and wherever a gather is killed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eventfull_core::{ActorId, CallOwned, ClockSpan, EntryRef, ProjectState, RunId};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    Aborted, CloseAs, FileStat, FileSystem, Follow, FollowChain, GatherOptions, Gathered, Listing, MapTape, ProjectFile, ProjectOptions,
    RunOptions, Store, StoreFile, StoreFiles, StoreOptions, default_codec,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use shrink_wrap::{DeserializeShrinkWrap as _, DeserializeShrinkWrapOwned as _};
use ww_tape::{ByteSource, DescribeOwned, Element, ElementDesc};
use ww_tape_fs::FsError;
use ww_tape_fs::follow::{FollowError, FollowFrom, FollowOptions};

use crate::common::{self, W};
use crate::common_paths::{put, value};
use crate::open_reads::add_run;
use crate::series::{id, voltage};

/// Bytes of the blocks a window on another PC keeps of a file.
pub const BLOCK_BYTES: u64 = 256 << 10;
const DATA: &str = "data/gain";

/// Options whose close gathers whatever it gains.
pub fn always() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions { bytes_min: Bytes::new(0), times_min: 0, ..Default::default() },
        ..ProjectOptions::deterministic()
    }
}

/// Options whose close never gathers.
pub fn never() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(u64::MAX),
            times_min: 0,
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    }
}

/// Options that gather a file of any length when it gains twice what it writes.
fn worth_it() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions { bytes_min: Bytes::new(0), times_min: 2, ..Default::default() },
        ..ProjectOptions::deterministic()
    }
}

/// The file system, each read of a file noted.
#[derive(Debug, Default)]
pub struct Counted {
    files: FileSystem,
    reads: Arc<Mutex<Vec<(u64, u64)>>>,
    /// Each file read and the blocks read of it
    by_file: Arc<Mutex<BTreeSet<(PathBuf, u64)>>>,
    counts: Arc<Mutex<BTreeMap<PathBuf, usize>>>,
    opened: Mutex<BTreeSet<PathBuf>>,
}

#[derive(Debug)]
struct CountedFile {
    file: Box<dyn StoreFile>,
    path: PathBuf,
    reads: Arc<Mutex<Vec<(u64, u64)>>>,
    by_file: Arc<Mutex<BTreeSet<(PathBuf, u64)>>>,
    counts: Arc<Mutex<BTreeMap<PathBuf, usize>>>,
}

impl Counted {
    /// The blocks the reads so far touched.
    pub fn blocks(&self) -> BTreeSet<u64> {
        let reads = self.reads.lock().expect("no test thread panicked");
        let blocks = |(at, len): &(u64, u64)| *at / BLOCK_BYTES..=(at + len.saturating_sub(1)) / BLOCK_BYTES;
        reads.iter().flat_map(blocks).collect()
    }

    /// The files the reads so far touched, each with its blocks read.
    pub fn blocks_by_file(&self) -> BTreeMap<PathBuf, usize> {
        let mut files = BTreeMap::new();
        for (path, _) in self.by_file.lock().expect("no test thread panicked").iter() {
            *files.entry(path.clone()).or_default() += 1;
        }
        files
    }

    /// The blocks the reads so far touched of the file at `path`.
    pub fn blocks_of(&self, path: &Path) -> BTreeSet<u64> {
        let read = self.by_file.lock().expect("no test thread panicked");
        read.iter().filter(|(of, _)| of == path).map(|(_, block)| *block).collect()
    }

    /// The files the reads so far touched, each with the count of its reads.
    pub fn reads_by_file(&self) -> BTreeMap<PathBuf, usize> {
        self.counts.lock().expect("no test thread panicked").clone()
    }

    /// The bytes the reads so far took, a byte read twice counted twice.
    pub fn bytes(&self) -> u64 {
        self.reads.lock().expect("no test thread panicked").iter().map(|(_, len)| len).sum()
    }

    /// Whether a read so far took the byte at `at`.
    pub fn has_read(&self, at: u64) -> bool {
        self.times_read(at) > 0
    }

    /// How many reads so far took the byte at `at`.
    pub fn times_read(&self, at: u64) -> usize {
        let reads = self.reads.lock().expect("no test thread panicked");
        reads.iter().filter(|(from, len)| (*from..from + len).contains(&at)).count()
    }
}

impl ByteSource for CountedFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.reads.lock().expect("no test thread panicked").push((offset, buf.len() as u64));
        let blocks = offset / BLOCK_BYTES..=(offset + (buf.len() as u64).saturating_sub(1)) / BLOCK_BYTES;
        *self.counts.lock().expect("no test thread panicked").entry(self.path.clone()).or_default() += 1;
        let mut by_file = self.by_file.lock().expect("no test thread panicked");
        by_file.extend(blocks.map(|b| (self.path.clone(), b)));
        drop(by_file);
        self.file.read_at(offset, buf)
    }
}

impl StoreFile for CountedFile {
    fn stat(&self) -> Result<FileStat, FsError> {
        self.file.stat()
    }
}

impl StoreFiles for Counted {
    fn open(&self, path: &Path) -> Result<Box<dyn StoreFile>, FsError> {
        self.opened.lock().expect("no test thread panicked").insert(path.to_path_buf());
        let (reads, by_file) = (Arc::clone(&self.reads), Arc::clone(&self.by_file));
        let (file, path) = (self.files.open(path)?, path.to_path_buf());
        let counts = Arc::clone(&self.counts);
        Ok(Box::new(CountedFile { file, path, reads, by_file, counts }))
    }

    fn stat(&self, path: &Path) -> std::io::Result<FileStat> {
        self.files.stat(path)
    }

    fn list(&self, dir: &Path) -> std::io::Result<Listing<'_>> {
        self.files.list(dir)
    }

    fn canonical(&self, path: &Path) -> std::io::Result<PathBuf> {
        self.files.canonical(path)
    }

    fn follow(&self, path: &Path, options: FollowOptions, from: Option<FollowFrom>) -> Result<Box<dyn FollowChain>, FollowError> {
        self.files.follow(path, options, from)
    }

    fn map(&self, path: &Path) -> Result<Box<dyn MapTape>, ww_tape_fs::mapped::MapError> {
        self.files.map(path)
    }

    fn name(&self) -> &'static str {
        "counted files"
    }
}

/// A copy of the project file at `path`, of which this process has read nothing.
pub fn unread(path: &Path, name: &str) -> PathBuf {
    let copy = path.with_file_name(name);
    std::fs::copy(path, &copy).expect("copied");
    copy
}

/// The blocks an open to read of the project at `path` touches, all its closed runs opened; how many runs those are.
fn blocks_of_open(path: &Path) -> (u64, usize) {
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(path, options, Follow::OnRefresh).expect("a store");
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    let closed = store.snapshot().expect("a snapshot").closed.clone();
    for run in &closed {
        store.read_run(*run).expect("the run opens");
    }
    (files.blocks().len() as u64, closed.len())
}

/// A closed run of `values` samples in the project's file.
pub fn long_run(project: &ProjectFile, seed: u64, values: i32) -> RunId {
    long_run_from(project, seed, values, Tick(0))
}

/// [long_run] that states no end of its track, as a run an older build wrote (CORE-251).
pub fn long_run_unstated(project: &ProjectFile, seed: u64, values: i32) -> RunId {
    let w = long_run_begun(project, seed, values, Tick(0));
    w.state_ends(Vec::new()).expect("no ends stated");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    run
}

/// [long_run], its first sample at `from`.
fn long_run_from(project: &ProjectFile, seed: u64, values: i32, from: Tick) -> RunId {
    let w = long_run_begun(project, seed, values, from);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    run
}

/// [long_run_from] with every sample pushed, not closed yet.
fn long_run_begun(project: &ProjectFile, seed: u64, values: i32, from: Tick) -> W<eventfull_store::RunWriter> {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
    w.chain = eventfull_store::SeriesChain::Shared;
    common::add_clocks(&mut w);
    w.add_series_track(&voltage(), from, default_codec(ElementDesc::of(Element::I32))).expect("a track");
    // values no codec makes small
    let noise = (0..values).map(|v| v.wrapping_mul(0x9E37_79B1_u32.cast_signed()) ^ i32::try_from(seed).expect("a small seed"));
    w.push_samples(10, &noise.collect::<Vec<_>>()).expect("samples");
    w
}

/// A run with a series in a stream file of its own, on a clock that nothing else of the run counts, still written. An
/// `older` build's leaves the project file without the series.
fn run_with_stream(project: &ProjectFile, seed: u64, older: bool) -> W<eventfull_store::RunWriter> {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
    if older {
        w.leave_streams_undefined();
    }
    w.chain = crate::common::own_series();
    common::add_clocks(&mut w);
    w.add_series_track(&voltage(), Tick(0), default_codec(ElementDesc::of(Element::I32)))
        .expect("a track");
    w.push_samples(10, &(0..5000).collect::<Vec<i32>>()).expect("samples");
    w
}

/// A copy in `to` of a project written in `from`, of a run whose stream track the project file does not define: an older
/// build's killed writer's, recovered.
pub fn recovered_without_stream_tracks(from: &Path, to: &Path) -> PathBuf {
    let project = common::project_with(from, never());
    let mut w = run_with_stream(&project, 1, true);
    w.seal_all().expect("sealed");
    let run = w.id();
    // the files as a kill leaves them
    let (path, files) = (common::project_path(from), common::stream_path(from, run, id(&voltage())));
    let (copy, copied) = (common::project_path(to), common::stream_path(to, run, id(&voltage())));
    std::fs::create_dir_all(copied.parent().expect("a folder")).expect("made");
    std::fs::copy(&path, &copy).expect("copied");
    std::fs::copy(&files, &copied).expect("copied");
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");

    let store = Store::open(&copy, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("recovered");
    store.close().expect("closed");
    copy
}

/// The files an open to read of the project at `path` opens, the project file left out.
fn others_opened(path: &Path) -> Vec<PathBuf> {
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(path, options, Follow::OnRefresh).expect("a store");
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    let opened = files.opened.lock().expect("no test thread panicked");
    opened.iter().filter(|p| p.as_path() != path).cloned().collect()
}

/// The chunks and samples the store reads of the series [run_with_stream] writes.
fn assert_stream_reads(root: &Path, run: RunId) {
    let r = common::run_reader(root, run);
    let track = id(&voltage());
    assert!(r.streams.contains_key(&track), "read in its stream file");
    let samples: u64 = r.chain_of(track).chunks(track).expect("chunks").iter().map(|c| c.count).sum();
    assert_eq!(samples, 5000);
}

/// The state of the project at `path`, read by a store that follows it, and by one call.
fn states(path: &Path) -> (ProjectState, ProjectState) {
    let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    (store.project().state(), ProjectFile::read_state(path).expect("the state"))
}

fn edit(project: &ProjectFile, n: u8) -> EntryRef {
    project
        .call(CallOwned::EditPaths(eventfull_core::EditPathsOwned { edits: vec![put(DATA, value(n))] }))
        .expect("an edit")
}

fn at_data(path: &Path) -> Option<eventfull_core::PathValueOwned> {
    let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    store.path_value(DATA)
}

/// The blocks an opening touches are those of the newest piece and of the older pieces' indexes: neither more runs nor
/// longer ones add others.
#[test]
fn an_opening_touches_the_newest_piece_and_the_indexes_alone() {
    // runs, values of each
    for (runs, values) in [(20_u64, 500_000), (20, 1_500_000), (100, 500_000)] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        let project = common::project_with(root.path(), never());
        for seed in 0..runs {
            long_run(&project, seed, values);
        }
        project.close().expect("closed");
        let (before, seen) = blocks_of_open(&unread(&path, "before.wwt"));
        assert_eq!(seen as u64, runs);
        assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);

        assert_eq!(common::piece_spans(&path).len(), 2, "gathered once, not again by the close");
        let newest = common::piece_spans(&path).pop().expect("a piece").len() as u64;
        let (touched, seen) = blocks_of_open(&unread(&path, "after.wwt"));
        assert_eq!(seen as u64, runs);
        // the ends of both pieces, the file's head, and a block more where each stretch begins
        let most = newest / BLOCK_BYTES + 5;
        assert!(touched <= most, "{runs} runs of {values}: {touched} blocks, at most {most}");
        assert!(before > 2 * most, "the count sees an opening that reads the whole file: {before} blocks");
    }
}

crate::common::on_both_layouts! {
/// A run's clocks are known from the project file alone: its close defines the tracks of its stream files there too.
fn an_opening_opens_no_stream_file() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let runs: Vec<RunId> = (0..3)
        .map(|seed| {
            let w = run_with_stream(&project, seed, false);
            let run = w.id();
            w.close(CloseAs::Closed).expect("closed");
            run
        })
        .collect();
    project.close().expect("closed");
    assert_eq!(others_opened(&path), Vec::<PathBuf>::new());
    for run in &runs {
        assert_stream_reads(root.path(), *run);
    }

    // a run taken up again writes on in its stream file, and closes the same
    let w = common::InProject::reopen(root.path(), runs[0], RunOptions::deterministic()).expect("reopened");
    w.close(CloseAs::Closed).expect("closed");
    assert_eq!(others_opened(&path), Vec::<PathBuf>::new());
    assert_stream_reads(root.path(), runs[0]);
}
}

/// Which layer shows where is known from the runs' indexes: asking for a series track reads no chunk of its runs. Nor
/// does its merge, which takes each run's stretches as the run's close stated them (CORE-251).
#[test]
fn a_series_track_is_asked_without_a_chunk_of_its_runs() {
    const RUNS: i64 = 6;
    const VALUES: i32 = 200_000;
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), always());
    let apart = 1_000_000_000_000;
    let runs: Vec<RunId> = (0..RUNS).map(|k| long_run_from(&project, k.cast_unsigned(), VALUES, Tick(k * apart))).collect();
    project.close().expect("closed");
    let options = StoreOptions { project: always(), ..StoreOptions::deterministic() };
    let store = Store::open(&path, options).expect("a store");
    // the first shows as far as its samples reach, each other over a range
    for (k, run) in (0..RUNS).zip(&runs) {
        let span = TickSpan::new(Tick(k * apart), Tick((k + 1) * apart)).expect("ordered");
        let range = (k > 0).then_some(ClockSpan { clock: common::HOST, span });
        store.put(*run, &[id(&voltage())], range, Aborted::Refuse).expect("put");
    }
    store.close().expect("closed");

    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&unread(&path, "copy.wwt"), options, Follow::OnRefresh).expect("a store");
    for run in &runs {
        store.read_run(*run).expect("the run opens");
    }
    let opened = files.blocks();
    let track = store.timeline().expect("a timeline").track(id(&voltage())).expect("the track");
    let asked: Vec<u64> = files.blocks().difference(&opened).copied().collect();
    assert_eq!(asked, Vec::<u64>::new(), "blocks read to know which run shows where");

    let reach = track.coverage(TickSpan::new(Tick(0), Tick(apart)).expect("ordered"));

    let merge = track.series_merge().expect("a merge");
    let last = merge.stretches[0].last_tick().expect("a last sample");
    let shown: Vec<_> = reach.iter().filter(|c| c.owner.is_some()).map(|c| c.span).collect();
    assert_eq!(shown, [TickSpan::new(Tick(0), Tick(last + 1)).expect("ordered")], "the reach is the samples'");
    let first: Vec<Option<i64>> = merge.stretches.iter().map(eventfull_store::LayerStretch::first_tick).collect();
    assert_eq!(first, (0..RUNS).map(|k| Some(k * apart)).collect::<Vec<_>>());
    assert!(merge.stretches.iter().all(|s| s.samples() == (0..u64::from(VALUES.cast_unsigned()))), "{merge:?}");
    assert!(merge.holes.is_empty(), "{:?}", merge.holes);
    assert_eq!(files.blocks().len(), opened.len(), "the merge reads no chunk head");
    for run in &runs {
        let chunks = series_chunks(&path, *run);
        assert!(!chunks.is_empty(), "the run has chunks");
        assert!(chunks.iter().all(|(_, at)| !files.has_read(*at as u64)), "no chunk of {run:?} was read");
    }
}

crate::common::on_both_layouts! {
/// To a reader of the run the project file still holds no stream track: an older build takes such a run up again as
/// it is.
fn a_run_does_not_own_its_stream_tracks_in_the_project_file() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), always());
    let w = run_with_stream(&project, 0, false);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let r = common::run_reader(root.path(), run);
    assert!(r.events.described().track_by_id(id(&voltage())).is_none());
    assert_eq!(r.streams.len(), 1);
}
}

crate::common::on_both_layouts! {
/// A run's stream tracks go with it: a compact leaves none of their definitions.
fn a_compact_removes_a_runs_stream_track_definitions() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let options = StoreOptions { project: never(), ..StoreOptions::deterministic() };
    let store = Store::open(&path, options).expect("a store");
    let mut w = store.begin_run(&common::run_record(3), RunOptions::deterministic()).expect("begun");
    let run = w.id();
    for n in [common::HOST, common::DEV] {
        w.add_clock(&common::clock(n, "a clock")).expect("a clock");
    }
    let codec = default_codec(ElementDesc::of(Element::I32));
    let mut s = w
        .add_series_track(&voltage(), Tick(0), Some(codec), crate::common::own_series())
        .expect("a track");
    s.push_samples(&(0..5000).collect::<Vec<i32>>()).expect("samples");
    drop(s);
    w.close(CloseAs::Closed).expect("closed");
    let label = |path: &Path| {
        let bytes = std::fs::read(path).expect("the file");
        bytes.windows(5).any(|b| b == b"adc.v")
    };
    assert!(label(&path), "defined in the project file");
    store.delete_run(run).expect("hidden");
    let done = store.compact().expect("compacted");
    assert_eq!(done.runs, vec![run], "{done:?}");
    store.close().expect("closed");
    assert!(!label(&path), "gone with the run");
}
}

crate::common::on_both_layouts! {
/// A closed run whose stream tracks the project file does not define, as an older build and a recovery leave it, gains
/// from the next gather.
fn a_gather_defines_the_stream_tracks_of_older_runs() {
    let (from, to) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let copy = recovered_without_stream_tracks(from.path(), to.path());
    assert_eq!(others_opened(&copy).len(), 1, "only its stream file says what clock it counts");
    let state = states(&copy).1;

    assert_eq!(ProjectFile::gather_at(&copy, always()).expect("gathered"), Gathered::Done);
    assert_eq!(others_opened(&copy), Vec::<PathBuf>::new());
    let after = states(&copy).1;
    assert_eq!((after.runs.len(), &after.items), (state.runs.len(), &state.items));
    let bytes = std::fs::read(&copy).expect("the file");
    assert_eq!(ProjectFile::gather_at(&copy, always()).expect("asked again"), Gathered::NothingToDo);
    assert!(std::fs::read(&copy).expect("the file") == bytes, "asked again it writes nothing");
}
}

#[test]
fn a_gathered_project_shows_the_same_state_and_checks_whole() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let runs: Vec<RunId> = (0..12).map(|seed| add_run(&project, seed)).collect();
    edit(&project, 3);
    project.close().expect("closed");
    let before = states(&path);
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    assert_eq!(states(&path), before);
    let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    for run in &runs {
        store.track_digest(*run, id(&voltage())).expect("the run's samples read");
    }
    let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
}

/// What the store at `path` says of each of `runs`, a text for each field: all that its definitions and describe items give.
fn told(path: &Path, runs: &[RunId]) -> Vec<BTreeMap<&'static str, String>> {
    let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let told = |run: &RunId| {
        let d = store.described(*run).expect("described");
        // the notes are each once, in no order that means something
        let notes: BTreeSet<String> = d.notes.iter().map(|n| format!("{n:?}")).collect();
        BTreeMap::from([
            ("producer", format!("{:?}", d.producer)),
            ("clocks", format!("{:?}", (&d.clocks, &d.maps))),
            ("tracks", format!("{:?}", d.tracks)),
            ("run", format!("{:?}", (&d.id, &d.run, &d.lineage_off))),
            ("of tracks", format!("{:?}", (&d.hints, &d.track_notes, &d.track_origins))),
            ("manifest", format!("{:?}", d.manifest)),
            ("bundles", format!("{:?}", d.bundles)),
            ("items", format!("{:?}", d.items)),
            ("notes", format!("{notes:?}")),
            ("others", format!("{:?}", d.others)),
            ("ends", format!("{:?}", d.stated_ends().collect::<Vec<_>>())),
        ])
    };
    runs.iter().map(told).collect()
}

/// Fails where `now` says another thing of a run than `before`, and names the field.
fn assert_told(now: &[BTreeMap<&'static str, String>], before: &[BTreeMap<&'static str, String>], when: &str) {
    assert_eq!(now.len(), before.len());
    for (n, (now, before)) in now.iter().zip(before).enumerate() {
        for (field, text) in before {
            assert_eq!(now.get(field), Some(text), "{field} of run {n}, {when}");
        }
    }
}

/// The pieces of the file at `path` and what each says it holds, with each describe item by its run.
fn said(path: &Path) -> Vec<(bool, BTreeMap<RunId, usize>)> {
    let bytes = std::fs::read(path).expect("read");
    let t = ww_tape::TapeReader::open(&bytes[..]).expect("a tape");
    let of = |n: usize| {
        let id = t.head(n).expect("a head").head.as_ref().expect("reads").0.ident.id;
        let (mut runs, mut gathered) = (BTreeMap::new(), false);
        for item in t.definitions_at(n, u64::MAX).expect("definitions").items() {
            let Ok(DescribeOwned::Item(item)) = DescribeOwned::from_ww_bytes_owned(&item) else {
                continue;
            };
            match item.ty.path.as_str() {
                "RunDescribe" => {
                    let run = eventfull_core::RunDescribeOwned::from_ww_bytes_owned(&item.value).expect("decodes").id;
                    *runs.entry(run).or_default() += 1;
                }
                "DefinitionsGathered" => {
                    assert_eq!(item.ty.wire, Some(eventfull_core::WIRE_WITHOUT_BLOBS), "no build refuses the file for it");
                    let said = eventfull_core::DefinitionsGathered::from_ww_bytes(&item.value).expect("decodes");
                    gathered |= said.piece == id.0;
                }
                _ => {}
            }
        }
        (gathered, runs)
    };
    (0..t.pieces().len()).map(of).collect()
}

/// A gather puts one describe item for each closed run, which says what its items say together, and that its piece holds every
/// definition of those before. Each run is as before, whether the mark is taken, the piece is one of several or the file is
/// read whole, after an append, a second gather and a compact too.
#[test]
fn a_gather_says_each_run_once_and_changes_nothing_of_it() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let mut runs: Vec<RunId> = (0..4).map(|seed| add_run(&project, seed)).collect();
    for seed in 4..6 {
        let w = run_with_stream(&project, seed, false);
        runs.push(w.id());
        w.close(CloseAs::Closed).expect("closed");
        project.cut().expect("cut");
    }
    runs.push(long_run_from(&project, 9, 500, Tick(0)));
    project.close().expect("closed");
    let before = told(&path, &runs);
    let several = said(&path);
    assert!(
        several.iter().any(|(_, of)| of.values().any(|n| *n > 1)),
        "a run says itself in several items: {several:?}"
    );

    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    assert_told(&told(&path, &runs), &before, "after a gather");
    let newest = said(&path).pop().expect("a piece");
    assert_eq!(newest, (true, runs.iter().map(|run| (*run, 1)).collect()));

    // a run written after it, in the piece and in one more
    let project = ProjectFile::open(&path, never()).expect("opened");
    let after = add_run(&project, 20);
    project.cut().expect("cut");
    // no put shows it, so it may be hidden and removed
    let last = long_run_from(&project, 21, 500, Tick(0));
    project.close().expect("closed");
    assert_told(&told(&path, &runs), &before, "with runs written after");
    assert!(!said(&path).pop().expect("a piece").0, "nobody gathered in the newest piece");
    let all: Vec<RunId> = runs.iter().copied().chain([after, last]).collect();
    let before = told(&path, &all);

    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    assert_told(&told(&path, &all), &before, "after a second gather");
    let newest = said(&path).pop().expect("a piece");
    assert_eq!(newest, (true, all.iter().map(|run| (*run, 1)).collect()));

    let store = Store::open(&path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("opened");
    store.delete_run(last).expect("hidden");
    store.compact().expect("compacted");
    store.close().expect("closed");
    let kept: Vec<RunId> = all.iter().copied().filter(|run| *run != last).collect();
    let before: Vec<_> = before.iter().zip(&all).filter(|(_, run)| **run != last).map(|(d, _)| d.clone()).collect();
    assert_told(&told(&path, &kept), &before, "after a compact");
    assert!(said(&path).iter().all(|(gathered, _)| !gathered), "the copy's pieces are others");

    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    assert_told(&told(&path, &kept), &before, "gathered after a compact");
    assert!(said(&path).pop().expect("a piece").0);
}

/// A run written on in the piece a gather made is read from there: the word that the piece holds all is of the pieces before.
#[test]
fn a_run_begun_in_the_piece_gathered_is_read() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), always());
    let first = add_run(&project, 1);
    project.cut().expect("cut");
    project.close().expect("closed");
    assert!(said(&path).pop().expect("a piece").0);
    let project = ProjectFile::open(&path, never()).expect("opened");
    let second = add_run(&project, 2);
    project.flush().expect("flushed");
    let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    for run in [first, second] {
        store.track_digest(run, id(&voltage())).expect("the run's samples read");
    }
    project.close().expect("closed");
}

/// A sector lost anywhere in the piece a gather made hides nothing: the older pieces hold what was gathered. An opening reads
/// the last copy of each definition alone, and the others where that one doesn't read.
#[test]
fn a_gathered_project_shows_the_same_whichever_sector_of_its_newest_piece_is_lost() {
    const SECTOR: usize = 4 << 10;
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let runs: Vec<RunId> = (0..12).map(|seed| add_run(&project, seed)).collect();
    edit(&project, 3);
    project.close().expect("closed");
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    let read = |path: &Path| {
        let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
        let digests = runs.iter().map(|run| store.track_digest(*run, id(&voltage())).expect("the run's samples read"));
        (digests.collect::<Vec<_>>(), store.project().state(), told(path, &runs))
    };
    let want = read(&path);
    let bytes = std::fs::read(&path).expect("read");
    let newest = common::piece_spans(&path).pop().expect("a piece");
    for (n, at) in (newest.start as usize..newest.end as usize).step_by(SECTOR).enumerate() {
        let mut hurt = bytes.clone();
        hurt[at..(at + SECTOR).min(newest.end as usize)].fill(0);
        let copy = path.with_file_name(format!("lost-{n}.wwt"));
        std::fs::write(&copy, hurt).expect("written");
        let when = format!("the sector at byte {at} of {newest:?} lost");
        let now = read(&copy);
        assert_eq!((now.0, now.1), (want.0.clone(), want.1.clone()), "{when}");
        assert_told(&now.2, &want.2, &when);
    }
}

/// An undo and a redo take back entries of before one gather and of before two, as they do in a file never gathered.
#[test]
fn undo_and_redo_reach_past_two_gathers() {
    for options in [always, never] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        let project = common::project_with(root.path(), options());
        add_run(&project, 1);
        let first = edit(&project, 1);
        project.close().expect("closed");
        let project = ProjectFile::open(&path, options()).expect("opened");
        let second = edit(&project, 2);
        project.close().expect("closed");

        let project = ProjectFile::open(&path, options()).expect("opened");
        assert!(project.call_of(first).is_some(), "the first edit is told");
        assert!(project.undo_next().is_some(), "an undo is offered");
        assert_ne!(project.undo().expect("undone"), second);
        project.close().expect("closed");
        assert_eq!(at_data(&path), Some(value(1)), "the second edit undone");

        let project = ProjectFile::open(&path, options()).expect("opened");
        project.undo().expect("undone");
        project.close().expect("closed");
        assert_eq!(at_data(&path), None, "the first edit undone");

        for n in [1, 2] {
            let project = ProjectFile::open(&path, options()).expect("opened");
            assert!(project.redo_next().is_some(), "a redo is offered");
            project.redo().expect("redone");
            project.close().expect("closed");
            assert_eq!(at_data(&path), Some(value(n)), "edit {n} redone");
        }
        let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
        assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
    }
}

/// A writer that undoes an entry of before the gather and is killed leaves a project every reader opens right, one that
/// follows it meanwhile too.
#[test]
fn an_undo_past_a_gather_is_read_without_a_close() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), always());
    edit(&project, 1);
    edit(&project, 2);
    project.close().expect("closed");

    let reader = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let project = ProjectFile::open(&path, always()).expect("opened");
    project.undo().expect("undone");
    project.flush().expect("flushed");
    reader.refresh().expect("refreshed");
    assert_eq!(reader.path_value(DATA), Some(value(1)), "a reader that follows");
    let copy = unread(&path, "killed.wwt");
    assert_eq!(at_data(&copy), Some(value(1)), "a reader that opens then");
    let again = ProjectFile::open(&copy, always()).expect("a writer after the kill");
    assert!(again.lost().is_empty(), "{:?}", again.lost());
    again.undo().expect("undone");
    again.close().expect("closed");
    assert_eq!(at_data(&copy), None);
    drop(project);
}

/// A gather killed after any byte it wrote leaves a project of the state before, which opens to read and to write.
#[test]
fn a_gather_killed_at_any_step_leaves_the_state() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    for seed in 0..3 {
        add_run(&project, seed);
    }
    edit(&project, 1);
    project.close().expect("closed");
    let before = states(&path);
    let whole_until = common::pieces_of(&path).concat().len();
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    let bytes = std::fs::read(&path).expect("the file");
    // the end of the piece before is written over by the piece after it: from there on, cut at each place
    let from = common::piece_spans(&path).last().expect("a piece").start.min(whole_until);
    let steps = (from..=bytes.len()).step_by(97).chain([bytes.len()]);
    for (n, len) in steps.enumerate() {
        let torn = root.path().join(format!("torn-{n}.wwt"));
        std::fs::write(&torn, &bytes[..len]).expect("written");
        assert_eq!(states(&torn), before, "cut at byte {len} of {}", bytes.len());
        if n % 8 == 0 {
            let project = ProjectFile::open(&torn, always()).unwrap_or_else(|e| panic!("cut at byte {len}: {e}"));
            assert!(project.lost().is_empty(), "cut at byte {len}: {:?}", project.lost());
            project.undo().expect("undone");
            project.close().expect("closed");
            assert_eq!(at_data(&torn), None, "cut at byte {len}");
        }
        std::fs::remove_file(&torn).expect("removed");
    }
}

/// The bytes an open to read of the project at `path` takes, no run opened.
fn bytes_of_open(path: &Path) -> u64 {
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(path, options, Follow::OnRefresh).expect("a store");
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    files.bytes()
}

/// Options by which nothing is gained of what an opening passes over.
fn nothing_gained() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(0),
            times_min: 1_000_000,
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    }
}

/// A project of 150 short runs in a folder of its own, gathered by an older build (753292bbc85, core wire w4.25): its newest piece holds every
/// definition and doesn't say so.
fn gathered_by_an_older_build() -> (tempfile::TempDir, PathBuf) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/w4_25_gathered/p.wwt");
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    std::fs::copy(fixture, &path).expect("copied");
    (root, path)
}

/// A way to ask for a gather of the project at a path.
type Ask = fn(&Path, ProjectOptions) -> Gathered;

fn ask_closed(path: &Path, options: ProjectOptions) -> Gathered {
    ProjectFile::gather_at(path, options).expect("asked")
}

fn ask_open(path: &Path, options: ProjectOptions) -> Gathered {
    let project = ProjectFile::open(path, options).expect("opened");
    let done = project.gather().expect("asked");
    project.close().expect("closed");
    done
}

/// The project of an older build is gathered once more when asked for, closed or open: its newest piece says that it holds every
/// definition, an opening reads less, and nothing of the project is another. Asked again, nothing is written.
#[test]
fn a_gather_asked_for_says_what_an_older_build_did_not() {
    let asks: [Ask; 2] = [ask_closed, ask_open];
    for (options, ask) in [always(), nothing_gained()].iter().flat_map(|o| asks.map(|ask| (o, ask))) {
        let (_root, path) = gathered_by_an_older_build();
        assert!(said(&path).iter().all(|(says, _)| !says), "the older form");
        let runs: Vec<RunId> = ProjectFile::read_state(&path).expect("the state").runs.keys().copied().collect();
        assert_eq!(runs.len(), 150);
        let (before, tells) = (bytes_of_open(&unread(&path, "before.wwt")), told(&path, &runs));

        assert_eq!(ask(&path, options.clone()), Gathered::Done);
        assert!(said(&path).pop().expect("a piece").0, "the newest piece says so");
        let after = bytes_of_open(&unread(&path, "after.wwt"));
        assert!(after < before, "an opening reads {after} bytes, {before} before");
        assert_told(&told(&path, &runs), &tells, "gathered again");

        let bytes = std::fs::read(&path).expect("the file");
        for ask in asks {
            assert_eq!(ask(&path, options.clone()), Gathered::NothingToDo);
        }
        assert!(std::fs::read(&path).expect("the file") == bytes, "once only");
    }
}

/// The close of such a project gathers by what it gains alone, as before.
#[test]
fn a_close_says_nothing_an_older_build_did_not() {
    let (_root, path) = gathered_by_an_older_build();
    let project = ProjectFile::open(&path, nothing_gained()).expect("opened");
    edit(&project, 2);
    let closed = project.close_told().expect("closed");
    assert_eq!(closed.gathered.expect("asked").expect("not failed"), Gathered::NothingToDo);
    assert!(said(&path).iter().all(|(says, _)| !says));
}

#[test]
fn a_gather_that_gains_nothing_leaves_the_bytes_as_they_were() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    long_run(&project, 1, 1_000_000);
    let options = ProjectOptions::deterministic();
    assert_eq!(ProjectFile::gather_at(&path, options).expect("asked"), Gathered::NothingToDo, "a short file");
    assert_eq!(ProjectFile::gather_at(&path, worth_it()).expect("asked"), Gathered::BeingWritten);
    let open = W::begin_in(&project, &common::run_record(2), RunOptions::deterministic()).expect("begun");
    project.flush().expect("flushed");
    assert_eq!(ProjectFile::gather_at(&path, worth_it()).expect("asked"), Gathered::RunOpen);
    assert_eq!(project.gather().expect("asked"), Gathered::NothingToDo, "by options that never gather");
    open.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");

    assert_eq!(ProjectFile::gather_at(&path, worth_it()).expect("gathered"), Gathered::Done);
    let bytes = std::fs::read(&path).expect("the file");
    assert_eq!(ProjectFile::gather_at(&path, worth_it()).expect("asked"), Gathered::NothingToDo, "gathered already");
    ProjectFile::open(&path, always()).expect("opened").close().expect("closed");
    assert!(
        std::fs::read(&path).expect("the file") == bytes,
        "neither a gather asked for nor an open without a call writes"
    );
}

crate::common::on_both_layouts! {
/// Definitions that would fill the new piece's index are not gathered: the close is not refused for them.
fn a_close_with_too_many_definitions_to_gather_is_a_close() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = always();
    options.index.state_entries_max = exact_units::Count::new(128);
    let project = common::project_with(root.path(), options.clone());
    let runs: Vec<RunId> = (0..12)
        .map(|seed| {
            let w = run_with_stream(&project, seed, false);
            let run = w.id();
            w.close(CloseAs::Closed).expect("closed");
            run
        })
        .collect();
    assert_eq!(project.gather().expect("asked"), Gathered::NothingToDo);
    project.close().expect("closed");
    for run in runs {
        assert_stream_reads(root.path(), run);
    }
}
}

/// A run of before a gather is opened again, written and closed after it.
#[test]
fn a_run_reopened_after_a_gather_goes_on() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::start(root.path(), 5, RunOptions::deterministic());
    let written = common::push_events(&mut w, 40, 5);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let path = common::project_path(root.path());
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    common::assert_items(&common::read_run(root.path(), run), &written);

    let again = common::InProject::reopen(root.path(), run, RunOptions::deterministic()).expect("opened again");
    let reader = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    assert!(reader.snapshot().expect("a snapshot").runs.contains_key(&run), "the run is open to a reader");
    again.close(CloseAs::Closed).expect("closed");
    reader.refresh().expect("refreshed");
    assert!(reader.snapshot().expect("a snapshot").closed.contains(&run), "closed again");
    common::assert_items(&common::read_run(root.path(), run), &written);
}

/// Damage in an entry of before the gather is no longer met by an opening; a check of the file names it.
#[test]
fn a_check_names_damage_before_the_gather() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), always());
    let first = edit(&project, 1);
    edit(&project, 2);
    project.close().expect("closed");
    let mut bytes = std::fs::read(&path).expect("the file");
    let at = bytes.windows(DATA.len()).position(|w| w == DATA.as_bytes()).expect("the first edit's bytes");
    bytes[at] ^= 0xFF;
    let bad = root.path().join("bad.wwt");
    std::fs::write(&bad, bytes).expect("written");
    assert_eq!(at_data(&bad), Some(value(2)), "the state is carried after the damage");
    let checked = check(&bad, &StoreOptions::deterministic()).expect("checked");
    assert_ne!(checked.verdict(), Verdict::Whole, "{checked:?}");
    let project = ProjectFile::open(&bad, always()).expect("opened");
    assert_eq!(project.call_of(first), None, "the entry does not read");
    assert!(project.undo_next_of(eventfull_core::Actor { id: ActorId(0), session: 0 }).is_none());
    project.close().expect("closed");
}

crate::common::on_both_layouts! {
/// A project whose close would not gather is left as an older build reads it: no definition of a stream file's track goes
/// into it, and no newer wire.
fn a_gather_not_due_defines_no_stream_track() {
    let (from, to) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let copy = recovered_without_stream_tracks(from.path(), to.path());
    let bytes = std::fs::read(&copy).expect("the file");
    let far = ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(1 << 40),
            times_min: 2,
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    };
    let costly = ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(0),
            times_min: 1_000_000,
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    };
    for (options, why) in [(never(), "turned off"), (far, "too short"), (costly, "too dear")] {
        assert_eq!(ProjectFile::gather_at(&copy, options.clone()).expect("asked"), Gathered::NothingToDo, "{why}");
        assert!(std::fs::read(&copy).expect("the file") == bytes, "{why}: asked, it writes nothing");
        let project = ProjectFile::open(&copy, options).expect("opened");
        assert_eq!(project.gather().expect("asked"), Gathered::NothingToDo, "{why}, of an open project");
        project.close().expect("closed");
        assert!(
            std::fs::read(&copy).expect("the file") == bytes,
            "{why}: an open project is asked, it writes nothing"
        );
    }
}
}

crate::common::on_both_layouts! {
/// A run whose writer goes on is no closed one, though the host wrote the entry of its close itself.
fn a_run_with_a_writer_is_open_to_a_gather() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), always());
    let w = run_with_stream(&project, 1, false);
    let mut other = common::W::begin_in(&project, &common::run_record(2), RunOptions::deterministic()).expect("begun");
    let closed = eventfull_core::RunOnly { run: other.id() };
    w.close(CloseAs::Closed).expect("closed");
    project.call(CallOwned::Closed(closed)).expect("the host's own entry");
    assert!(project.state().runs.values().all(eventfull_core::RunState::is_closed));
    assert_eq!(project.gather().expect("asked"), Gathered::RunOpen);
    common::add_clocks(&mut other);
    drop(other);
    assert_eq!(project.gather().expect("asked"), Gathered::Done, "its writer is gone");
    project.close().expect("closed");
}
}

/// A gather that has no room on the disk fails no close: what was written before it is there, and the close tells of it.
#[cfg(unix)]
#[test]
fn a_gather_without_room_fails_no_close() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    long_run(&project, 1, 100_000);
    edit(&project, 1);
    project.close().expect("closed");
    let (mut failed, mut done) = (0, 0);
    // from no room at all to more than the gather takes
    for room in (0..24).map(|n| 400_u64 * n * n) {
        let copy = unread(&path, "full.wwt");
        let project = ProjectFile::open(&copy, always()).expect("opened");
        edit(&project, 2);
        project.flush().expect("flushed");
        let len = std::fs::metadata(&copy).expect("the file").len();
        let full = eventfull_testfork::FileSizeMax::set(len + room);
        let closed = project.close_told();
        drop(full);
        match closed.unwrap_or_else(|e| panic!("{room} bytes of room: {e}")).gathered {
            Some(Ok(Gathered::Done)) => done += 1,
            Some(Err(_)) => failed += 1,
            other => panic!("{room} bytes of room: {other:?}"),
        }
        assert_eq!(at_data(&copy), Some(value(2)), "{room} bytes of room");
        let again = ProjectFile::open(&copy, always()).expect("opened again");
        assert!(again.lost().is_empty(), "{room} bytes of room: {:?}", again.lost());
        again.undo().expect("undone");
        again.close().expect("closed");
        assert_eq!(at_data(&copy), Some(value(1)), "{room} bytes of room");
    }
    assert!(failed > 0 && done > 0, "{failed} without room, {done} with it");
}

/// What the program wrote itself and the disk has no room for fails the close, with a gather due or not.
#[cfg(unix)]
#[test]
fn a_close_without_room_for_what_was_written_fails() {
    for options in [always(), never()] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        let project = common::project_with(root.path(), options);
        long_run(&project, 1, 100_000);
        project.flush().expect("flushed");
        let full = eventfull_testfork::FileSizeMax::set(std::fs::metadata(&path).expect("the file").len());
        let edited = project.call(CallOwned::EditPaths(eventfull_core::EditPathsOwned { edits: vec![put(DATA, value(1))] }));
        assert!(edited.is_err(), "no room for the edit");
        let closed = project.close();
        drop(full);
        assert!(closed.is_err(), "the edit is not in the file");
    }
}

/// A reader that follows the file while a gather writes it shows the state and the runs of before at every step.
#[test]
fn a_reader_follows_a_gather() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let runs: Vec<RunId> = (0..3).map(|seed| crate::gather_logs::logged_run_closed(&project, seed)).collect();
    edit(&project, 1);
    project.close().expect("closed");
    let before = std::fs::read(&path).expect("the file");
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    let after = std::fs::read(&path).expect("the file");
    assert!(after.starts_with(&before), "a gather writes after what is there");

    let growing = root.path().join("growing.wwt");
    std::fs::write(&growing, &before).expect("written");
    let store = Store::open_read(&growing, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let shows = |store: &Store| {
        let track = crate::live::track_id();
        let each = |run: &RunId| {
            let r = store.read_run(*run).expect("the run opens");
            assert!(r.events.damage().is_empty(), "{:?}", r.events.damage());
            (
                r.events.items(track, None).expect("items").items,
                r.events.unsealed(track).map(|(first, open)| (first, open.starts)),
            )
        };
        (store.project().state(), runs.iter().map(each).collect::<Vec<_>>())
    };
    let want = shows(&store);
    for len in (before.len()..after.len()).step_by(211).chain([after.len()]) {
        std::fs::write(&growing, &after[..len]).expect("written");
        store.refresh().expect("refreshed");
        assert_eq!(shows(&store), want, "{len} of {} bytes", after.len());
        assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    }
}

/// Undo and redo over kinds and by a call on an entry reach past a gather as past nothing.
#[test]
fn undo_by_redo_by_and_revert_reach_past_a_gather() {
    let none = eventfull_core::UndoKinds::NONE;
    for options in [always, never] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        let project = common::project_with(root.path(), options());
        let actor = options().actor;
        let first = edit(&project, 1);
        project.close().expect("closed");
        let after = |step: &dyn Fn(&ProjectFile)| {
            let project = ProjectFile::open(&path, options()).expect("opened");
            step(&project);
            project.close().expect("closed");
            at_data(&path)
        };
        assert_eq!(after(&|p| _ = p.undo_by(actor, none).expect("undone")), None);
        assert_eq!(after(&|p| _ = p.redo_by(actor, none).expect("redone")), Some(value(1)));
        assert_eq!(after(&|p| _ = p.call(CallOwned::Undo(eventfull_core::Undo { of: first })).expect("reverted")), None);
    }
}

/// A view may ask at each frame what an undo would take back: in a project open to read that reads nothing.
#[test]
fn a_question_of_undo_in_a_project_open_to_read_reads_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), always());
    edit(&project, 1);
    project.close().expect("closed");
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&unread(&path, "copy.wwt"), options, Follow::OnRefresh).expect("a store");
    let reads = || files.reads.lock().expect("no test thread panicked").len();
    let opened = reads();
    let next = store.project().undo_next();
    assert_eq!((reads(), next), (opened, None));
}

/// Projects that rest on another or reference one are gathered too, by a close and on their own, nothing of the other written.
#[test]
fn a_project_over_others_is_gathered() {
    use crate::overlay::{base_read, files, starts_and_runs, write};
    let dir = tempfile::tempdir().expect("scratch");
    let options = |project: ProjectOptions| StoreOptions { project, ..StoreOptions::deterministic() };
    let base = common::project_path(dir.path());
    let store = Store::open(&base, options(never())).expect("the base");
    let old = write(&store, 1, &(0..20).collect::<Vec<_>>());
    let track = crate::live::track_id();
    store.put(old, &[track], None, Aborted::Refuse).expect("put");
    store.close().expect("closed");
    let before = files(dir.path());

    let over = dir.path().join("over.wwt");
    let store = Store::open_on(&over, options(never()), base_read(dir.path())).expect("an overlay");
    let new = write(&store, 2, &(5..10).collect::<Vec<_>>());
    store.put(new, &[track], None, Aborted::Refuse).expect("put");
    let want = starts_and_runs(&store.timeline().expect("a timeline"));
    store.close().expect("closed");

    let shown = |path: &Path| {
        let store = Store::open(path, options(never())).expect("opened");
        let shown = starts_and_runs(&store.timeline().expect("a timeline"));
        store.close().expect("closed");
        shown
    };
    assert_eq!(ProjectFile::gather_at(&over, always()).expect("gathered"), Gathered::Done);
    assert_eq!(shown(&unread(&over, "over-gathered.wwt")), want);
    let checked = check(&over, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
    let store = Store::open_on(&over, options(always()), base_read(dir.path())).expect("opened");
    write(&store, 3, &[30]);
    let closed = store.close_told().expect("closed");
    assert!(matches!(closed.gathered, Some(Ok(Gathered::Done))), "{closed:?}");
    assert_eq!(shown(&over), want);
    assert_eq!(files(dir.path()).get(&base), before.get(&base), "nothing of the base is written");

    let lib = tempfile::tempdir().expect("scratch");
    let (x, run) = crate::references::project_with(&lib.path().join("x.wwt"), 1, &(0..20).collect::<Vec<_>>());
    let path = lib.path().join("p.wwt");
    let own = crate::references::own_id();
    let p = Store::open(
        &path,
        StoreOptions {
            project: ProjectOptions { gather: never().gather, ..own.project.clone() },
            ..own
        },
    )
    .expect("created");
    p.refer(x, "x.wwt", false).expect("a reference");
    p.put_from(x, run, &[track], None, Aborted::Refuse).expect("put");
    let want = starts_and_runs(&p.timeline().expect("a timeline"));
    p.close().expect("closed");
    assert_eq!(ProjectFile::gather_at(&path, always()).expect("gathered"), Gathered::Done);
    assert_eq!(shown(&path), want);
}

/// A base with a series run of three times `values` samples and an overlay with a run of `values` over it, from the same
/// tick on: their runs, and the overlay's path.
fn series_over_series(root: &Path, values: i32) -> (RunId, RunId, PathBuf) {
    let options = || StoreOptions { project: never(), ..StoreOptions::deterministic() };
    let shown = |store: Store, seed: u64, values: i32| {
        let run = long_run(store.project(), seed, values);
        // another run of the series, shown nowhere: the index states no stretches of either, their chunks' heads do
        long_run(store.project(), 10 + seed, 1000);
        store.close().expect("closed");
        run
    };
    let show = |path: &Path, run: RunId| {
        let store = Store::open(path, options()).expect("a store");
        store.put(run, &[id(&voltage())], None, Aborted::Refuse).expect("put");
        store.close().expect("closed");
    };
    let (base, over) = (common::project_path(root), root.join("over.wwt"));
    let below = shown(Store::open(&base, options()).expect("the base"), 1, 3 * values);
    show(&base, below);
    let on = crate::overlay::base_read(root);
    let above = shown(Store::open_on(&over, options(), on).expect("an overlay"), 2, values);
    show(&over, above);
    (below, above, over)
}

/// The chunks of the series of run `run` in the project at `path`, each with where its block starts in the file.
fn series_chunks(path: &Path, run: RunId) -> Vec<(eventfull_store::ChunkRef, usize)> {
    let r = eventfull_store::RunReader::open(path, run, eventfull_store::ReadMode::Prefix).expect("the run opens");
    let spans = common::piece_spans(path);
    let at = |c: &eventfull_store::ChunkRef| spans[c.piece].start + usize::try_from(c.offset).expect("small");
    r.events.chunks(id(&voltage())).expect("chunks").iter().map(|c| (*c, at(c))).collect()
}

/// The runs that own the ticks of `chunk` in the project at `path`, in order, of which byte `at` is changed.
fn owners_with_damage(path: &Path, chunk: &eventfull_store::ChunkRef, at: usize) -> Vec<Option<RunId>> {
    let mut bytes = std::fs::read(path).expect("the file");
    bytes[at] ^= 0x10;
    let bad = path.with_file_name("bad.wwt");
    std::fs::write(&bad, bytes).expect("written");
    let store = Store::open_read(&bad, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let track = store.timeline().expect("a timeline").track(id(&voltage())).expect("the track");
    let ticks = TickSpan::new(Tick(chunk.first_tick), Tick(chunk.last_tick)).expect("ordered");
    track.coverage(ticks).iter().map(|c| c.owner.map(|o| o.run)).collect()
}

/// A chunk of a series whose head does not read still counts in its layer's reach: its ticks show nothing, never the layer
/// below, whose samples would pass for the layer's own. So it is in a run closed, and in one still written.
#[test]
fn a_series_chunk_that_does_not_read_hides_the_layer_below() {
    const VALUES: i32 = 600_000;
    // in the head of a chunk, after its block's
    const HEAD: usize = 70;
    let root = tempfile::tempdir().expect("scratch");
    let (below, above, path) = series_over_series(root.path(), VALUES);
    let chunks = series_chunks(&path, above);
    assert_eq!(chunks.len(), 3, "{chunks:?}");
    for (n, (chunk, at)) in chunks.iter().enumerate() {
        assert_eq!(owners_with_damage(&path, chunk, at + HEAD), [Some(above)], "chunk {n}, not {below:?}");
        let bad = path.with_file_name("bad.wwt");
        let r = eventfull_store::RunReader::open(&bad, above, eventfull_store::ReadMode::Prefix).expect("the run opens");
        let (_, damage) = r.events.series_timeline(id(&voltage())).expect("reads");
        // the timeline is the one the run's close stated: the head of each chunk is read with its samples
        assert_eq!(damage, [], "chunk {n}");
        let read = r.events.samples::<i32>(id(&voltage()), None).expect("samples");
        assert_eq!(
            read.stopped.map(|d| d.ordinals.map(|o| o.first)),
            Some(Some(chunk.first_item)),
            "chunk {n} is named"
        );
    }

    let store = Store::open(&path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("opened");
    let w = store.reopen(above, RunOptions::deterministic()).expect("reopened");
    let mut s = w.series(w.track_number(id(&voltage())).expect("its track")).expect("its writer");
    s.continue_grid().expect("goes on");
    let noise = (0..VALUES).map(|v| v.wrapping_mul(0x9E37_79B1_u32.cast_signed()));
    s.push_samples(&noise.collect::<Vec<_>>()).expect("samples");
    s.seal().expect("sealed");
    store.project().flush().expect("flushed");
    for (n, (chunk, at)) in chunks.iter().enumerate() {
        assert_eq!(owners_with_damage(&path, chunk, at + HEAD), [Some(above)], "chunk {n} of a run still written");
        // a run read on since the track was asked for
        let bad = path.with_file_name("bad.wwt");
        let store = Store::open_read(&bad, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
        let track = store.timeline().expect("a timeline").track(id(&voltage())).expect("the track");
        let r = eventfull_store::RunReader::open(&bad, above, eventfull_store::ReadMode::Prefix).expect("the run opens");
        let merge = track.series_merge_with(&[(above, &r.events)]).expect("merged");
        let owned = merge.stretches.iter().map(|s| s.owned).reduce(TickSpan::hull).expect("stretches");
        assert!(
            owned.start().0 <= chunk.first_tick && chunk.last_tick < owned.end().0,
            "chunk {n} of a run read on: {owned:?}"
        );
    }
}
