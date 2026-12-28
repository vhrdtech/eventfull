//! Scattered small tracks written together by a gather (CORE-252): a whole read of one then touches a few blocks, each
//! item is shown once under its number, and a chunk that doesn't read at one place is read at the other.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{EventsDef, RunId, TrackId};
use eventfull_store::check::{Verdict, check};
use eventfull_store::{
    ChunkRef, CloseAs, EventItem, Follow, GatherOptions, Gathered, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, Store,
    StoreOptions, default_codec,
};
use eventfull_time::Tick;
use exact_units::Bytes;
use ww_tape::{Element, ElementDesc, TrackDefOwned};

use crate::common::{self, W};
use crate::gather::{Counted, never, unread};
use crate::series::{id, voltage};

/// Bytes of the blocks a window on another PC keeps of a file.
const BLOCK_BYTES: u64 = 256 << 10;
/// Chunks of keys a run seals.
const SEALS: i64 = 24;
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
            w.push(3, at, at, 0, &(seal * 3 + k).to_le_bytes()).expect("pushed");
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
    let listed = chunks(&path, run, id(&keys()));
    assert_eq!(i64::try_from(listed.len()), Ok(SEALS));
    assert!(listed.iter().all(|c| c.offset >= first_len), "the chunks written again are read: {listed:?}");
    let after = blocks_of_keys(&path, run);
    assert!(after.len() <= 3, "the chunks and their index pages: {after:?}");
    let checked = check(&path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{checked:?}");

    // what lies together is not written again
    let len = std::fs::metadata(&path).expect("a file").len();
    assert_eq!(ProjectFile::gather_at(&path, asked()).expect("asked"), Gathered::NothingToDo);
    assert_eq!(std::fs::metadata(&path).expect("a file").len(), len);
    assert_eq!(BLOCK_BYTES, eventfull_store::FETCH_BLOCK_BYTES);
}
