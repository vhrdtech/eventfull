//! A result while it is written: items out of order inside the reorder window, late items in the backfill result,
//! snapshots that match a naive model at every step and take no lock of the writer while they are read.

use std::sync::Arc;

use eventfull_core::EventsDef;
use eventfull_store::{ChunkCache, EventItem, OpenFiles, ReadMode, ResultOptions, ResultReader, ResultSnapshot, ResultWriter};
use eventfull_time::Tick;
use proptest::prelude::*;

use crate::common::{self, HOST};

pub(crate) fn cache() -> Arc<ChunkCache> {
    ChunkCache::new(1 << 20, OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")))
}

/// A writer of one events track (number 1, instants with flags) on the host clock.
pub(crate) fn writer(root: &std::path::Path, seed: u64, options: ResultOptions) -> ResultWriter {
    let mut w = ResultWriter::create(root, &common::run_record(seed), options).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    w
}

pub(crate) fn track_id() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS))
}

/// What the writer is meant to do, done the plain way: an open list sorted by start (an item after those with the
/// same start), the oldest `chunk` sealed once `chunk + window` are open, an item before the newest sealed one sent
/// to the backfill model.
#[derive(Debug, Default, Clone)]
struct Model {
    sealed: Vec<(i64, u32, Vec<u8>)>,
    open: Vec<(i64, u32, Vec<u8>)>,
    backfill: Option<Box<Model>>,
}

impl Model {
    /// False when the item is refused: late at the deepest backfill level.
    fn push(&mut self, chunk: usize, window: usize, start: i64, flags: u32, payload: Vec<u8>) -> bool {
        self.push_at(0, chunk, window, start, flags, payload)
    }

    fn push_at(&mut self, depth: u8, chunk: usize, window: usize, start: i64, flags: u32, payload: Vec<u8>) -> bool {
        if self.sealed.last().is_some_and(|s| start < s.0) {
            if depth >= eventfull_store::write::BACKFILL_DEPTH_MAX {
                return false;
            }
            return self.backfill.get_or_insert_default().push_at(depth + 1, chunk, window, start, flags, payload);
        }
        let at = self.open.partition_point(|o| o.0 <= start);
        self.open.insert(at, (start, flags, payload));
        if self.open.len() >= chunk + window {
            self.sealed.extend(self.open.drain(..chunk));
        }
        true
    }

    fn items(&self) -> Vec<EventItem> {
        self.sealed
            .iter()
            .chain(&self.open)
            .enumerate()
            .map(|(i, (start, flags, payload))| EventItem {
                ordinal: i as u64,
                start: *start,
                end: *start,
                flags: *flags,
                payload: payload.clone(),
                suspect: false,
            })
            .collect()
    }

    fn sealed_len(&self) -> u64 {
        self.sealed.len() as u64
    }
}

/// The snapshot's items of the track, and of each backfill level below it, against the model's.
fn assert_snapshot(snap: &ResultSnapshot, model: &Model, cache: &ChunkCache) {
    let t = &snap.tracks[&track_id()];
    let read = t.items(None, cache).expect("items");
    assert_eq!(read.stopped, None);
    assert_eq!(read.items, model.items());
    assert_eq!(t.sealed.items(), model.sealed_len(), "sealed items");
    match (&snap.backfill, &model.backfill) {
        (None, None) => {}
        (Some(s), Some(m)) => {
            if s.tracks.contains_key(&track_id()) {
                assert_snapshot(s, m, cache);
            }
        }
        (s, m) => panic!("backfill: snapshot {} model {}", s.is_some(), m.is_some()),
    }
}

pub(crate) fn options(chunk: u32, window: u32) -> ResultOptions {
    let mut o = ResultOptions::deterministic();
    o.chunk_items = chunk;
    o.window = window;
    o.embed_bundles = false;
    o
}

