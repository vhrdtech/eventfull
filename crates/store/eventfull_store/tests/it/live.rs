//! A run while it is written: items out of order inside the reorder window, late items in the backfill run,
//! snapshots that match a naive model at every step and take no lock of the writer while they are read.

use std::sync::Arc;

use eventfull_core::EventsDef;
use eventfull_store::{ChunkCache, CloseAs, EventItem, EventsOptions, OpenFiles, ReadMode, RunOptions, RunReader, RunSnapshot, StoreError};
use eventfull_time::Tick;
use proptest::prelude::*;

use crate::common::{self, HOST};

pub(crate) fn cache() -> Arc<ChunkCache> {
    ChunkCache::new(1 << 20, OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")))
}

/// A writer of one events track (number 1, instants with flags) on the host clock.
pub(crate) fn writer(root: &std::path::Path, seed: u64, options: RunOptions) -> common::W {
    let mut w = common::W::create(root, &common::run_record(seed), options).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    w
}

pub(crate) fn track_id() -> eventfull_core::TrackId {
    eventfull_store::describe::track_def_id(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS))
}

/// What the writer is meant to do, done the plain way: an open list sorted by start (an item after those with the
/// same start), the oldest `chunk` sealed once `chunk + window` are open, an item before the newest final one (all but
/// the newest `window`) sent to the backfill model, which takes every item.
#[derive(Debug, Default, Clone)]
struct Model {
    sealed: Vec<(i64, u32, Vec<u8>)>,
    open: Vec<(i64, u32, Vec<u8>)>,
    /// The reorder window of an ordered track; None for a backfill run's, whose open items are never final
    window: Option<usize>,
    backfill: Option<Box<Self>>,
}

impl Model {
    fn push(&mut self, chunk: usize, window: usize, start: i64, flags: u32, payload: Vec<u8>) {
        self.window = Some(window);
        if self.final_last().is_some_and(|last| start < last) {
            return self.backfill.get_or_insert_default().push_any(chunk, window, start, flags, payload);
        }
        self.push_any(chunk, window, start, flags, payload);
    }

    /// Open items that are final: all but the newest `window`.
    fn final_open(&self) -> usize {
        self.window.map_or(0, |w| self.open.len().saturating_sub(w))
    }

    /// Start of the newest final item: an item starting before it is late.
    fn final_last(&self) -> Option<i64> {
        match self.final_open().checked_sub(1) {
            Some(i) => Some(self.open[i].0),
            None => self.sealed.last().map(|s| s.0),
        }
    }

    /// The backfill model's push: no item is late.
    fn push_any(&mut self, chunk: usize, window: usize, start: i64, flags: u32, payload: Vec<u8>) {
        let at = self.open.partition_point(|o| o.0 <= start);
        self.open.insert(at, (start, flags, payload));
        if self.open.len() >= chunk + window {
            self.sealed.extend(self.open.drain(..chunk));
        }
    }

    /// The items in order of start, then ordinal: what a snapshot gives.
    fn items_by_start(&self) -> Vec<EventItem> {
        let mut items = self.items();
        items.sort_by_key(|i| (i.start, i.ordinal));
        items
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

/// The snapshot's items of the track, and of its backfill run, against the model's.
fn assert_snapshot(snap: &RunSnapshot, model: &Model, cache: &ChunkCache) {
    let t = &snap.tracks[&track_id()];
    let read = t.items(None, cache).expect("items");
    assert_eq!(read.stopped, None);
    assert_eq!(read.items, model.items_by_start());
    assert_eq!(t.sealed.items(), model.sealed_len(), "sealed items");
    assert_eq!(t.stable_items(), model.sealed_len() + model.final_open() as u64, "stable items");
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

pub(crate) fn options(chunk: u32, window: u32) -> RunOptions {
    let mut o = RunOptions::deterministic();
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
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.backfill.is_none(), "nothing came late");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let got: Vec<i64> = r.events.items(track_id(), None).expect("items").items.iter().map(|i| i.start).collect();
    let mut want = starts.clone();
    want.sort_unstable();
    assert_eq!(got, want);
}

#[test]
fn a_late_item_goes_to_the_backfill_run_which_names_this_one() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 2, options(4, 0));
    for s in 0..8 {
        w.push(1, Tick(s * 10), Tick(s * 10), 0, b"on time").expect("push");
    }
    w.push(1, Tick(5), Tick(5), 0, b"late").expect("a late item is taken");
    let live_id = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let b = done.backfill.as_ref().expect("a backfill run");
    let r = RunReader::open(&common::project_path(root.path()), b.id, ReadMode::Prefix).expect("open the backfill");
    let items = r.events.items(track_id(), None).expect("items").items;
    assert_eq!(items.iter().map(|i| (i.start, i.payload.as_slice())).collect::<Vec<_>>(), [(5, &b"late"[..])]);
    let run = r.events.described().run.as_ref().expect("a run record");
    assert_eq!(run.inputs.last().map(|i| i.run), Some(live_id), "the backfill names the live run");
    let main = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    assert_eq!(main.events.items(track_id(), None).expect("items").items.len(), 8);
}

