//! What an opening needs, gathered in a project file's newest piece (CORE-248): how few places of the file an opening then
//! reads, and that nothing of the project is lost by it, whatever is asked after and wherever a gather is killed.

use std::collections::BTreeSet;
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
use ww_tape::{ByteSource, Element, ElementDesc};
use ww_tape_fs::FsError;
use ww_tape_fs::follow::{FollowError, FollowFrom, FollowOptions};

use crate::common::{self, W};
use crate::common_paths::{put, value};
use crate::open_reads::add_run;
use crate::series::{id, voltage};

/// Bytes of the blocks a window on another PC keeps of a file.
const BLOCK_BYTES: u64 = 256 << 10;
const DATA: &str = "data/gain";

/// Options whose close gathers whatever it gains.
fn always() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions { bytes_min: Bytes::new(0), times_min: 0 },
        ..ProjectOptions::deterministic()
    }
}

/// Options whose close never gathers.
fn never() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions { bytes_min: Bytes::new(u64::MAX), times_min: 0 },
        ..ProjectOptions::deterministic()
    }
}

/// Options that gather a file of any length when it gains twice what it writes.
fn worth_it() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions { bytes_min: Bytes::new(0), times_min: 2 },
        ..ProjectOptions::deterministic()
    }
}

/// The file system, each read of a file noted.
#[derive(Debug, Default)]
struct Counted {
    files: FileSystem,
    reads: Arc<Mutex<Vec<(u64, u64)>>>,
    opened: Mutex<BTreeSet<PathBuf>>,
}

#[derive(Debug)]
struct CountedFile {
    file: Box<dyn StoreFile>,
    reads: Arc<Mutex<Vec<(u64, u64)>>>,
}

impl Counted {
    /// The blocks the reads so far touched.
    fn blocks(&self) -> BTreeSet<u64> {
        let reads = self.reads.lock().expect("no test thread panicked");
        let blocks = |(at, len): &(u64, u64)| *at / BLOCK_BYTES..=(at + len.saturating_sub(1)) / BLOCK_BYTES;
        reads.iter().flat_map(blocks).collect()
    }
}

impl ByteSource for CountedFile {
    type Error = FsError;

    fn size(&self) -> Result<u64, FsError> {
        self.file.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), FsError> {
        self.reads.lock().expect("no test thread panicked").push((offset, buf.len() as u64));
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
        let (file, reads) = (self.files.open(path)?, Arc::clone(&self.reads));
        Ok(Box::new(CountedFile { file, reads }))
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
fn unread(path: &Path, name: &str) -> PathBuf {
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
fn long_run(project: &ProjectFile, seed: u64, values: i32) -> RunId {
    long_run_from(project, seed, values, Tick(0))
}

/// [long_run], its first sample at `from`.
fn long_run_from(project: &ProjectFile, seed: u64, values: i32, from: Tick) -> RunId {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
    w.chain = eventfull_store::SeriesChain::Shared;
    common::add_clocks(&mut w);
    w.add_series_track(&voltage(), from, default_codec(ElementDesc::of(Element::I32))).expect("a track");
    // values no codec makes small
    let noise = (0..values).map(|v| v.wrapping_mul(0x9E37_79B1_u32.cast_signed()) ^ i32::try_from(seed).expect("a small seed"));
    w.push_samples(10, &noise.collect::<Vec<_>>()).expect("samples");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    run
}

/// A run with a series in a stream file of its own, on a clock that nothing else of the run counts, still written.
fn run_with_stream(project: &ProjectFile, seed: u64) -> W<eventfull_store::RunWriter> {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
    w.chain = eventfull_store::SeriesChain::Own;
    common::add_clocks(&mut w);
    w.add_series_track(&voltage(), Tick(0), default_codec(ElementDesc::of(Element::I32)))
        .expect("a track");
    w.push_samples(10, &(0..5000).collect::<Vec<i32>>()).expect("samples");
    w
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

/// A run's clocks are known from the project file alone: its close defines the tracks of its stream files there too.
#[test]
fn an_opening_opens_no_stream_file() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let runs: Vec<RunId> = (0..3)
        .map(|seed| {
            let w = run_with_stream(&project, seed);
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

/// Which layer shows where is known from the runs' indexes: asking for a series track reads no chunk of its runs. Its merge
/// reads the head of each run's first chunk.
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
    assert!(files.blocks().len() > opened.len(), "the runs' chunks lie in blocks of their own");
}

/// To a reader of the run the project file still holds no stream track: an older build takes such a run up again as
/// it is.
#[test]
fn a_run_does_not_own_its_stream_tracks_in_the_project_file() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), always());
    let w = run_with_stream(&project, 0);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let r = common::run_reader(root.path(), run);
    assert!(r.events.described().track_by_id(id(&voltage())).is_none());
    assert_eq!(r.streams.len(), 1);
}

/// A run's stream tracks go with it: a compact leaves none of their definitions.
#[test]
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
        .add_series_track(&voltage(), Tick(0), Some(codec), eventfull_store::SeriesChain::Own)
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

/// A closed run whose stream tracks the project file does not define, as an older build and a recovery leave it, gains
/// from the next gather.
#[test]
fn a_gather_defines_the_stream_tracks_of_older_runs() {
    let (from, to) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let project = common::project_with(from.path(), never());
    let mut w = run_with_stream(&project, 1);
    w.seal_all().expect("sealed");
    let run = w.id();
    // the files as a kill leaves them
    let (path, files) = (common::project_path(from.path()), common::stream_path(from.path(), run, id(&voltage())));
    let (copy, copied) = (common::project_path(to.path()), common::stream_path(to.path(), run, id(&voltage())));
    std::fs::create_dir_all(copied.parent().expect("a folder")).expect("made");
    std::fs::copy(&path, &copy).expect("copied");
    std::fs::copy(&files, &copied).expect("copied");
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");

    let store = Store::open(&copy, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("recovered");
    store.close().expect("closed");
    assert_eq!(others_opened(&copy), [copied.clone()], "only its stream file says what clock it counts");
    let state = states(&copy).1;

    assert_eq!(ProjectFile::gather_at(&copy, worth_it()).expect("gathered"), Gathered::Done);
    assert_eq!(others_opened(&copy), Vec::<PathBuf>::new());
    let after = states(&copy).1;
    assert_eq!((after.runs.len(), &after.items), (state.runs.len(), &state.items));
    let bytes = std::fs::read(&copy).expect("the file");
    assert_eq!(ProjectFile::gather_at(&copy, worth_it()).expect("asked again"), Gathered::NothingToDo);
    assert!(std::fs::read(&copy).expect("the file") == bytes, "asked again it writes nothing");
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

/// Definitions that would fill the new piece's index are not gathered: the close is not refused for them.
#[test]
fn a_close_with_too_many_definitions_to_gather_is_a_close() {
    let root = tempfile::tempdir().expect("scratch");
    let mut options = always();
    options.index.state_entries_max = exact_units::Count::new(128);
    let project = common::project_with(root.path(), options.clone());
    let runs: Vec<RunId> = (0..12)
        .map(|seed| {
            let w = run_with_stream(&project, seed);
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
