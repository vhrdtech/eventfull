//! Scattered small tracks written together by a gather (CORE-252): a whole read of one then touches a few blocks, each
//! item is shown once under its number, and a chunk that doesn't read at one place is read at the other.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{EventsDef, RunId, TrackId};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    ChunkRef, CloseAs, EventItem, Follow, GatherOptions, Gathered, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, Store,
    StoreOptions, default_codec, map_track_def,
};
use eventfull_time::{MapSegment, Ratio64, Tick};
use exact_units::Bytes;
use ww_tape::{Element, ElementDesc, TrackDefOwned};

use crate::common::{self, W};
use crate::gather::{BLOCK_BYTES, Counted, always, never, unread};
use crate::series::{id, voltage};

/// Chunks of keys a run seals.
const SEALS: i64 = 24;
/// [GatherOptions::scatter_min] by default: a track read whole from fewer blocks than this stays as it lies.
const SCATTER_MIN: usize = 8;
/// Samples between two of them: more bytes than a block, so each chunk of keys lies in a block of its own.
const VALUES: i32 = 70_000;

/// The small track sealed every few items.
fn keys() -> TrackDefOwned {
    common::track(3, 1, "video.keys", "a", EventsDef::INSTANTS)
}

/// Options whose gather runs only when asked, for what an opening gains or for a scattered track.
fn asked() -> ProjectOptions {
    ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(0),
            times_min: u32::MAX,
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    }
}

/// The payload of key `n` of the run of seed `seed`: bytes found nowhere else in the file.
fn mark(seed: u64, n: i64) -> String {
    format!("key-{seed:04}-mark-{n:06}")
}

/// A closed run whose keys are sealed [SEALS] times, three items each, a block of samples between two seals.
fn scattered_run(project: &ProjectFile, seed: u64) -> RunId {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
    w.chain = eventfull_store::SeriesChain::Shared;
    common::add_clocks(&mut w);
    w.add_events_track(&keys()).expect("a track");
    w.add_series_track(&voltage(), Tick(0), default_codec(ElementDesc::of(Element::I32)))
        .expect("a track");
    let salt = i32::try_from(seed).expect("a small seed");
    for seal in 0..SEALS {
        for k in 0..3 {
            let at = Tick(seal * 1000 + k);
            w.push(3, at, at, 0, mark(seed, seal * 3 + k).as_bytes()).expect("pushed");
        }
        // values no codec makes small
        let noise = (0..VALUES).map(|v| (v ^ i32::try_from(seal).expect("small")).wrapping_mul(0x9E37_79B1_u32.cast_signed()) ^ salt);
        w.push_samples(10, &noise.collect::<Vec<_>>()).expect("samples");
        w.seal_all().expect("sealed");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    run
}

/// A project of one such run, never gathered: its path and the run.
fn scattered(root: &Path) -> (PathBuf, RunId) {
    let project = common::project_with(root, never());
    let run = scattered_run(&project, 1);
    project.close().expect("closed");
    (common::project_path(root), run)
}

/// The keys of `run` in the project at `path`, read whole, with no damage.
fn items(path: &Path, run: RunId) -> Vec<EventItem> {
    let r = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens");
    assert_eq!(r.events.damage(), vec![]);
    r.events.items(id(&keys()), None).expect("items").items
}

/// The items that the lowest nodes of the keys' item tree cover.
fn items_in_tree(path: &Path, run: RunId) -> u64 {
    let r = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens");
    r.events
        .event_tree(id(&keys()), 0, 0..u64::MAX)
        .expect("a tree")
        .nodes
        .iter()
        .map(|n| n.items)
        .sum()
}

/// The chunks of track `track` of `run` as a reader of the project at `path` lists them.
fn chunks(path: &Path, run: RunId, track: TrackId) -> Vec<ChunkRef> {
    let r = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens");
    r.events.chunks(track).expect("chunks").iter().copied().collect()
}

/// The blocks a whole read of the keys of `run` touches in a copy of the project at `path`, beside those its opening
/// and the run's touch.
fn blocks_of_keys(path: &Path, run: RunId) -> BTreeSet<u64> {
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&unread(path, "read.wwt"), options, Follow::OnRefresh).expect("a store");
    let held = store.read_run(run).expect("the run opens");
    let opened = files.blocks();
    let read = held.events.items(id(&keys()), None).expect("items").items;
    assert_eq!(i64::try_from(read.len()), Ok(SEALS * 3));
    files.blocks().difference(&opened).copied().collect()
}

