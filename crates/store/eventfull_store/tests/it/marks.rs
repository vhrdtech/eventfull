//! The store's marks of its own work: what a cold and a warm read leave, and that a store with its marks off leaves none.

use std::path::Path;
use std::time::Duration;

use eventfull_core::{EventsDef, RunId, TrackId};
use eventfull_store::{
    Aborted, ChunkCache, CloseAs, EventsOptions, Follow, GatherOptions, Marks, ProjectFile, ProjectOptions, ReadMode, RunOptions, Store,
    StoreOptions,
};
use eventfull_time::Tick;
use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_marks::{Drain, Filter, Level, set_filter};

use crate::common;

fn name_of(m: &Kept) -> &'static str {
    logweaver_marks::callsite(m.callsite).map_or("", |c| c.name())
}

/// The value of field `field` of `m`.
fn number(m: &Kept, field: &str) -> u64 {
    let fields = logweaver_marks::callsite(m.callsite).expect("a callsite drained").fields();
    let at = fields.iter().position(|f| f.name == field).expect("the mark has the field");
    let value = m.args.iter().find(|(i, _)| usize::from(*i) == at).map(|(_, v)| v);
    match value {
        Some(Owned::U64(n)) => *n,
        other => panic!("{field} of {} is {other:?}", name_of(m)),
    }
}

/// What `work` left: the marks of every thread since the last drain.
fn left_by<T>(drain: &mut Drain, work: impl FnOnce() -> T) -> (T, Collect) {
    drain.drain(&mut Collect::default());
    let made = work();
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    (made, sink)
}

fn named<'s>(sink: &'s Collect, name: &str) -> Vec<&'s Kept> {
    sink.marks.iter().filter(|m| name_of(m) == name).collect()
}

/// The sum of field `field` over `marks`.
fn sum(marks: &[&Kept], field: &str) -> u64 {
    marks.iter().map(|m| number(m, field)).sum()
}

fn open(path: &Path) -> Store {
    Store::open_read(path, options(Marks::On), Follow::OnRefresh).expect("open to read")
}

fn options(marks: Marks) -> StoreOptions {
    StoreOptions::new(ProjectOptions {
        marks,
        gather: GatherOptions { bytes_min: exact_units::Bytes::new(1), ..Default::default() },
        ..ProjectOptions::deterministic()
    })
}

fn rx() -> TrackId {
    eventfull_store::describe::track_def_id(&common::workloads(1, 7)[0].0)
}

