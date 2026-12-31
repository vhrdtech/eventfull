//! A recording's keys, sealed every few seconds for two hours, lie between everything else the project file took
//! meanwhile. Once a gather wrote them together (CORE-252), another PC fetches a few blocks for all of them.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_packets::synth::{self, Stream};
use eventfull_packets::{KEYS, PACKETS, PacketTrackDefs, PacketWriter, TapeFrames};
use eventfull_picture::FrameIndex;
use eventfull_remote_store::{FakeHome, LONG};
use eventfull_store::{
    CloseAs, EventsChain, EventsOptions, Follow, GatherOptions, Gathered, LayoutFold, LayoutSpan, ProjectFile, ProjectOptions, SpanKind,
    SpanOwner, Store, StoreOptions,
};
use eventfull_time::Tick;
use exact_units::Bytes;

use crate::common;

/// Bytes of the blocks a window on another PC fetches.
const BLOCK_BYTES: u64 = 256 << 10;
/// Seconds between two seals of a live recording's tracks.
const SEAL_SECONDS: u64 = 6;
/// Seals of two hours.
const SEALS_OF_2_H: u64 = 2 * 3600 / SEAL_SECONDS;
/// Bytes the project file takes for other tracks between two seals, in items of [OTHER_ITEM_BYTES].
const OTHER_BYTES: usize = 150_000;
const OTHER_ITEM_BYTES: usize = 30_000;

/// What a close does.
#[derive(Clone, Copy, PartialEq)]
enum AtClose {
    Nothing,
    /// A gather that leaves scattered tracks as they lie.
    Gather,
    /// A gather that writes them together.
    Together,
}

/// Options whose close does `at_close`.
fn options(at_close: AtClose) -> StoreOptions {
    let bytes_min = Bytes::new(if at_close == AtClose::Nothing { u64::MAX } else { 0 });
    let scatter_min = if at_close == AtClose::Together {
        GatherOptions::default().scatter_min
    } else {
        0
    };
    let gather = GatherOptions { bytes_min, times_min: 0, scatter_min, ..Default::default() };
    StoreOptions {
        project: ProjectOptions { gather, ..ProjectOptions::deterministic() },
        ..StoreOptions::deterministic()
    }
}

/// Bytes no codec makes small, other ones at each call.
struct Noise(u64);

impl Noise {
    fn fill(&mut self, out: &mut [u8]) {
        for eight in out.chunks_mut(8) {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            eight.copy_from_slice(&self.0.to_le_bytes()[..eight.len()]);
        }
    }
}

/// The run of seed `seed`, of `seals` seals, in the project under `folder`: a frame a second, a key every other one, and between two
/// seals [OTHER_BYTES] of another track in the project file. The store's close does `at_close`.
fn record(folder: &Path, seed: u64, seals: u64, at_close: AtClose) -> (RunId, PacketTrackDefs) {
    std::fs::create_dir_all(folder).expect("the project's folder");
    let store = Store::open(&folder.join("project.wwp"), options(at_close)).expect("open the store");
    let (video, other) = common::defs();
    let mut w = store.begin_run(&common::run_record(seed), common::options(1 << 16, 1 << 40)).expect("begun");
    w.add_clock(&common::media_clock()).expect("the clock");
    let packets = w.add_events_track_with(&video.packets, PACKETS).expect("the packet track");
    let keys = w.add_events_track_with(video.keys.as_ref().expect("a keys track"), KEYS).expect("the keys track");
    let shared = EventsOptions { window: Some(0), chain: EventsChain::Shared };
    let mut other = w.add_events_track_with(&other.packets, shared).expect("another track");
    let mut writer = PacketWriter::new(w.id(), packets, Some(keys));
    let stream = Stream::at_fps(seals * SEAL_SECONDS, 1, 2);
    let (params, data) = (stream.params(), [0x5a_u8; 64]);
    let (mut noise, mut filler) = (Noise(0x9e37_79b9_7f4a_7c15 ^ seed), vec![0; OTHER_ITEM_BYTES]);
    for (n, p) in stream.packets().iter().enumerate() {
        writer.push(&synth::packet_in(&params, p, &data)).expect("pushed");
        if (n as u64 + 1).is_multiple_of(SEAL_SECONDS) {
            writer.seal().expect("sealed");
            let at = Tick(i64::try_from(n).expect("a small number") * 1_000_000_000);
            for _ in 0..OTHER_BYTES / OTHER_ITEM_BYTES {
                noise.fill(&mut filler);
                other.push(at, at, 0, &filler).expect("pushed");
            }
            other.seal().expect("sealed");
        }
    }
    writer.finish().expect("finish");
    drop((writer, other));
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    drop(w);
    store.close().expect("closed");
    (run, video)
}

/// What another PC gave of the project file for the opening and for each of `runs`, its frame index and every key:
/// the bytes of the blocks, and the frames and keys read.
fn fetched(folder: &Path, cache: &Path, runs: &[RunId], video: &PacketTrackDefs) -> (u64, u64, u64) {
    let home = FakeHome::of(folder).expect("the folder reads");
    let shown = Path::new("/other-pc/project");
    let options = StoreOptions {
        files: home.files(cache, shown, LONG),
        ..StoreOptions::deterministic()
    };
    let store = Arc::new(Store::open_read(&shown.join("project.wwp"), options, Follow::OnRefresh).expect("open to read"));
    let (mut frames, mut keys) = (0, 0);
    for run in runs {
        frames += TapeFrames::open(Arc::clone(&store), *run, common::ids(video)).expect("the frames").len();
        let held = store.read_run(*run).expect("the run opens");
        let read = held.events.items(video.keys_id().expect("a keys track"), None).expect("the keys");
        assert_eq!(read.stopped, None);
        keys += read.items.len() as u64;
    }
    let given = home.given();
    let of_project = given.iter().filter(|(name, _)| name.ends_with("project.wwp"));
    let blocks: BTreeSet<u64> = of_project.flat_map(|(_, r)| r.start / BLOCK_BYTES..=(r.end - 1) / BLOCK_BYTES).collect();
    (blocks.len() as u64 * BLOCK_BYTES, frames, keys)
}