#[test]
fn a_gather_writes_a_scattered_track_together() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = scattered(root.path());
    let want = items(&path, run);
    assert_eq!(i64::try_from(want.len()), Ok(SEALS * 3));
    let before = blocks_of_keys(&path, run);
    assert!(before.len() >= 16, "nearly each chunk in a block of its own: {}", before.len());
    let first_len = std::fs::metadata(&path).expect("a file").len();

    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("gathered"), Gathered::Done);
    assert_eq!(items(&path, run), want, "each item once, under its number");
    let r = RunReader::open(&path, run, ReadMode::Prefix).expect("the run opens");
    assert_eq!(r.events.sealed_end(id(&keys())).expect("an end").items, want.len() as u64, "counted once");
    let listed = chunks(&path, run, id(&keys()));
    assert_eq!(i64::try_from(listed.len()), Ok(SEALS));
    assert!(listed.iter().all(|c| c.offset >= first_len), "the chunks written again are read: {listed:?}");
    let after = blocks_of_keys(&path, run);
    assert!(after.len() <= 3, "the chunks and their index pages: {after:?}");
    let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");
    assert_eq!((checked.damaged_data, checked.lost_items.len(), checked.unlisted), (0, 0, 0), "{checked:?}");

    // what lies together is not written again
    let len = std::fs::metadata(&path).expect("a file").len();
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("asked"), Gathered::NothingToDo);
    assert_eq!(std::fs::metadata(&path).expect("a file").len(), len);
}

/// [items] of a file that may end anywhere.
fn items_read(path: &Path, run: RunId) -> Vec<EventItem> {
    let r = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens");
    r.events.items(id(&keys()), None).expect("items").items
}

/// Change a byte in the middle of the block of chunk `c` in the file at `path`.
fn spoil(path: &Path, c: &ChunkRef) {
    let mut bytes = std::fs::read(path).expect("the file");
    let at = usize::try_from(c.offset).expect("an offset") + c.len as usize / 2;
    bytes[at] ^= 0x55;
    std::fs::write(path, bytes).expect("written");
}

/// The offsets of the damage `r` names.
fn damage_at(r: &RunReader) -> Vec<u64> {
    r.events.damage().iter().map(|d| d.offset).collect()
}