/// Start and payload of each item of the run's track, read from its files after the finish.
fn starts_in(root: &std::path::Path, run: eventfull_core::RunId) -> Vec<(i64, Vec<u8>)> {
    let r = RunReader::open(&common::project_path(root), run, ReadMode::Prefix).expect("open");
    r.events
        .items(track_id(), None)
        .expect("items")
        .items
        .into_iter()
        .map(|i| (i.start, i.payload))
        .collect()
}

#[test]
fn an_item_further_out_of_order_than_the_window_is_late_though_its_chunk_is_open() {
    let root = tempfile::tempdir().expect("scratch");
    // a chunk far from full: every item stays open
    let mut w = writer(root.path(), 6, options(100, 2));
    let live = w.live();
    for s in [10, 20, 30, 40] {
        w.push(1, Tick(s), Tick(s), 0, b"on time").expect("push");
    }
    let snap = live.snapshot();
    assert_eq!(
        (snap.tracks[&track_id()].sealed_items(), snap.tracks[&track_id()].stable_items()),
        (0, 2),
        "10 and 20 final"
    );
    // before the newest final start: late, though the open chunk could take it
    w.push(1, Tick(15), Tick(15), 0, b"late").expect("a late item is taken");
    // at or after it: in place, after every item with its start
    w.push(1, Tick(20), Tick(20), 0, b"second 20").expect("push");
    w.push(1, Tick(25), Tick(25), 0, b"25").expect("push");
    let done = w.close(CloseAs::Closed).expect("close");
    let got = starts_in(root.path(), done.id);
    let want: Vec<(i64, Vec<u8>)> = [
        (10, "on time"),
        (20, "on time"),
        (20, "second 20"),
        (25, "25"),
        (30, "on time"),
        (40, "on time"),
    ]
    .into_iter()
    .map(|(s, p)| (s, p.as_bytes().to_vec()))
    .collect();
    assert_eq!(got, want);
    let b = done.backfill.as_deref().expect("a backfill run");
    assert_eq!(starts_in(root.path(), b.id), [(15, b"late".to_vec())]);
}

#[test]
fn a_final_item_keeps_its_ordinal_until_sealed() {
    let root = tempfile::tempdir().expect("scratch");
    let window = 3u64;
    let mut w = writer(root.path(), 7, options(1000, window as u32));
    let live = w.live();
    let cache = cache();
    // starts out of order by up to the window; each item final once three later ones are in
    let starts: Vec<i64> = (0..200i64).map(|i| i * 10 - (i % 3) * 12).collect();
    let mut finals: Vec<EventItem> = Vec::new();
    for (i, s) in starts.iter().enumerate() {
        w.push(1, Tick(*s), Tick(*s), 0, &s.to_le_bytes()).expect("push");
        let snap = live.snapshot();
        let t = &snap.tracks[&track_id()];
        assert_eq!(t.sealed_items(), 0, "nothing sealed");
        assert_eq!(t.stable_items(), (i as u64 + 1).saturating_sub(window));
        let items = t.items(None, &cache).expect("items").items;
        let stable = usize::try_from(t.stable_items()).expect("small");
        assert_eq!(items[..finals.len()], finals[..], "a final item moved");
        finals = items[..stable].to_vec();
    }
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.backfill.is_none(), "nothing more than the window out of order");
}