/// A run of `n` items a track in the project `path`, closed and put.
fn write(path: &Path, options: StoreOptions, n: usize) -> RunId {
    let store = Store::open(path, options).expect("open to write");
    let mut w = store.begin_run(&common::run_record(7), RunOptions::live()).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let (def, items) = common::workloads(n, 7).swap_remove(0);
    let mut track = w.add_events_track(&def).expect("track");
    for it in &items {
        track.push(Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
    }
    drop(track);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close the run");
    store.put(run, &[rx()], None, Aborted::Refuse).expect("put");
    store.close().expect("close the project");
    run
}

/// A run of one track in a stream file of its own, closed and put.
fn write_stream(store: &Store) -> (RunId, TrackId) {
    let mut w = store.begin_run(&common::run_record(9), RunOptions::live()).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = common::track(1, 1, "own", "a", EventsDef::INSTANTS);
    let own = EventsOptions { window: None, chain: crate::common::own_events() };
    let mut track = w.add_events_track_with(&def, own).expect("track");
    (0..100).for_each(|i| track.push(Tick(i), Tick(i), 0, b"in a file of its own").expect("push"));
    drop(track);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close the run");
    let id = eventfull_store::describe::track_def_id(&def);
    store.put(run, &[id], None, Aborted::Refuse).expect("put");
    (run, id)
}

fn read(store: &Store, run: RunId) -> usize {
    store
        .read_run(run)
        .expect("the run")
        .chain_of(rx())
        .items(rx(), None)
        .expect("its items")
        .items
        .len()
}

crate::common::on_both_layouts! {
fn writing_and_opening_leave_their_marks() {
    set_filter(Filter::up_to(Level::Trace));
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut drain = Drain::new();
    let (run, wrote) = left_by(&mut drain, || write(&path, options(Marks::On), 5_000));
    let seals = named(&wrote, "store.seal");
    assert_eq!(sum(&seals, "items"), 5_000, "each item is in one seal");
    assert!(seals.iter().all(|m| number(m, "bytes") > 0), "a seal says its bytes");
    for name in ["store.seal.wait", "store.log.write"] {
        assert_ne!(named(&wrote, name).len(), 0, "a live run leaves {name}");
    }
    let (store, opened) = left_by(&mut drain, || open(&path));
    assert_eq!(named(&opened, "store.project.open").len(), 1, "one opening of the project");
    let (_, opened) = left_by(&mut drain, || store.read_run(run).expect("the run"));
    let runs = named(&opened, "store.run.open");
    assert_eq!(runs.len(), 1, "one opening of the run");
    assert_eq!(sum(&runs, "streams"), 0, "it has no stream file");
    let (in_stream, _) = {
        let store = Store::open(&path, options(Marks::On)).expect("open to write");
        write_stream(&store)
    };
    store.refresh().expect("refresh");
    let (_, opened) = left_by(&mut drain, || store.read_run(in_stream).expect("the run"));
    assert_eq!(sum(&named(&opened, "store.run.open"), "streams"), 1, "its one stream file is opened");
}
}

#[test]
fn a_cold_read_is_a_miss_a_read_and_a_parse_and_a_warm_one_a_hit() {
    set_filter(Filter::up_to(Level::Trace));
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut drain = Drain::new();
    let run = write(&path, options(Marks::On), 5_000);
    let store = open(&path);
    let reader = store.read_run(run).expect("the run");
    let items = || reader.chain_of(rx()).items(rx(), None).expect("its items").items.len();

    let (count, cold) = left_by(&mut drain, items);
    assert_eq!(count, 5_000);
    let misses = named(&cold, "store.cache.miss").len();
    assert_ne!(misses, 0, "nothing was in the cache");
    assert_eq!(named(&cold, "store.cache.hit").len(), 0, "nor was any chunk twice in the read");
    let parses = named(&cold, "store.parse");
    assert_eq!(parses.len(), misses, "each chunk missed is parsed");
    assert_eq!(sum(&parses, "items"), 5_000, "each item is in one parse");
    assert_ne!(sum(&named(&cold, "store.read"), "bytes"), 0, "the bytes came from the file");

    let (_, warm) = left_by(&mut drain, items);
    assert_eq!(named(&warm, "store.cache.hit").len(), misses, "each chunk is in the cache now");
    for name in ["store.cache.miss", "store.read", "store.parse"] {
        assert_eq!(named(&warm, name).len(), 0, "a warm read leaves no {name}");
    }
    let gauge = |name| warm.gauges.iter().filter(|(_, n, _)| *n == name).map(|(.., v)| *v).max();
    assert!(gauge("store.cache.bytes") > Some(0), "the cache's bytes: {:?}", warm.gauges);
    assert_eq!(gauge("store.cache.hits"), i64::try_from(misses).ok(), "its hits so far");
}

/// A store with marks off, through all it does: written, sealed, closed with a gather, left unclosed and recovered, compacted,
/// followed by a thread, read by its threads, read whole.
fn session(path: &Path, marks: Marks) {
    let run = write(path, options(marks), 3_000);
    let left_open = {
        let store = Store::open(path, options(marks)).expect("open again");
        let mut w = store.begin_run(&common::run_record(8), RunOptions::live()).expect("begin");
        w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
        let mut track = w.add_events_track(&common::workloads(1, 7)[0].0).expect("track");
        (0..100).for_each(|i| track.push(Tick(i), Tick(i), 0, b"left open").expect("push"));
        track.seal().expect("seal");
        store.snapshot().expect("a snapshot");
        w.id()
    };
    let store = Store::open(path, options(marks)).expect("open and recover");
    store.delete_run(left_open).expect("hide the recovered run");
    store.compact().expect("compact");
    let (in_stream, own) = write_stream(&store);
    store.close().expect("close");
    ProjectFile::gather_at(path, options(marks).project).expect("gather");
    let store = Store::open(path, options(marks)).expect("open the gathered project");
    store.project().undo_next();
    store.close().expect("close");
    let followed = Store::open_read(path, options(marks), Follow::Watched { poll: Duration::from_millis(1) }).expect("follow");
    assert_eq!(read(&followed, run), 3_000);
    assert_eq!(read(&followed, run), 3_000);
    let streamed = followed.read_run(in_stream).expect("the run with a stream file");
    assert_eq!(streamed.chain_of(own).items(own, None).expect("its items").items.len(), 100);
    let opener = followed.run_opener();
    let mut told = followed.subscribe();
    while opener.read(|| followed.opened_run(run).is_err()) {
        told.wait(Duration::from_secs(60));
    }
    followed.timeline().expect("a timeline").track(rx()).expect("its track");
    followed.close().expect("close");
}

crate::common::on_both_layouts! {
fn a_store_with_marks_off_leaves_none() {
    set_filter(Filter::up_to(Level::Trace));
    let root = tempfile::tempdir().expect("scratch");
    let mut drain = Drain::new();
    let ((), on) = left_by(&mut drain, || session(&root.path().join("on.wwt"), Marks::On));
    let mut said: Vec<&str> = on.marks.iter().map(name_of).filter(|n| n.starts_with("store.")).collect();
    said.sort_unstable();
    said.dedup();
    for name in [
        "store.index.page",
        "store.parse",
        "store.project.entries",
        "store.read",
        "store.residency",
        "store.seal",
    ] {
        assert!(said.contains(&name), "with marks on the session leaves {name}: {said:?}");
    }
    let _of_process = ChunkCache::process();
    let ((), off) = left_by(&mut drain, || session(&root.path().join("off.wwt"), Marks::Off));
    let left: Vec<&str> = off.marks.iter().map(name_of).collect();
    assert!(left.is_empty(), "a store with marks off left {left:?}");
    let gauges = off.gauges.iter().filter(|(_, name, _)| *name == "store.cache.bytes").count();
    assert_eq!(gauges, 1, "the gauge of the process's cache, which is no store's: {:?}", off.gauges);
}
}

/// A reader opened without a store marks, and not under [logweaver_marks::suppress].
#[test]
fn a_reader_without_a_store_marks_unless_suppressed() {
    set_filter(Filter::up_to(Level::Trace));
    let root = tempfile::tempdir().expect("scratch");
    let (done, _) = common::write(root.path(), 500, 7, RunOptions::deterministic());
    let mut drain = Drain::new();
    let reads = || {
        common::read_run_as(root.path(), done.id, ReadMode::Prefix)
            .items(rx(), None)
            .expect("its items")
            .items
            .len()
    };
    let (_, sink) = left_by(&mut drain, reads);
    assert_ne!(named(&sink, "store.read").len(), 0);
    let (_, sink) = left_by(&mut drain, || {
        let _quiet = logweaver_marks::suppress();
        reads()
    });
    assert!(sink.marks.is_empty(), "{:?}", sink.marks);
}