#[test]
fn a_chunk_that_fails_at_one_place_is_read_at_the_other() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = scattered(root.path());
    let want = items(&path, run);
    let first = chunks(&path, run, id(&keys()));
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("gathered"), Gathered::Done);
    let again = chunks(&path, run, id(&keys()));
    let all = 0..want.len() as u64;
    let n = 5;

    // the one written again fails: the first one is read in its place, and the bad block is named
    let bad = unread(&path, "again-bad.wwt");
    spoil(&bad, &again[n]);
    let r = RunReader::open(&bad, run, ReadMode::Prefix).expect("the run opens");
    let read = r.events.items(id(&keys()), None).expect("items");
    assert_eq!((read.items, read.stopped), (want.clone(), None));
    assert_eq!(damage_at(&r), [again[n].offset]);
    assert_eq!(
        check(&bad, &StoreOptions::deterministic()).expect("checked").damaged_data,
        1,
        "the check reads both places"
    );

    // the first one fails: no read takes it, a verify reads both and names it
    let bad = unread(&path, "first-bad.wwt");
    spoil(&bad, &first[n]);
    let r = RunReader::open(&bad, run, ReadMode::Prefix).expect("the run opens");
    let read = r.events.items(id(&keys()), None).expect("items");
    assert_eq!((read.items, read.stopped), (want.clone(), None));
    assert_eq!(damage_at(&r), Vec::<u64>::new());
    let verified = r.events.event_reads(id(&keys())).expect("reads").verify(all.clone()).expect("verified");
    assert_eq!(verified.damaged, vec![], "the chunk reads");
    assert_eq!(damage_at(&r), [first[n].offset]);
    assert_eq!(
        check(&bad, &StoreOptions::deterministic()).expect("checked").damaged_data,
        1,
        "the check reads both places"
    );

    // both fail: the chunk is damaged
    let bad = unread(&path, "both-bad.wwt");
    spoil(&bad, &first[n]);
    spoil(&bad, &again[n]);
    let r = RunReader::open(&bad, run, ReadMode::Prefix).expect("the run opens");
    let read = r.events.items(id(&keys()), None).expect("items");
    assert_eq!(read.items, want[..n * 3]);
    assert_eq!(read.stopped.map(|d| d.offset), Some(again[n].offset));
    assert_eq!(
        check(&bad, &StoreOptions::deterministic()).expect("checked").damaged_data,
        2,
        "each bad block is counted"
    );
}

/// A verdict a read gave stays right while one place after the other goes bad under the reader.
#[test]
fn a_verdict_kept_is_bad_only_when_both_places_fail() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = scattered(root.path());
    let want = items(&path, run);
    let first = chunks(&path, run, id(&keys()));
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("gathered"), Gathered::Done);
    let again = chunks(&path, run, id(&keys()));
    let all = 0..want.len() as u64;
    // which place fails first
    for (n, order) in [(3, [&again, &first]), (7, [&first, &again])] {
        let bad = unread(&path, &format!("kept-{n}.wwt"));
        let r = RunReader::open(&bad, run, ReadMode::Prefix).expect("the run opens");
        let reads = r.events.event_reads(id(&keys())).expect("reads");
        assert_eq!(reads.verify(all.clone()).expect("verified").damaged, vec![], "every chunk intact");
        spoil(&bad, &order[0][n]);
        assert_eq!(reads.verify(all.clone()).expect("verified").damaged, vec![], "one place still reads");
        assert_eq!(damage_at(&r), [order[0][n].offset], "the bad place is named");
        spoil(&bad, &order[1][n]);
        let damaged = reads.verify(all.clone()).expect("verified").damaged;
        assert_eq!(damaged.iter().map(|d| d.offset).collect::<Vec<_>>(), [again[n].offset], "both failed");
    }
}

/// A gather killed after any byte it wrote for a scattered track: each item is still read once, before and after the
/// next open to write.
#[test]
fn a_gather_of_scattered_tracks_killed_at_any_step_loses_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = scattered(root.path());
    let want = items(&path, run);
    let whole_until = common::pieces_of(&path).concat().len();
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("gathered"), Gathered::Done);
    let bytes = std::fs::read(&path).expect("the file");
    let spans = common::piece_spans(&path);
    assert_eq!(spans.len(), 3, "the chunks written again have a piece of their own");
    // the end of the piece before is written over by the piece after it: from there on, cut at each place
    let from = spans[1].start.min(whole_until);
    let steps = (from..=bytes.len()).step_by(89).chain([bytes.len()]);
    for (k, len) in steps.enumerate() {
        let torn = root.path().join(format!("torn-{k}.wwt"));
        std::fs::write(&torn, &bytes[..len]).expect("written");
        assert!(items_read(&torn, run) == want, "cut at byte {len} of {}", bytes.len());
        if k % 16 == 0 {
            let project = ProjectFile::open(&torn, never()).unwrap_or_else(|e| panic!("cut at byte {len}: {e}"));
            assert!(project.lost().is_empty(), "cut at byte {len}: {:?}", project.lost());
            project.close().expect("closed");
            assert!(items(&torn, run) == want, "cut at byte {len}, opened to write");
            let checked = check(&torn, &StoreOptions::deterministic()).expect("checked");
            assert_eq!(checked.verdict(), Verdict::Whole, "cut at byte {len}: {checked:?}");
            assert_eq!(items_in_tree(&torn, run), want.len() as u64, "cut at byte {len}: each item is in the tree once");
            // and the next gather writes the track together, whatever the first left
            // a next gather writes together what the first left scattered, and nothing a second time
            let _: Gathered = ProjectFile::gather_at(&torn, asked()).expect("gathered");
            assert!(items(&torn, run) == want, "cut at byte {len}, gathered again");
            let blocks = blocks_of_keys(&torn, run).len();
            assert!(blocks < SCATTER_MIN + 3, "cut at byte {len}: {blocks} blocks, fewer than make a track scattered");
        }
        std::fs::remove_file(&torn).expect("removed");
    }
}