#[test]
fn a_track_window_of_zero_makes_every_item_final_at_once() {
    let root = tempfile::tempdir().expect("scratch");
    // the run keeps the default window; the track promises order
    let mut w = common::W::create(root.path(), &common::run_record(8), options(100, 64)).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    let mut h = w
        .add_events_track_with(&def, EventsOptions { window: Some(0), ..Default::default() })
        .expect("track");
    let live = w.live();
    for s in [10, 20, 20, 30] {
        h.push(Tick(s), Tick(s), 0, b"in order").expect("push");
    }
    let snap = live.snapshot();
    let t = &snap.tracks[&track_id()];
    assert_eq!((t.sealed_items(), t.stable_items(), t.len()), (0, 4, 4), "every open item final");
    // one before the newest: the promise broken, the item late
    h.push(Tick(25), Tick(25), 0, b"late").expect("a late item is taken");
    h.push(Tick(30), Tick(30), 0, b"equal start").expect("an equal start is in order");
    drop(h);
    let done = w.close(CloseAs::Closed).expect("close");
    let got: Vec<i64> = starts_in(root.path(), done.id).into_iter().map(|(s, _)| s).collect();
    assert_eq!(got, [10, 20, 20, 30, 30]);
    let b = done.backfill.as_deref().expect("a backfill run");
    assert_eq!(starts_in(root.path(), b.id), [(25, b"late".to_vec())]);
}

#[test]
fn a_backfill_runs_open_items_are_never_final() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 9, options(100, 0));
    let live = w.live();
    w.push(1, Tick(100), Tick(100), 0, b"x").expect("push");
    for s in [10, 20, 5] {
        w.push(1, Tick(s), Tick(s), 0, b"late").expect("push");
    }
    let snap = live.snapshot();
    let b = snap.backfill.as_deref().expect("a backfill run");
    let t = &b.tracks[&track_id()];
    assert_eq!((t.len(), t.stable_items()), (3, 0), "its items take any order: open ones may still move");
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn items_late_by_any_amount_go_to_one_backfill_run() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 3, options(1, 0));
    // each item starts before every one before it: the first is the run's, the others late, each later than the last
    for i in 0..200i64 {
        w.push(1, Tick(1000 - i), Tick(1000 - i), 0, b"x").expect("never too late");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    let b = done.backfill.as_deref().expect("a backfill run");
    assert!(b.backfill.is_none(), "one backfill run, no nesting");
    let r = RunReader::open(&common::project_path(root.path()), b.id, ReadMode::Prefix).expect("open");
    let sealed: Vec<i64> = r.events.chunks(track_id()).unwrap().iter().map(|c| c.first_tick).collect();
    assert_eq!(sealed, (801..1000).rev().collect::<Vec<_>>(), "each chunk of one, written as it came");
    let starts: Vec<i64> = r.events.items(track_id(), None).expect("items").items.iter().map(|i| i.start).collect();
    assert_eq!(starts, (801..1000).collect::<Vec<_>>(), "read in order of start");
}

#[test]
fn a_snapshot_is_read_while_the_writer_goes_on() {
    let root = tempfile::tempdir().expect("scratch");
    let cache = cache();
    let mut o = options(16, 8);
    // pieces are cut and renamed under the snapshot's chunks
    o.cut.chunks = exact_units::Count::new(3);
    let mut w = writer(root.path(), 4, o);
    let live = w.live();
    let mut model = Model::default();
    for i in 0..100i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        model.push(16, 8, i, 0, vec![i as u8]);
    }
    let snap = live.snapshot();
    let before = model.clone();
    // the writer seals and cuts on while the snapshot is held and read: no lock of the writer is held by it
    for i in 100..1000i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        model.push(16, 8, i, 0, vec![i as u8]);
        if i % 100 == 0 {
            assert_snapshot(&snap, &before, &cache);
        }
    }
    assert_snapshot(&snap, &before, &cache);
    assert_snapshot(&live.snapshot(), &model, &cache);
    let _done = w.close(CloseAs::Closed).expect("close");
    assert!(
        common::project_pieces(root.path()).len() > 10,
        "{} pieces",
        common::project_pieces(root.path()).len()
    );
    // read again from the finished pieces, not from the cache
    assert_snapshot(&snap, &before, &self::cache());
}