#[test]
fn items_out_of_order_inside_the_window_read_back_sorted() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 1, options(8, 4));
    // pairs swapped: every second item starts before the one before it
    let starts: Vec<i64> = (0..100).map(|i| if i % 2 == 0 { i * 10 + 10 } else { i * 10 - 10 }).collect();
    for s in &starts {
        w.push(1, Tick(*s), Tick(*s), 0, &s.to_le_bytes()).expect("push");
    }
    let done = w.finish().expect("finish");
    assert!(done.backfill.is_none(), "nothing came late");
    let r = ResultReader::open(&done.dir, ReadMode::Prefix).expect("open");
    let got: Vec<i64> = r.events.items(track_id(), None).expect("items").items.iter().map(|i| i.start).collect();
    let mut want = starts.clone();
    want.sort_unstable();
    assert_eq!(got, want);
}

#[test]
fn a_late_item_goes_to_the_backfill_result_which_names_this_one() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 2, options(4, 0));
    for s in 0..8 {
        w.push(1, Tick(s * 10), Tick(s * 10), 0, b"on time").expect("push");
    }
    w.push(1, Tick(5), Tick(5), 0, b"late").expect("a late item is taken");
    let live_id = w.dir().id();
    let done = w.finish().expect("finish");
    let b = done.backfill.as_ref().expect("a backfill result");
    let r = ResultReader::open(&b.dir, ReadMode::Prefix).expect("open the backfill");
    let items = r.events.items(track_id(), None).expect("items").items;
    assert_eq!(items.iter().map(|i| (i.start, i.payload.as_slice())).collect::<Vec<_>>(), [(5, &b"late"[..])]);
    let run = r.events.described().run.as_ref().expect("a run record");
    assert_eq!(run.inputs.last().map(|i| i.result), Some(live_id), "the backfill names the live result");
    let main = ResultReader::open(&done.dir, ReadMode::Prefix).expect("open");
    assert_eq!(main.events.items(track_id(), None).expect("items").items.len(), 8);
}

#[test]
fn late_items_are_refused_below_the_deepest_backfill() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 3, options(1, 0));
    let mut refused = None;
    // each item starts before every one before it: each level takes one, then sends the next one down
    for i in 0..20i64 {
        if let Err(e) = w.push(1, Tick(1000 - i), Tick(1000 - i), 0, b"x") {
            refused = Some((i, e));
            break;
        }
    }
    let (i, e) = refused.expect("refused at some depth");
    assert_eq!(i, i64::from(eventfull_store::write::BACKFILL_DEPTH_MAX) + 1);
    assert!(matches!(
        e,
        eventfull_store::StoreError::Refused(eventfull_store::Refused::BadItem { why: eventfull_store::ItemRule::TooLate, .. })
    ));
    w.finish().expect("the result still finishes");
}

#[test]
fn a_snapshot_is_read_while_the_writer_goes_on() {
    let root = tempfile::tempdir().expect("scratch");
    let cache = cache();
    let mut o = options(16, 8);
    // pieces are cut and renamed under the snapshot's chunks
    o.cut.chunks = 3;
    let mut w = writer(root.path(), 4, o);
    let live = w.live();
    let mut model = Model::default();
    for i in 0..100i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        assert!(model.push(16, 8, i, 0, vec![i as u8]));
    }
    let snap = live.snapshot();
    let before = model.clone();
    // the writer seals and cuts on while the snapshot is held and read: no lock of the writer is held by it
    for i in 100..1000i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        assert!(model.push(16, 8, i, 0, vec![i as u8]));
        if i % 100 == 0 {
            assert_snapshot(&snap, &before, &cache);
        }
    }
    assert_snapshot(&snap, &before, &cache);
    assert_snapshot(&live.snapshot(), &model, &cache);
    let done = w.finish().expect("finish");
    assert!(done.events.len() > 10, "{} pieces", done.events.len());
    // read again from the finished pieces, not from the cache
    assert_snapshot(&snap, &before, &self::cache());
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Starts drift back by up to `jitter` ticks from a rising line: inside the window most of the time, late now and
    /// then. After every step the snapshot equals the model, and the finished files hold what the model sealed.
    #[test]
    fn snapshots_and_files_match_a_naive_model(
        chunk in 1u32..12,
        window in 0u32..6,
        steps in prop::collection::vec((0i64..40, 0u32..4, 0usize..5), 1..300),
        seal_every in 0usize..80,
    ) {
        let root = tempfile::tempdir().expect("scratch");
        let cache = cache();
        let mut w = writer(root.path(), 5, options(chunk, window));
        let live = w.live();
        let mut model = Model::default();
        for (i, (jitter, flags, len)) in steps.iter().enumerate() {
            let start = i as i64 * 10 - jitter;
            let payload: Vec<u8> = (0..*len).map(|b| (i + b) as u8).collect();
            let taken = w.push(1, Tick(start), Tick(start), *flags, &payload);
            let model_took = model.push(chunk as usize, window as usize, start, *flags, payload);
            match taken {
                Ok(()) => prop_assert!(model_took, "the model refuses item {}", i),
                Err(eventfull_store::StoreError::Refused(eventfull_store::Refused::BadItem {
                    why: eventfull_store::ItemRule::TooLate, ..
                })) => prop_assert!(!model_took, "the model takes item {}", i),
                Err(e) => panic!("push: {e}"),
            }
            if seal_every > 0 && i % seal_every == seal_every - 1 {
                w.seal_all().expect("seal");
                seal_model(&mut model);
            }
            assert_snapshot(&live.snapshot(), &model, &cache);
        }
        let done = w.finish().expect("finish");
        seal_model(&mut model);
        let r = ResultReader::open(&done.dir, ReadMode::Prefix).expect("open");
        prop_assert_eq!(r.events.items(track_id(), None).expect("items").items, model.items());
        let (mut b, mut m) = (done.backfill.as_deref(), model.backfill.as_deref());
        while let (Some(bd), Some(md)) = (b, m) {
            let r = ResultReader::open(&bd.dir, ReadMode::Prefix).expect("open");
            prop_assert_eq!(r.events.items(track_id(), None).expect("items").items, md.items());
            (b, m) = (bd.backfill.as_deref(), md.backfill.as_deref());
        }
    }
}