/// The blocks an open to read of the project at `path` touches, no run opened.
fn blocks_of_opening(path: &Path) -> usize {
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(path, options, Follow::OnRefresh).expect("a store");
    assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    files.blocks().len()
}

#[test]
fn an_opening_touches_no_block_more_for_the_chunks_written_again() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, _) = scattered(root.path());
    let (with, without) = (unread(&path, "with.wwt"), unread(&path, "without.wwt"));
    let gather = |scatter_min| ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(0),
            times_min: 0,
            scatter_min,
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    };
    assert_eq!(ProjectFile::gather_at(&with, gather(8)).expect("gathered"), Gathered::Done);
    assert_eq!(ProjectFile::gather_at(&without, gather(0)).expect("gathered"), Gathered::Done);
    assert_eq!((common::piece_spans(&with).len(), common::piece_spans(&without).len()), (3, 2));
    assert_eq!(GatherOptions::default().scatter_min as usize, SCATTER_MIN);
    let (with, without) = (blocks_of_opening(&with), blocks_of_opening(&without));
    // both are the head of the file, the end of its first piece and the pieces after it; where these cross from one block
    // to the next depends on the file's length, so either may be one less
    assert!(with <= 3 && without <= 3, "{with} blocks with the chunks written again, {without} without");
}

/// A compact after a run is deleted leaves neither place of its chunks in the file.
#[test]
fn a_compact_removes_both_places_of_a_removed_runs_chunks() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let (gone, stays) = (scattered_run(&project, 1), scattered_run(&project, 2));
    project.close().expect("closed");
    let path = common::project_path(root.path());
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("gathered"), Gathered::Done);
    // a stretch of a chunk of each run's keys, as the file holds it
    let stretch = |run| {
        let c = chunks(&path, run, id(&keys()))[7];
        let (bytes, at) = (std::fs::read(&path).expect("the file"), usize::try_from(c.offset).expect("an offset"));
        bytes[at + 40..at + c.len as usize - 8].to_vec()
    };
    let stretches = [stretch(gone), stretch(stays)];
    let found = |n: usize| {
        let bytes = std::fs::read(&path).expect("the file");
        bytes.windows(stretches[n].len()).filter(|b| *b == &stretches[n][..]).count()
    };
    assert_eq!((found(0), found(1)), (2, 2), "each chunk at two places");
    let want = items(&path, stays);

    let store = Store::open(&path, StoreOptions { project: never(), ..StoreOptions::deterministic() }).expect("a store");
    store.delete_run(gone).expect("hidden");
    let done = store.compact().expect("compacted");
    assert_eq!(done.runs, vec![gone], "{done:?}");
    store.close().expect("closed");
    assert_eq!((found(0), found(1)), (0, 2), "nothing of the removed run, the other as it was");
    assert_eq!(items(&path, stays), want);
    assert!(blocks_of_keys(&path, stays).len() <= 4, "still together");
}