/// A sealed chunk is checked once, when the cache reads it, however many snapshots read it and by which path
/// (CORE-79).
#[test]
fn a_cached_chunk_is_checked_once_across_snapshots() {
    let root = tempfile::tempdir().expect("scratch");
    let cache = cache();
    let mut w = writer(root.path(), 5, options(100, 0));
    for i in 0..350i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
    }
    let live = w.live();
    for _ in 0..5 {
        let snap = live.snapshot();
        let t = snap.tracks.get(&track_id()).expect("the track");
        assert_eq!(t.items(None, &cache).expect("items").items.len(), 350);
        let reads = t.reads(Arc::clone(&cache)).expect("reads");
        let payloads: Vec<u8> = reads.iter_items(0..350).map(|i| i.expect("an item").payload[0]).collect();
        assert_eq!(payloads, (0..350).map(|i| i as u8).collect::<Vec<_>>());
        assert_eq!(reads.parses(), 0, "the reads take the chunks the cache checked");
    }
    assert_eq!(cache.checks(), 3, "3 sealed chunks, each checked once");
    w.close(CloseAs::Closed).expect("close");
}

/// The cache counts what a chunk holds: its block and the payloads an lz4 column decoded to, not the block alone
/// (CORE-79).
#[test]
fn the_cache_counts_decoded_payloads() {
    let root = tempfile::tempdir().expect("scratch");
    let cache = cache();
    let mut w = writer(root.path(), 5, options(100, 0));
    for i in 0..300i64 {
        w.push(1, Tick(i), Tick(i), 0, &[0u8; 512]).expect("push");
    }
    let snap = w.live().snapshot();
    let t = snap.tracks.get(&track_id()).expect("the track");
    assert_eq!(t.items(None, &cache).expect("items").items.len(), 300);
    let on_disk: u64 = t.sealed.iter().map(|c| u64::from(c.len)).sum();
    assert!(on_disk < 300 * 512 / 4, "payloads compressed: {on_disk} bytes");
    assert!(cache.bytes() >= 300 * 512, "decoded payloads counted: {} bytes", cache.bytes());
    drop(snap);
    w.close(CloseAs::Closed).expect("close");
}

/// The cache counts the block sums a parsed chunk keeps for the segments' cut, 2 bytes an item and more, made or not.
#[test]
fn the_cache_counts_block_sums() {
    let root = tempfile::tempdir().expect("scratch");
    let cache = cache();
    let mut w = writer(root.path(), 5, options(4000, 0));
    for i in 0..12_000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
    }
    let snap = w.live().snapshot();
    let t = snap.tracks.get(&track_id()).expect("the track");
    assert_eq!(t.items(None, &cache).expect("items").items.len(), 12_000);
    let on_disk: u64 = t.sealed.iter().map(|c| u64::from(c.len)).sum();
    assert!(cache.bytes() as u64 >= on_disk + 2 * 12_000, "{} bytes held, {on_disk} on disk", cache.bytes());
    drop(snap);
    w.close(CloseAs::Closed).expect("close");
}

/// A sealed chunk keeps the unit hash its writer stated: the one a reader takes from the finished piece's index.
#[test]
fn a_sealed_chunk_keeps_the_unit_the_index_states() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 5, options(100, 0));
    for i in 0..300i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8; 8]).expect("push");
    }
    let snap = w.live().snapshot();
    let sealed: Vec<_> = snap.tracks.get(&track_id()).expect("the track").sealed.iter().cloned().collect();
    drop(snap);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(sealed.len(), 3, "100 items a chunk");
    for c in &sealed {
        assert_ne!(c.unit, ww_tape::UnitHash::NONE, "a chunk the writer sealed has a unit");
        let path = c.piece.path().expect("a file");
        let t = ww_tape::TapeReader::open(ww_tape_fs::FileSource::open(&path).expect("open")).expect("a piece");
        let entries = t.entries(0).expect("entries");
        let e = entries.iter().find(|e| e.offset == c.offset).expect("the chunk's entry");
        assert_eq!(c.unit, e.unit, "chunk at {}", c.offset);
    }
}

