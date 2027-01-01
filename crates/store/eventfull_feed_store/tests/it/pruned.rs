//! Tracks whose items were deleted on purpose: named as such, apart from damage, and no reason to stop.

use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use eventfull_feed::{News, ReadItems as _};
use eventfull_feed_api::GapCause;
use eventfull_feed_store::{StoreReader, StoreTrack};
use eventfull_store::layout::{files_dir, stream_file};
use eventfull_store::{CloseAs, Pressure, Store, StoreOptions};
use ww_tape::{ItemNum, TrackNum};

use crate::made::Writing;
use crate::source::{Reads, gaps};

/// Steps of each run, and what they write.
const STEPS: i64 = 40;
const EVENTS: u64 = 17 * 40;
const SAMPLES: u64 = 40 * 40;

struct Project {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    store: Arc<Store>,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("scratch");
        let path = dir.path().join("runs");
        let store = Arc::new(Store::open(&path, StoreOptions::deterministic()).expect("a project file"));
        Self { _dir: dir, path, store }
    }

    /// A run whose tracks each have a stream file.
    fn run(&self, name: &str) -> Writing {
        let mut run = Writing::begin_apart(&self.store, name);
        (0..STEPS).for_each(|_| run.step());
        run
    }

    fn closed(&self, name: &str) -> Writing {
        let mut run = self.run(name);
        run.close(CloseAs::Closed);
        run
    }
}

/// The events of run `n` are track 10 + n of a feed, its samples 20 + n.
fn sent(runs: &[Writing]) -> Vec<StoreTrack> {
    let track = |number, run, id| StoreTrack {
        number: TrackNum::new(number),
        run,
        id,
        first_item: ItemNum::ZERO,
        known_to: None,
    };
    (0..)
        .zip(runs)
        .flat_map(|(n, r)| [track(10 + n, r.run, r.events), track(20 + n, r.run, r.iq)])
        .collect()
}

/// How many items came of track `number`.
fn came(news: &[News], number: u32) -> u64 {
    let of = |n: &News| match n {
        News::Events(b) if b.track.get() == number => b.items.len() as u64,
        News::Samples(b) if b.track.get() == number => b.len() as u64,
        _ => 0,
    };
    news.iter().map(of).sum()
}

fn now(reader: &mut StoreReader) -> Vec<News> {
    let mut cx = Context::from_waker(Waker::noop());
    let next = || match reader.poll_next(&mut cx) {
        Poll::Ready(news) => news.expect("the store reads"),
        Poll::Pending => None,
    };
    std::iter::from_fn(next).collect()
}

#[test]
fn a_pruned_run_is_one_gap_wherever_it_is_among_the_others() {
    for pruned in 0..3 {
        let project = Project::new();
        let runs: Vec<Writing> = ["one", "two", "three"].map(|name| project.closed(name)).into();
        for track in [runs[pruned].events, runs[pruned].iq] {
            project.store.prune_track(runs[pruned].run, track).expect("pruned");
        }
        let over_a_feed = Reads::new(&project.store, sent(&runs)).all(Duration::ZERO);
        let mut reader = StoreReader::new(&project.store, &sent(&runs), Pressure::Everything).expect("begins");
        for (way, news) in [("a feed", over_a_feed), ("the store", now(&mut reader))] {
            for n in 0..3 {
                for (number, items) in [(10 + n, EVENTS), (20 + n, SAMPLES)] {
                    let is_pruned = n as usize == pruned;
                    let expected = if is_pruned { vec![(0, items, GapCause::Removed)] } else { vec![] };
                    assert_eq!(gaps(&news, number), expected, "track {number} over {way}, run {pruned} pruned");
                    assert_eq!(came(&news, number), if is_pruned { 0 } else { items }, "track {number} over {way}");
                }
            }
        }
    }
}

#[test]
fn deleted_items_and_a_damaged_chunk_have_causes_of_their_own() {
    let project = Project::new();
    let runs = [project.closed("one"), project.closed("two")];
    project.store.prune_track(runs[0].run, runs[0].iq).expect("pruned");
    let held = project.store.read_run(runs[1].run).expect("a run");
    let chunks = held.chain_of(runs[1].iq).chunks(runs[1].iq).expect("chunks");
    assert!(chunks.len() > 2, "a chunk with others on both sides");
    let mut file = std::fs::File::options()
        .read(true)
        .write(true)
        .open(stream_file(&files_dir(&project.path), runs[1].run, runs[1].iq))
        .expect("its stream file");
    let at = SeekFrom::Start(chunks[1].offset + u64::from(chunks[1].len) / 2);
    let mut byte = [0];
    file.seek(at).and_then(|_| file.read_exact(&mut byte)).expect("a byte");
    file.seek(at).and_then(|_| file.write_all(&[byte[0] ^ 0x10])).expect("another");
    let news = Reads::new(&project.store, sent(&runs)).all(Duration::ZERO);
    assert_eq!(gaps(&news, 20), [(0, SAMPLES, GapCause::Removed)]);
    let (first, items) = (chunks[1].first_item, chunks[1].end_item() - chunks[1].first_item);
    assert_eq!(gaps(&news, 21), [(first, items, GapCause::Damaged)], "its own samples and no others");
    assert_eq!(came(&news, 21), SAMPLES - items);
}

#[test]
fn a_reader_that_waits_for_a_live_run_goes_on_past_a_pruned_one() {
    let project = Project::new();
    let mut runs = [project.closed("one"), project.run("two")];
    project.store.prune_track(runs[0].run, runs[0].iq).expect("pruned");
    let mut reader = StoreReader::new(&project.store, &sent(&runs), Pressure::Everything).expect("begins");
    let first = now(&mut reader);
    assert_eq!(gaps(&first, 20), [(0, SAMPLES, GapCause::Removed)]);
    assert_eq!((came(&first, 11), came(&first, 21)), (EVENTS, SAMPLES));
    runs[1].step();
    let more = now(&mut reader);
    assert_eq!((came(&more, 11), came(&more, 21)), (17, 40), "what is written later comes as before");
}