/// A close reads and writes for scattered tracks within its bound: the newest run first, the others at later closes.
#[test]
fn a_close_writes_together_within_its_bound_and_goes_on_at_the_next() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let runs = [scattered_run(&project, 1), scattered_run(&project, 2)];
    project.close().expect("closed");
    let path = common::project_path(root.path());
    let want = runs.map(|run| items(&path, run));
    let bounded = ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(0),
            times_min: 0,
            close_bytes_max: Bytes::new(1),
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    };
    // which runs' keys lie together after each close that wrote
    for (seed, together) in [(3, [false, true]), (4, [true, true])] {
        let project = ProjectFile::open(&path, bounded.clone()).expect("opened");
        crate::gather::long_run(&project, seed, 100);
        let closed = project.close_told().expect("closed");
        assert!(matches!(closed.gathered, Some(Ok(Gathered::Done))), "{closed:?}");
        for n in 0..2 {
            assert_eq!(items(&path, runs[n]), want[n], "run {n} after the close of seed {seed}");
            let blocks = blocks_of_keys(&path, runs[n]).len();
            assert_eq!(blocks <= 3, together[n], "run {n} after the close of seed {seed}: {blocks} blocks");
        }
    }
}

/// A reader that follows the file while a gather writes a scattered track again shows each item once at every step,
/// in a run opened then and in one it held from before.
#[test]
fn a_reader_follows_a_gather_of_scattered_tracks() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = scattered(root.path());
    let before = std::fs::read(&path).expect("the file");
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("gathered"), Gathered::Done);
    let after = std::fs::read(&path).expect("the file");
    assert!(after.starts_with(&before), "a gather writes after what is there");

    let growing = root.path().join("growing.wwt");
    std::fs::write(&growing, &before).expect("written");
    let store = Store::open_read(&growing, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    let mut held = store.read_run(run).expect("the run opens");
    let want = held.events.items(id(&keys()), None).expect("items").items;
    assert_eq!(i64::try_from(want.len()), Ok(SEALS * 3));
    for len in (before.len()..after.len()).step_by(211).chain([after.len()]) {
        std::fs::write(&growing, &after[..len]).expect("written");
        store.refresh().expect("refreshed");
        let opened = store.read_run(run).expect("the run opens");
        assert!(
            opened.events.items(id(&keys()), None).expect("items").items == want,
            "{len} of {} bytes",
            after.len()
        );
        assert_eq!(opened.events.damage(), vec![], "{len} of {} bytes", after.len());
        let refreshed = store.refresh_held(&mut held);
        assert!(refreshed.failed.is_none(), "{len} of {} bytes: {:?}", after.len(), refreshed.failed);
        assert!(
            held.events.items(id(&keys()), None).expect("items").items == want,
            "{len} of {} bytes, held",
            after.len()
        );
        assert_eq!(held.events.damage(), vec![], "{len} of {} bytes, held", after.len());
        assert!(store.follow_damage().is_empty(), "{:?}", store.follow_damage());
    }
    // the run held since before the gather reads the chunks written again
    let listed: Vec<ChunkRef> = held.events.chunks(id(&keys())).expect("chunks").iter().copied().collect();
    assert!(listed.iter().all(|c| c.offset >= before.len() as u64), "{listed:?}");
}