/// A chunk dropped past the budget is checked again when read again. A chunk whose block fails its check is read
/// once more from its piece before it is found damaged, and then stays damaged: a later read gives its damage without
/// a fetch, also once its bytes would read again (CORE-79).
#[test]
fn a_dropped_chunk_is_checked_again_and_a_damaged_one_stays_damaged() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 5, options(100, 0));
    for i in 0..300i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8; 64]).expect("push");
    }
    let snap = w.live().snapshot();
    let t = snap.tracks.get(&track_id()).expect("the track");
    let small = ChunkCache::new(1, OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")));
    t.items(None, &small).expect("items");
    t.items(None, &small).expect("items");
    assert_eq!(small.checks(), 6, "a budget of 1 byte keeps no chunk: 3 chunks checked at each read");

    let c = t.sealed.iter().next().expect("chunk 0").clone();
    let done = c.piece.path().expect("a file");
    let path = done;
    let whole = std::fs::read(&path).expect("the piece");
    let mut bad = whole.clone();
    bad[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, &bad).expect("write");
    let cache = cache();
    assert!(t.items(None, &cache).expect("items").stopped.is_some());
    assert_eq!(cache.checks(), 2, "the piece read once more before the chunk is found damaged");
    assert_eq!(cache.bytes(), 0, "a chunk that fails is not kept");
    std::fs::write(&path, &whole).expect("write");
    for _ in 0..2 {
        assert!(t.items(None, &cache).expect("items").stopped.is_some(), "damaged stays damaged");
        assert!(matches!(t.reads(Arc::clone(&cache)).expect("reads").get(0), Err(StoreError::Damaged(_))));
    }
    assert_eq!(cache.checks(), 2, "no fetch for a chunk found damaged");
    drop(snap);
    w.close(CloseAs::Closed).expect("close");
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
            let start = (i as u64).cast_signed() * 10 - jitter;
            let payload: Vec<u8> = (0..*len).map(|b| (i + b) as u8).collect();
            w.push(1, Tick(start), Tick(start), *flags, &payload).expect("no item is refused");
            model.push(chunk as usize, window as usize, start, *flags, payload);
            if seal_every > 0 && i % seal_every == seal_every - 1 {
                w.seal_all().expect("seal");
                seal_model(&mut model);
            }
            assert_snapshot(&live.snapshot(), &model, &cache);
        }
        let done = w.close(CloseAs::Closed).expect("close");
        seal_model(&mut model);
        let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
        prop_assert_eq!(r.events.items(track_id(), None).expect("items").items, model.items());
        prop_assert_eq!(done.backfill.is_some(), model.backfill.is_some());
        if let (Some(bd), Some(md)) = (done.backfill.as_deref(), model.backfill.as_deref()) {
            prop_assert!(bd.backfill.is_none(), "one backfill run");
            let r = RunReader::open(&common::project_path(root.path()), bd.id, ReadMode::Prefix).expect("open");
            // its chunks overlap: a file read gives the items in order of start
            prop_assert_eq!(r.events.items(track_id(), None).expect("items").items, md.items_by_start());
        }
    }
}

/// [RunWriter::seal_all] done to the model: every open item sealed, at every level.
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
    let mut o = RunOptions::deterministic();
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
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.backfill.is_none(), "inside the window: nothing late");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let items = r.events.items(track_id(), None).expect("items").items;
    let starts: Vec<i64> = items.iter().map(|i| i.start).collect();
    assert_eq!(starts, std::iter::once(50).chain(100..120).collect::<Vec<_>>());
    assert_eq!(items[0].payload, big);
}

