//! What an open to read reads of a project's files, counted at the files: bounded by their bytes, not by the closed runs
//! in them (CORE-225).

use std::path::Path;

use eventfull_core::{CallOwned, PutOwned, RunId};
use eventfull_store::{
    ChainReader, CloseAs, Follow, LiveClock, ProjectFile, ProjectLayout, ProjectOptions, ReadMode, ReadTimes, RunOptions, RunReader, Store,
    StoreOptions, TrackOwner, count_read_times, default_codec,
};
use eventfull_time::Tick;
use ww_tape::{Element, ElementDesc};

use crate::common::{self, W};
use crate::series::{id, voltage};

/// The reads an open may take: one per this many bytes of the file, and [READS_MORE].
const BYTES_PER_READ: u64 = 64 << 10;
/// Reads whatever the file's length: its ends, its index, what is read again past a hold.
const READS_MORE: u64 = 16;
/// Bytes between a project file's checkpoints: the walk past the newest is no longer than this and a block.
const CHECKPOINT_BYTES: u64 = 4 << 20;

/// One closed run in `project`: ten samples of one series track, and a put of it on the timeline.
pub(crate) fn add_run(project: &ProjectFile, seed: u64) -> RunId {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
    w.chain = eventfull_store::SeriesChain::Shared;
    common::add_clocks(&mut w);
    let def = voltage();
    w.add_series_track(&def, Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("a track");
    w.push_samples(10, &(0..10).collect::<Vec<i32>>()).expect("samples");
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    let put = PutOwned {
        run,
        tracks: vec![id(&def)],
        range: None,
        over: Vec::new(),
        from: None,
    };
    project.call(CallOwned::Put(put)).expect("a put");
    run
}

/// What `work` read of piece files, reads and bytes. nextest gives each test a process, so they are the test's.
fn read_by<T>(work: impl FnOnce() -> T) -> (T, ReadTimes) {
    let counting = count_read_times(LiveClock::System).expect("no other clock counts");
    let before = ReadTimes::now();
    let made = work();
    let read = ReadTimes::now().since(&before);
    drop(counting);
    (made, read)
}

/// The project at `path` opens to read, its `runs` runs shown, with reads and bytes its file's length bounds.
fn opens_with_few_reads(path: &Path, runs: usize, closed: bool) {
    let len = std::fs::metadata(path).expect("the file").len();
    let (store, read) = read_by(|| Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store"));
    assert_eq!(store.snapshot().expect("snapshot").closed.len(), runs);
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    let most = len / BYTES_PER_READ + READS_MORE;
    assert!(
        read.reads <= most,
        "{runs} runs, closed {closed}: {} reads of {len} bytes, at most {most}",
        read.reads
    );
    let most = 2 * len + (1 << 20);
    assert!(read.read_bytes <= most, "{runs} runs, closed {closed}: {} bytes read of {len}", read.read_bytes);
    // the walk reads the file on its own: how far it goes bounds it
    let walked = len - store.follow_start().unwrap_or(0);
    let most = if closed { 0 } else { CHECKPOINT_BYTES + BYTES_PER_READ };
    assert!(walked <= most, "{runs} runs, closed {closed}: the walk reads {walked} bytes of {len}");
}

#[test]
fn the_reads_of_an_open_do_not_grow_with_the_closed_runs() {
    for runs in [100, 800] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        let project = common::project(root.path());
        for seed in 0..runs {
            add_run(&project, seed);
        }
        project.flush().expect("flush");
        opens_with_few_reads(&path, runs as usize, false);
        project.close().expect("closed");
        opens_with_few_reads(&path, runs as usize, true);
    }
}

/// An open to write reads as few places: the state it goes on from is read like the entries, in file order.
#[test]
fn the_reads_of_an_open_to_write_do_not_grow_with_the_closed_runs() {
    for layout in [ProjectLayout::File, ProjectLayout::Pieces] {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p");
        let options = || ProjectOptions { layout, ..ProjectOptions::deterministic() };
        let project = ProjectFile::create(&path, options()).expect("created");
        for seed in 0..400 {
            add_run(&project, seed);
        }
        project.close().expect("closed");
        let len = bytes_in(&path);
        let (project, read) = read_by(|| ProjectFile::open(&path, options()).expect("opened"));
        let most = len / BYTES_PER_READ + READS_MORE;
        assert!(read.reads <= most, "{layout:?}: {} reads of {len} bytes, at most {most}", read.reads);
        let (pieces, read) = read_by(|| project.pieces().expect("the pieces"));
        assert_eq!(pieces.len(), 1);
        assert!(read.reads <= most, "{layout:?}: {} reads for the list of pieces, at most {most}", read.reads);
    }
}

/// The index of each piece of a folder project is read once for the readers of all its runs, of more pieces than any
/// one project needs open.
#[test]
fn a_second_run_of_a_folder_project_opens_without_a_read() {
    const PIECES: u64 = 10;
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p");
    let options = ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() };
    let project = ProjectFile::create(&path, options).expect("created");
    let mut runs = Vec::new();
    for piece in 0..PIECES {
        runs.extend((0..20).map(|n| add_run(&project, piece * 20 + n)));
        project.cut().expect("cut");
    }
    project.close().expect("closed");
    let reader = |run: RunId| RunReader::open(&path, run, ReadMode::Prefix).expect("a reader");
    let (first, last) = (*runs.first().expect("a run"), *runs.last().expect("a run"));
    let (_, read) = read_by(|| reader(first));
    let most = bytes_in(&path) / BYTES_PER_READ + (PIECES + 1) * READS_MORE;
    assert!(read.reads <= most, "{} reads for the first run, at most {most}", read.reads);
    let (sources, owner) = (reader(first).events.sources().clone(), TrackOwner::Of(last.to_tape()));
    let (_, read) = read_by(|| ChainReader::open_as(sources, ReadMode::Prefix, owner).expect("a chain"));
    assert_eq!(read.reads, 0, "a chain opened for one run takes them too");
    let (r, read) = read_by(|| reader(last));
    assert_eq!(read.reads, 0, "the last run's reader takes the indexes read");
    assert_eq!(
        r.events
            .samples::<i32>(id(&voltage()), None)
            .expect("samples")
            .runs
            .iter()
            .map(|s| s.values.len())
            .sum::<usize>(),
        10
    );
}

/// The bytes of the project at `path`: its file's, or its piece files'.
fn bytes_in(path: &Path) -> u64 {
    let len = |p: &Path| std::fs::metadata(p).expect("a file").len();
    if !path.is_dir() {
        return len(path);
    }
    std::fs::read_dir(path).expect("a folder").map(|e| len(&e.expect("an entry").path())).sum()
}
