//! What an open to read reads of a project's files, counted at the files: bounded by their bytes, not by the closed runs
//! in them (CORE-225).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_core::{CallOwned, Ends, EventsDef, PutOwned, RunId};
use eventfull_store::{
    ChainReader, CloseAs, Follow, LiveClock, LiveLog, ProjectFile, ProjectLayout, ProjectOptions, ReadMode, ReadTimes, RunOptions,
    RunReader, Store, StoreOptions, TrackOwner, count_read_times, default_codec,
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
        withheld: false,
    };
    project.call(CallOwned::Put(put)).expect("a put");
    run
}

/// What `work` read of piece files, reads and bytes. nextest gives each test a process, so they are the test's.
pub(crate) fn read_by<T>(work: impl FnOnce() -> T) -> (T, ReadTimes) {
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

/// Events tracks of each run of [recorded].
const EVENT_TRACKS: u32 = 6;
/// Items of each of them, in chunks of [CHUNK_ITEMS].
const ITEMS: usize = 600;
const CHUNK_ITEMS: u32 = 200;

/// The events track `n` of a run of [recorded].
fn events_def(n: u32) -> ww_tape::TrackDefOwned {
    common::track(20 + n, 1 + n % 2, &format!("bus.{n}"), "a", EventsDef { ends: Ends::Spans, flags: true })
}

/// The payload of item `i` of track `n` of run `seed`, which no codec makes much smaller.
fn payload(seed: u64, n: u32, i: usize) -> Vec<u8> {
    let mut x = seed << 32 | u64::from(n) << 24 | i as u64;
    let mut word = || {
        x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z ^ (z >> 27)
    };
    (0..4).flat_map(|_| word().to_le_bytes()).collect()
}

/// A closed run as a recorder leaves it: [EVENT_TRACKS] events tracks written side by side with their open items logged, a
/// state track and a series, on two clocks with a map, put on the timeline.
fn recorded(project: &ProjectFile, seed: u64) -> RunId {
    let now = Arc::new(AtomicU64::new(0));
    let log = LiveLog {
        latency: Duration::from_millis(1),
        clock: LiveClock::Manual(Arc::clone(&now)),
    };
    let options = RunOptions {
        live_log: Some(log),
        chunk_items: CHUNK_ITEMS,
        ..RunOptions::deterministic()
    };
    let mut w = W::begin_in(project, &common::run_record(seed), options).expect("begun");
    w.chain = eventfull_store::SeriesChain::Shared;
    common::add_clocks(&mut w);
    let state = common::state_track();
    w.add_events_track(&state).expect("a track");
    let mut tracks = vec![id(&state)];
    for n in 0..EVENT_TRACKS {
        let def = events_def(n);
        w.add_events_track(&def).expect("a track");
        tracks.push(id(&def));
    }
    let def = voltage();
    w.add_series_track(&def, Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("a track");
    tracks.push(id(&def));
    for i in 0..ITEMS {
        let at = Tick(i64::try_from(i).expect("few") * 1000);
        for n in 0..EVENT_TRACKS {
            w.push(20 + n, at, Tick(at.0 + 10), 0, &payload(seed, n, i)).expect("an item");
        }
        if i % 60 == 0 {
            w.push(2, at, at, 0, &payload(seed, 9, i)).expect("a state");
            w.push_samples(10, &(0..500).map(|s| s * 7919 % 10_007).collect::<Vec<i32>>()).expect("samples");
            now.fetch_add(2_000_000, Ordering::Release);
            w.tick().expect("the log written");
        }
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project
        .call(CallOwned::Put(PutOwned {
            run,
            tracks,
            range: None,
            over: Vec::new(),
            from: None,
            withheld: false,
        }))
        .expect("a put");
    run
}

/// The items of every events track of the runs `runs`, asked as an overview asks: each run opened, each track searched.
fn count_items(store: &Store, runs: &[RunId]) -> u64 {
    let mut items = 0;
    for run in runs {
        let r = store.read_run(*run).expect("a run");
        for n in 0..EVENT_TRACKS {
            let reads = r.events.event_reads(id(&events_def(n))).expect("reads");
            items += reads.lower_bound(i64::MAX).expect("a search") - reads.lower_bound(0).expect("a search");
        }
    }
    items
}

/// A project of many closed runs, as a recorder leaves them: what each run's reader needs of the index is read once for
/// all of them, a run's own log blocks once with the index, and an open to write reads each place once, ww_tape's part of
/// it included.
#[test]
fn opening_a_project_of_many_runs_reads_each_place_once() {
    const RUNS: u64 = 60;
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project(root.path());
    let runs: Vec<RunId> = (0..RUNS).map(|seed| recorded(&project, seed)).collect();
    project.close().expect("closed");
    // another file: this process keeps the index of the one it wrote
    let copy = |name: &str| {
        let to = root.path().join(name);
        std::fs::copy(&path, &to).expect("copied");
        to
    };
    let most = bytes_in(&path) / BYTES_PER_READ + READS_MORE;
    let store = Store::open_read(&copy("read.wwt"), StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let (items, read) = read_by(|| count_items(&store, &runs));
    assert_eq!(items, RUNS * u64::from(EVENT_TRACKS) * ITEMS as u64);
    // a search reads the top of its track's tree; the index's pages are bounded by the file's bytes
    let searched = RUNS * u64::from(EVENT_TRACKS);
    assert!(read.reads <= searched + most, "{} reads for {searched} tracks, at most {most} more", read.reads);
    assert!(read.jumps <= most, "{} jumps, at most {most}", read.jumps);
    let ((), read) = read_by(|| runs.iter().for_each(|run| drop(store.read_run(*run).expect("a run"))));
    assert_eq!(read.reads, 0, "a run opens from the index");

    let to_write = copy("write.wwt");
    let (store, read) = read_by(|| Store::open(&to_write, StoreOptions::deterministic()).expect("a store"));
    assert!(read.reads <= most, "{} reads to open to write, at most {most}", read.reads);
    assert!(read.jumps <= most, "{} jumps to open to write, at most {most}", read.jumps);
    let most = 2 * bytes_in(&path);
    assert!(read.read_bytes <= most, "{} bytes read to open to write, at most {most}", read.read_bytes);
    assert_eq!(count_items(&store, &runs), items, "the store that writes reads the same");
}

/// A project whose writer died, its end torn, opens to write from the bytes that stay, and goes on.
#[test]
fn a_torn_project_opened_to_write_goes_on_from_what_stays() {
    const OF_RUN: u64 = EVENT_TRACKS as u64 * ITEMS as u64;
    for (layout, cut) in [ProjectLayout::File, ProjectLayout::Pieces]
        .into_iter()
        .flat_map(|l| [1, 100, 5_000, 70_000].map(|c| (l, c)))
    {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p");
        let options = || ProjectOptions { layout, ..ProjectOptions::deterministic() };
        let project = ProjectFile::create(&path, options()).expect("created");
        let runs: Vec<RunId> = (0..5).map(|seed| recorded(&project, seed)).collect();
        project.close().expect("closed");
        let newest = if path.is_dir() {
            std::fs::read_dir(&path)
                .expect("a folder")
                .map(|e| e.expect("an entry").path())
                .max()
                .expect("a piece")
        } else {
            path.clone()
        };
        let file = std::fs::OpenOptions::new().write(true).open(&newest).expect("the newest piece");
        file.set_len(file.metadata().expect("its length").len() - cut).expect("cut");
        drop(file);

        let store = Store::open(&path, StoreOptions::deterministic()).expect("a store");
        assert_eq!(count_items(&store, runs.get(..4).expect("five runs")), 4 * OF_RUN, "{layout:?} cut {cut}");
        drop(store);
        let project = ProjectFile::open(&path, options()).expect("opened again");
        let more = recorded(&project, 9);
        project.close().expect("closed");
        let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
        assert!(store.follow_damage().is_empty(), "{layout:?} cut {cut}: {:?}", store.follow_damage());
        assert_eq!(count_items(&store, &[more]), OF_RUN, "{layout:?} cut {cut}");
    }
}

/// The bundle of the core's own types is a block longer than the windows an open reads by. An open of a file that holds
/// little else takes it once by windows and once with the blocks around it, not once more for each pass over the
/// definitions.
#[test]
fn an_open_reads_the_bundle_of_the_core_types_once() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project(root.path());
    add_run(&project, 1);
    project.flush().expect("flush");
    let len = std::fs::metadata(&path).expect("the file").len();
    let bundle = eventfull_core::SNAPSHOT_BUNDLE.len() as u64;
    assert!(len < 2 * bundle, "{len} bytes are little but the bundle of {bundle}");
    let (_store, read) = read_by(|| Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store"));
    assert!(read.read_bytes <= 3 * len, "{} bytes read of {len}, in {} reads", read.read_bytes, read.reads);
}