#[test]
fn the_byte_cap_keeps_the_window_and_fills_chunks() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.embed_bundles = false;
    let window = o.window as i64;
    let mut w = writer(root.path(), 7, o);
    let payload = vec![1u8; 32 << 10];
    // each item 63 places out of order: inside the window of 64
    let starts: Vec<i64> = (0..400i64).map(|i| if i % 64 == 63 { i - (window - 1) } else { i }).collect();
    for s in &starts {
        w.push(1, Tick(*s * 10), Tick(*s * 10), 0, &payload).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.backfill.is_none(), "the window held every item");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let chunks = r.events.chunks(track_id()).unwrap();
    // a 1 MiB cap and 32 KiB items: 32 to a chunk, the last one less
    let counts: Vec<u64> = chunks.iter().map(|c| c.count).collect();
    assert!(counts[..counts.len() - 1].iter().all(|c| *c == 32), "{counts:?}");
    assert_eq!(counts.iter().sum::<u64>(), 400);
}

#[test]
fn a_backfill_run_with_a_bad_chunk_reads_the_items_starting_before_it_in_order() {
    let root = tempfile::tempdir().expect("scratch");
    let store =
        eventfull_store::Store::open(&common::project_path(root.path()), eventfull_store::StoreOptions::deterministic()).expect("open");
    let items: Vec<(i64, i64)> = (0..400i64).map(|i| if i % 5 == 4 { (1000 - i, 1001 - i) } else { (i * 10, i * 10 + 1) }).collect();
    let done = crate::straighten::begin(&store, &common::run_record(1), &items)
        .close(CloseAs::Closed)
        .expect("close");
    // closed, the project file's index lists the blocks past a bad one
    store.close().expect("close the store");
    let dir = common::RunAt::new(root.path(), done.backfill.as_ref().expect("a backfill run").id);
    let clean = dir.open(ReadMode::Prefix).expect("open");
    let chunks = clean.events.chunks(track_id()).unwrap().to_vec();
    assert!(chunks.windows(2).any(|w| w[0].last_tick > w[1].first_tick), "the chunks overlap");
    let want = clean.events.items(track_id(), None).expect("items");
    assert_eq!(want.stopped, None);
    assert!(want.items.len() >= 80, "every far-back item, {}", want.items.len());
    assert!(want.items.windows(2).all(|w| (w[0].start, w[0].ordinal) < (w[1].start, w[1].ordinal)), "in order");

    let mut by_start = chunks.clone();
    by_start.sort_by_key(|c| (c.first_tick, c.first_item));
    let hit = by_start[by_start.len() / 2];
    let at = clean.events.pieces()[hit.piece];
    let path = clean.events.sources().paths()[at.source].clone();
    let mut bytes = std::fs::read(&path).expect("read");
    bytes[(hit.offset + u64::from(hit.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, bytes).expect("write");

    let got = dir
        .open(ReadMode::Prefix)
        .expect("damage is no error")
        .events
        .items(track_id(), None)
        .expect("items");
    assert_eq!(
        got.stopped,
        Some(
            eventfull_store::Damage::new(at.source, hit.offset, u64::from(hit.len))
                .with_ordinals(hit.first_item, hit.first_item + hit.count)
        )
    );
    let before: Vec<_> = want.items.iter().filter(|i| i.start < hit.first_tick).cloned().collect();
    assert!(!before.is_empty() && before.len() < want.items.len());
    assert_eq!(got.items, before, "every item starting before the bad chunk, in order");
}

#[test]
fn a_live_snapshot_shows_a_state_tracks_items() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 31, options(4, 0));
    w.add_events_track(&common::state_track()).expect("state track");
    let live = w.live();
    for (t, p) in [(5, b"a"), (8, b"b"), (9, b"b"), (12, b"a")] {
        w.push(2, Tick(t), Tick(t), 0, p).expect("put");
    }
    let snap = live.snapshot();
    let read = snap.tracks[&common::state_id()].items(None, &cache()).expect("items");
    assert_eq!(read.stopped, None);
    let want = [(5, b"a".to_vec()), (8, b"b".to_vec()), (12, b"a".to_vec())];
    assert_eq!(common::starts_payloads(&read.items), want, "the payload in force pushed again is no item");
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_run(root.path(), done.id);
    assert_eq!(
        common::starts_payloads(&r.items(common::state_id(), None).expect("items").items),
        want,
        "as the files hold them"
    );
}