/// [ResultWriter::seal_all] done to the model: every open item sealed, at every level.
fn seal_model(m: &mut Model) {
    let open = std::mem::take(&mut m.open);
    m.sealed.extend(open);
    if let Some(b) = m.backfill.as_deref_mut() {
        seal_model(b);
    }
}

#[test]
fn a_big_item_out_of_order_is_held_by_the_window() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = ResultOptions::deterministic();
    o.embed_bundles = false;
    let mut w = writer(root.path(), 6, o);
    for s in 100..110i64 {
        w.push(1, Tick(s), Tick(s), 0, b"small").expect("push");
    }
    // past the chunk byte cap on its own, and before every open item
    let big = vec![7u8; 1 << 20];
    w.push(1, Tick(50), Tick(50), 0, &big).expect("a big item in the window");
    for s in 110..120i64 {
        w.push(1, Tick(s), Tick(s), 0, b"small").expect("the track goes on");
    }
    let done = w.finish().expect("finish");
    assert!(done.backfill.is_none(), "inside the window: nothing late");
    let r = ResultReader::open(&done.dir, ReadMode::Prefix).expect("open");
    let items = r.events.items(track_id(), None).expect("items").items;
    let starts: Vec<i64> = items.iter().map(|i| i.start).collect();
    assert_eq!(starts, std::iter::once(50).chain(100..120).collect::<Vec<_>>());
    assert_eq!(items[0].payload, big);
}

#[test]
fn the_byte_cap_keeps_the_window_and_fills_chunks() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = ResultOptions::deterministic();
    o.embed_bundles = false;
    let window = o.window as i64;
    let mut w = writer(root.path(), 7, o);
    let payload = vec![1u8; 32 << 10];
    // each item 63 places out of order: inside the window of 64
    let starts: Vec<i64> = (0..400i64).map(|i| if i % 64 == 63 { i - (window - 1) } else { i }).collect();
    for s in &starts {
        w.push(1, Tick(*s * 10), Tick(*s * 10), 0, &payload).expect("push");
    }
    let done = w.finish().expect("finish");
    assert!(done.backfill.is_none(), "the window held every item");
    let r = ResultReader::open(&done.dir, ReadMode::Prefix).expect("open");
    let chunks = r.events.chunks(track_id());
    // a 1 MiB cap and 32 KiB items: 32 to a chunk, the last one less
    let counts: Vec<u64> = chunks.iter().map(|c| c.count).collect();
    assert!(counts[..counts.len() - 1].iter().all(|c| *c == 32), "{counts:?}");
    assert_eq!(counts.iter().sum::<u64>(), 400);
}