/// The pieces of the project file under `folder`, and those of them that hold a chunk of the keys of one of `runs`.
fn pieces_with_keys(folder: &Path, runs: &[RunId], video: &PacketTrackDefs) -> (usize, usize) {
    let store = Store::open_read(&folder.join("project.wwp"), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    let keys = video.keys_id().expect("a keys track");
    let (mut all, mut with) = (BTreeSet::new(), BTreeSet::new());
    for run in runs {
        let held = store.read_run(*run).expect("the run opens");
        let mut fold = LayoutFold::new(8);
        let mut each = |s: &LayoutSpan| {
            all.extend(s.piece);
            if matches!(s.owner, SpanOwner::Track { id, .. } if id == keys) && s.kind == SpanKind::Chunk {
                with.extend(s.piece);
            }
        };
        while !held.events.fold_layout_with(&mut fold, 4096, &mut each).expect("counted") {}
    }
    (all.len(), with.len())
}

#[test]
fn two_hours_of_keys_are_a_few_blocks_once_written_together() {
    let scratch = tempfile::tempdir().expect("scratch");
    let folder = scratch.path().join("home");
    let (run, video) = record(&folder, 1, SEALS_OF_2_H, AtClose::Nothing);
    let path = folder.join("project.wwp");
    let len = std::fs::metadata(&path).expect("the file").len();
    let (before, frames, keys) = fetched(&folder, &scratch.path().join("before"), &[run], &video);
    assert_eq!(frames, SEALS_OF_2_H * SEAL_SECONDS, "a frame a second");
    assert_eq!(keys, SEALS_OF_2_H * SEAL_SECONDS / 2, "a key every other one");
    assert!(before > len / 2, "the keys lie all over the file: {before} of {len} bytes fetched");
    assert_eq!(pieces_with_keys(&folder, &[run], &video), (1, 1));

    assert_eq!(ProjectFile::gather_at(&path, options(AtClose::Together).project).expect("gathered"), Gathered::Done);
    let (after, frames_after, keys_after) = fetched(&folder, &scratch.path().join("after"), &[run], &video);
    assert_eq!((frames_after, keys_after), (frames, keys), "every frame and key as before");
    // the opening, the run, the index pages and the keys together
    assert!(after < 4 << 20, "{after} bytes fetched of {len}, {before} before");
    let (opening, ..) = fetched(&folder, &scratch.path().join("opening"), &[], &video);
    assert!(after <= opening + 2 * BLOCK_BYTES, "{after} bytes with the keys, {opening} for the opening alone");
    assert_eq!(
        pieces_with_keys(&folder, &[run], &video),
        (3, 2),
        "the keys as written and the piece of them together"
    );
}

/// The project of ten openings that each record twelve minutes and do `at_close`: its runs, the tracks and the file's length.
fn ten_openings(folder: &Path, at_close: AtClose) -> (Vec<RunId>, PacketTrackDefs, u64) {
    let mut runs = Vec::new();
    let (video, _) = common::defs();
    for seed in 1..=10 {
        runs.push(record(folder, seed, SEALS_OF_2_H / 10, at_close).0);
    }
    (runs, video, std::fs::metadata(folder.join("project.wwp")).expect("the file").len())
}

/// Ten openings that each gather at their close leave the keys in two pieces each. All of them are read from the blocks
/// the opening fetches: for each piece more, at most those of what it says of itself, its bundle of types and the copy of it.
#[test]
fn keys_of_ten_openings_are_read_from_the_blocks_of_the_opening() {
    let scratch = tempfile::tempdir().expect("scratch");
    let every = (SEALS_OF_2_H * SEAL_SECONDS, SEALS_OF_2_H * SEAL_SECONDS / 2);

    // what a piece says of itself is little but the bundle, and starts and ends within a block
    let a_piece = 2 * eventfull_core::SNAPSHOT_BUNDLE.len() as u64 + BLOCK_BYTES;

    let folder = scratch.path().join("as-they-lie");
    let (runs, video, len) = ten_openings(&folder, AtClose::Gather);
    assert_eq!(pieces_with_keys(&folder, &runs, &video), (11, 10));
    let (opening_before, ..) = fetched(&folder, &scratch.path().join("opening-before"), &[], &video);
    let (before, frames, keys) = fetched(&folder, &scratch.path().join("before"), &runs, &video);
    assert_eq!((frames, keys), every, "every frame and key");
    assert!(before > len / 2, "the keys lie all over the file: {before} of {len} bytes fetched");

    let folder = scratch.path().join("together");
    let (runs, video, _) = ten_openings(&folder, AtClose::Together);
    assert_eq!(pieces_with_keys(&folder, &runs, &video), (21, 20), "each opening's keys as written and together");
    let (opening, ..) = fetched(&folder, &scratch.path().join("opening"), &[], &video);
    let (after, frames, keys) = fetched(&folder, &scratch.path().join("after"), &runs, &video);
    assert_eq!((frames, keys), every, "every frame and key");
    assert!(after <= opening + 2 * BLOCK_BYTES, "{after} bytes with the keys, {opening} for the opening alone");
    assert!(
        opening <= opening_before + 10 * a_piece,
        "{opening} bytes for the opening, {opening_before} without"
    );
    assert!(after <= 21 * a_piece, "{after} bytes fetched of 21 pieces, {before} before");
}