/// A scattered track with a chunk that doesn't read stays as it lies, and a gather asked for that gains nothing else
/// writes nothing for it, however often it is asked.
#[test]
fn a_gather_asked_for_leaves_a_file_whose_scattered_track_does_not_read() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = scattered(root.path());
    // once for what an opening gains, with no track taken
    let ends_only = ProjectOptions {
        gather: GatherOptions {
            bytes_min: Bytes::new(0),
            times_min: u32::MAX,
            scatter_min: 0,
            ..Default::default()
        },
        ..ProjectOptions::deterministic()
    };
    let _: Gathered = ProjectFile::gather_at(&path, ends_only).expect("gathered");
    spoil(&path, &chunks(&path, run, id(&keys()))[5]);
    let len = std::fs::metadata(&path).expect("a file").len();
    for _ in 0..2 {
        assert_eq!(ProjectFile::gather_at(&path, asked()).expect("asked"), Gathered::NothingToDo);
        assert_eq!(std::fs::metadata(&path).expect("a file").len(), len, "nothing written");
    }
    let project = ProjectFile::open(&path, asked()).expect("opened");
    assert_eq!(project.gather().expect("asked"), Gathered::NothingToDo);
    project.close().expect("closed");
    assert_eq!(
        std::fs::metadata(&path).expect("a file").len(),
        len,
        "nothing written by an open that wrote nothing"
    );
}

/// Runs of [mapped].
const MAPPED: u64 = 8;

/// A project of [MAPPED] runs never gathered, each with a clock map track of one item and more samples than a block after
/// it; the runs and the map track.
fn mapped(root: &Path) -> (PathBuf, Vec<RunId>, TrackId) {
    let project = common::project_with(root, never());
    let dev = common::clock(common::DEV, "dev");
    let run = |seed: u64| {
        let mut w = W::begin_in(&project, &common::run_record(seed), RunOptions::deterministic()).expect("begun");
        w.chain = eventfull_store::SeriesChain::Shared;
        common::add_clocks(&mut w);
        let mut map = w.add_map_track(&dev, common::HOST, false).expect("a map track");
        map.push(&MapSegment::new(Tick(0), None, Tick(0), Ratio64::ONE, 0).expect("not empty"))
            .expect("pushed");
        drop(map);
        w.add_series_track(&voltage(), Tick(0), default_codec(ElementDesc::of(Element::I32)))
            .expect("a track");
        let salt = i32::try_from(seed).expect("a small seed");
        let noise = (0..4 * VALUES).map(|v| v.wrapping_mul(0x9E37_79B1_u32.cast_signed()) ^ salt);
        w.push_samples(10, &noise.collect::<Vec<_>>()).expect("samples");
        let run = w.id();
        w.close(CloseAs::Closed).expect("closed");
        run
    };
    let runs: Vec<_> = (1..=MAPPED).map(run).collect();
    project.close().expect("closed");
    let track = id(&map_track_def(1, 1, common::DEV, common::HOST));
    (common::project_path(root), runs, track)
}

/// The clock map tracks of all runs, each a chunk in a block of its own, lie together after a gather that is due
/// (CORE-254); none runs for them alone.
#[test]
fn a_gather_writes_the_clock_map_tracks_together() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, runs, track) = mapped(root.path());
    let blocks = |path: &Path| {
        let of = |run: &RunId| chunks(path, *run, track).first().expect("a chunk").offset / BLOCK_BYTES;
        runs.iter().map(of).collect::<BTreeSet<_>>().len() as u64
    };
    assert_eq!(blocks(&path), MAPPED);
    let len = std::fs::metadata(&path).expect("the file").len();
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("asked"), Gathered::NothingToDo);
    assert_eq!(std::fs::metadata(&path).expect("the file").len(), len, "nothing is written for them alone");
    let read = |path: &Path, run: RunId| {
        let r = RunReader::open(path, run, ReadMode::Prefix).expect("the run opens");
        r.events.items(track, None).expect("items").items
    };
    let before: Vec<_> = runs.iter().map(|run| read(&path, *run)).collect();
    let gathered = unread(&path, "gathered.wwt");
    assert_eq!(ProjectFile::gather_at(&gathered, always()).expect("gathered"), Gathered::Done);
    assert!(blocks(&gathered) <= 2, "{} blocks of {MAPPED} map tracks", blocks(&gathered));
    let after: Vec<_> = runs.iter().map(|run| read(&gathered, *run)).collect();
    assert_eq!(after, before);
}