/// A live track's chunks keep their sums of 128 items apart from their bodies from the seal: a cut of blocks between
/// 128 and 2048 items over a window larger than the chunk cache parses no chunk, the first frame too, and cuts as a
/// reader of the files does (CORE-91).
#[test]
fn a_live_cut_of_128_item_blocks_parses_no_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 21, options(1000, 0));
    for i in 0..100_000i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), (i % 3) as u32, &[i as u8; 4]).expect("push");
    }
    let snap = w.live().snapshot();
    let all = eventfull_time::TickSpan::new(Tick(0), Tick(1_000_000)).expect("a span");
    // a cache of 64 KiB: a few of the window's 100 chunks
    let small = ChunkCache::new(64 << 10, OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")));
    let mut cuts = Vec::new();
    for _ in 0..3 {
        let reads = snap.tracks[&track_id()].reads(Arc::clone(&small)).expect("reads");
        let checks = small.checks();
        let got: Vec<_> = reads.segments(all, 3_000).expect("segments").collect::<Result<_, _>>().expect("segments");
        assert_eq!((small.checks() - checks, reads.parses()), (0, 0), "no chunk body read");
        cuts.push(got);
    }
    assert!(cuts.windows(2).all(|p| p[0] == p[1]));
    assert!(
        cuts[0]
            .iter()
            .any(|s| matches!(s, eventfull_store::Segment::Group { count, .. } if (128..2048).contains(count)))
    );
    let done = w.close(CloseAs::Closed).expect("close");
    let r = RunReader::open(&common::project_path(root.path()), done.id, ReadMode::Prefix).expect("open");
    let files: Vec<_> = r
        .events
        .event_reads(track_id())
        .expect("reads")
        .segments(all, 3_000)
        .expect("segments")
        .collect::<Result<_, _>>()
        .expect("segments");
    let unread = |v: &[eventfull_store::Segment]| -> Vec<_> {
        v.iter()
            .map(|s| match *s {
                eventfull_store::Segment::Group { first, past, count, start, end, flags, .. } => {
                    eventfull_store::Segment::Group { first, past, count, start, end, flags, unread: 0 }
                }
                other => other,
            })
            .collect()
    };
    assert_eq!(unread(&cuts[0]), unread(&files), "the files' cut");
}

/// An overview of a range inside items of a run written on gives each once: those in the chunk of the session before, which
/// has no leaf nodes here, and those still open.
#[test]
fn an_overview_of_a_reopened_run_gives_open_items_reaching_in() {
    use eventfull_store::{ChunkChecks, Segment};
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::W::create(root.path(), &common::run_record(22), options(8, 0)).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = EventsDef { ends: eventfull_core::Ends::Spans, flags: true };
    w.add_events_track(&common::track(1, 1, "rx", "a", def)).expect("track");
    w.push(1, Tick(10), Tick(40), 1, b"before").expect("push");
    let done = w.close(CloseAs::Closed).expect("close");
    let w = common::InProject::reopen(root.path(), done.id, options(8, 0)).expect("reopen");
    let mut h = w.events(w.track_number(track_id()).expect("the track")).expect("its handle");
    h.push(Tick(10), Tick(60), 1, b"after").expect("push");
    let given = |at: i64, window| {
        let snap = w.live().snapshot();
        let track = &snap.tracks[&track_id()];
        assert_eq!(track.sealed.items(), 1, "one sealed before, the others open");
        let at = eventfull_time::TickSpan::new(Tick(at), Tick(at)).expect("an instant");
        let reads = track.reads(cache()).expect("reads").with_checks(ChunkChecks::Overview);
        let got: Vec<_> = reads.segments(at, window).expect("segments").collect::<Result<_, _>>().expect("segments");
        got.iter().flat_map(Segment::ordinals).collect::<Vec<u64>>()
    };
    for window in [1, 5, 1 << 20] {
        assert_eq!(given(12, window), [0, 1], "window {window}");
    }
    // the range holds an open item: the one before it reaches in all the same
    h.push(Tick(20), Tick(22), 1, b"inside").expect("push");
    for window in [1, 5, 1 << 20] {
        assert_eq!(given(20, window), [0, 1, 2], "window {window}");
    }
    // the chunk ends before the range, an open item reaches into it
    for window in [0, 1, 5, 1 << 20] {
        assert_eq!(given(50, window), [1], "window {window}");
    }
}
